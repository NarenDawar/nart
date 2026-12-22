//! Starts, stops and calls local MCP connection processes.
use super::content;
use super::resolve;
use super::store::{self, CachedTool};
use crate::store::Store;
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::TokioChildProcess;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const START_TIMEOUT: Duration = Duration::from_secs(90);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const STDERR_LINES: usize = 50;
const MSG_STOPPED_STARTING: &str = "The connection stopped while starting.";
const MSG_TOO_LONG: &str = "The connection took too long.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Status {
    Stopped,
    Starting,
    Ready,
    Failed { message: String },
}

type Service = RunningService<RoleClient, ()>;
type ServiceSlot = Arc<tokio::sync::Mutex<Option<Service>>>;
type StderrRing = Arc<Mutex<VecDeque<String>>>;
type Listener = Arc<dyn Fn(i64, Status) + Send + Sync>;

struct Entry {
    name: String,
    status: Status,
    run: u64,
    cancel: CancellationToken,
    service: Option<ServiceSlot>,
    stderr: StderrRing,
}

#[derive(Default)]
struct State {
    entries: HashMap<i64, Entry>,
    next_run: u64,
    listeners: Vec<Listener>,
}

#[derive(Default)]
pub struct Manager {
    state: Mutex<State>,
    pub(super) asks:
        Mutex<HashMap<(i64, String), tokio::sync::oneshot::Sender<super::asks::Decision>>>,
}

impl Manager {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self, id: i64) -> Status {
        self.lock()
            .entries
            .get(&id)
            .map(|e| e.status.clone())
            .unwrap_or(Status::Stopped)
    }

    pub fn statuses(&self) -> BTreeMap<i64, Status> {
        self.lock()
            .entries
            .iter()
            .map(|(id, e)| (*id, e.status.clone()))
            .collect()
    }

    /// Starts the server if it is not running or starting. Spawns a task; returns at once.
    pub fn start(self: &Arc<Self>, store: Arc<Store>, id: i64) {
        let (run, cancel, stderr, listeners) = {
            let mut st = self.lock();
            if let Some(entry) = st.entries.get(&id)
                && matches!(entry.status, Status::Starting | Status::Ready)
            {
                return;
            }
            st.next_run += 1;
            let run = st.next_run;
            let cancel = CancellationToken::new();
            let stderr: StderrRing = Arc::new(Mutex::new(VecDeque::new()));
            st.entries.insert(
                id,
                Entry {
                    name: String::new(),
                    status: Status::Starting,
                    run,
                    cancel: cancel.clone(),
                    service: None,
                    stderr: stderr.clone(),
                },
            );
            (run, cancel, stderr, st.listeners.clone())
        };
        for listener in &listeners {
            listener(id, Status::Starting);
        }
        let me = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            me.run_start(store, id, run, cancel, stderr).await;
        });
    }

    async fn run_start(
        self: Arc<Self>,
        store: Arc<Store>,
        id: i64,
        run: u64,
        cancel: CancellationToken,
        stderr: StderrRing,
    ) {
        let row = match store::get(&store, id) {
            Ok(row) => row,
            Err(e) => {
                crate::log_error!("connection {id} could not be loaded: {e:?}");
                self.set_status_for(id, run, Status::Stopped);
                return;
            }
        };
        self.set_entry_name(id, run, &row.spec.name);
        if !row.enabled || !row.confirmed {
            self.set_status_for(id, run, Status::Stopped);
            return;
        }
        if cancel.is_cancelled() {
            return;
        }
        let path = match resolve::resolve_here(&row.spec.command) {
            Some(path) => path,
            None => {
                self.set_status_for(
                    id,
                    run,
                    Status::Failed {
                        message: format!(
                            "Nart couldn't find {}. Is it installed?",
                            row.spec.command
                        ),
                    },
                );
                return;
            }
        };
        let mut cmd = process_wrap::tokio::CommandWrap::with_new(&path, |c| {
            c.args(&row.spec.args);
            c.envs(&row.spec.env);
        });
        cmd.wrap(process_wrap::tokio::KillOnDrop);
        #[cfg(windows)]
        cmd.wrap(process_wrap::tokio::CreationFlags(0x0800_0000));

        let (transport, child_stderr) = match TokioChildProcess::builder(cmd)
            .stderr(Stdio::piped())
            .process_tree_cleanup(true)
            .spawn()
        {
            Ok(spawned) => spawned,
            Err(e) => {
                crate::log_error!(
                    "connection {} could not start: {e}; error output: {}",
                    row.spec.name,
                    tail_text(&stderr)
                );
                self.set_status_for(
                    id,
                    run,
                    Status::Failed {
                        message: MSG_STOPPED_STARTING.to_string(),
                    },
                );
                return;
            }
        };
        if let Some(child_stderr) = child_stderr {
            let ring = Arc::clone(&stderr);
            tokio::spawn(async move {
                use tokio::io::AsyncBufReadExt;
                let mut lines = tokio::io::BufReader::new(child_stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut q = ring.lock().unwrap_or_else(|e| e.into_inner());
                    if q.len() == STDERR_LINES {
                        q.pop_front();
                    }
                    q.push_back(line);
                }
            });
        }

        let served = tokio::select! {
            _ = cancel.cancelled() => return,
            served = tokio::time::timeout(START_TIMEOUT, ().serve(transport)) => served,
        };
        let service = match served {
            Ok(Ok(service)) => service,
            Ok(Err(e)) => {
                self.fail_start(id, run, &row.spec.name, &stderr, &format!("{e:?}"));
                return;
            }
            Err(_) => {
                self.fail_start(id, run, &row.spec.name, &stderr, "timed out while starting");
                return;
            }
        };

        let listed = tokio::select! {
            _ = cancel.cancelled() => {
                let _ = service.cancel().await;
                return;
            }
            listed = service.list_all_tools() => listed,
        };
        let listed = match listed {
            Ok(tools) => tools,
            Err(e) => {
                crate::log_error!(
                    "connection {} could not list tools: {e:?}; error output: {}",
                    row.spec.name,
                    tail_text(&stderr)
                );
                let _ = service.cancel().await;
                self.set_status_for(
                    id,
                    run,
                    Status::Failed {
                        message: MSG_STOPPED_STARTING.to_string(),
                    },
                );
                return;
            }
        };
        let tools: Vec<CachedTool> = listed
            .into_iter()
            .map(|t| CachedTool {
                name: t.name.into_owned(),
                description: t.description.map(|d| d.into_owned()).unwrap_or_default(),
                input_schema: Value::Object((*t.input_schema).clone()),
            })
            .collect();
        if let Err(e) = store::save_tools(&store, id, &tools) {
            crate::log_error!(
                "connection {} tools could not be saved: {e:?}",
                row.spec.name
            );
        }

        let slot: ServiceSlot = Arc::new(tokio::sync::Mutex::new(Some(service)));
        let installed = {
            let mut st = self.lock();
            match st.entries.get_mut(&id) {
                Some(entry) if entry.run == run && !cancel.is_cancelled() => {
                    entry.service = Some(slot.clone());
                    true
                }
                _ => false,
            }
        };
        if !installed {
            let mut guard = slot.lock().await;
            if let Some(service) = guard.take() {
                let _ = service.cancel().await;
            }
            return;
        }
        self.set_status_for(id, run, Status::Ready);
    }

    fn fail_start(&self, id: i64, run: u64, name: &str, stderr: &StderrRing, reason: &str) {
        crate::log_error!(
            "connection {name} stopped while starting ({reason}); error output: {}",
            tail_text(stderr)
        );
        self.set_status_for(
            id,
            run,
            Status::Failed {
                message: MSG_STOPPED_STARTING.to_string(),
            },
        );
    }

    fn set_entry_name(&self, id: i64, run: u64, name: &str) {
        let mut st = self.lock();
        if let Some(entry) = st.entries.get_mut(&id)
            && entry.run == run
        {
            entry.name = name.to_string();
        }
    }

    fn set_status_for(&self, id: i64, run: u64, status: Status) {
        let listeners = {
            let mut st = self.lock();
            let Some(entry) = st.entries.get_mut(&id) else {
                return;
            };
            if entry.run != run || entry.status == status {
                return;
            }
            entry.status = status.clone();
            st.listeners.clone()
        };
        for listener in &listeners {
            listener(id, status.clone());
        }
    }

    pub async fn stop(&self, id: i64) {
        let (changed, listeners, slot, cancel) = {
            let mut st = self.lock();
            let Some(entry) = st.entries.get_mut(&id) else {
                return;
            };
            let changed = entry.status != Status::Stopped;
            entry.status = Status::Stopped;
            entry.run = 0;
            let slot = entry.service.take();
            let cancel = entry.cancel.clone();
            let listeners = if changed {
                st.listeners.clone()
            } else {
                Vec::new()
            };
            (changed, listeners, slot, cancel)
        };
        cancel.cancel();
        if changed {
            for listener in &listeners {
                listener(id, Status::Stopped);
            }
        }
        if let Some(slot) = slot {
            let mut guard = slot.lock().await;
            if let Some(service) = guard.take() {
                let _ = service.cancel().await;
            }
        }
    }

    pub async fn stop_all(&self) {
        let ids: Vec<i64> = self.lock().entries.keys().copied().collect();
        for id in ids {
            self.stop(id).await;
        }
    }

    /// Ids of the Ready connections. Callers read their tools fresh from the store.
    pub fn ready_ids(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self
            .lock()
            .entries
            .iter()
            .filter(|(_, e)| e.status == Status::Ready)
            .map(|(id, _)| *id)
            .collect();
        ids.sort_unstable();
        ids
    }

    pub async fn call(&self, id: i64, tool: &str, arguments: Value) -> (String, bool) {
        let (run, slot) = {
            let st = self.lock();
            match st.entries.get(&id) {
                Some(entry) if entry.status == Status::Ready => (entry.run, entry.service.clone()),
                other => {
                    let message = match other {
                        Some(entry) if !entry.name.is_empty() => {
                            format!("The {} connection isn't running.", entry.name)
                        }
                        _ => "The connection isn't running.".to_string(),
                    };
                    return (message, false);
                }
            }
        };
        let Some(slot) = slot else {
            let st = self.lock();
            let message = match st.entries.get(&id) {
                Some(entry) if !entry.name.is_empty() => {
                    format!("The {} connection isn't running.", entry.name)
                }
                _ => "The connection isn't running.".to_string(),
            };
            return (message, false);
        };

        enum Outcome {
            Timeout,
            Error(String),
            Result(String, bool),
        }
        let outcome = {
            let guard = slot.lock().await;
            let Some(service) = guard.as_ref() else {
                let st = self.lock();
                let message = match st.entries.get(&id) {
                    Some(entry) if !entry.name.is_empty() => {
                        format!("The {} connection isn't running.", entry.name)
                    }
                    _ => "The connection isn't running.".to_string(),
                };
                return (message, false);
            };
            let params = match arguments {
                Value::Object(map) => {
                    CallToolRequestParams::new(tool.to_string()).with_arguments(map)
                }
                _ => CallToolRequestParams::new(tool.to_string()),
            };
            match tokio::time::timeout(CALL_TIMEOUT, service.call_tool(params)).await {
                Err(_) => Outcome::Timeout,
                Ok(Err(e)) => Outcome::Error(format!("The connection failed: {e}")),
                Ok(Ok(result)) => {
                    let (text, ok) = content::result_text(&result);
                    Outcome::Result(text, ok)
                }
            }
        };
        match outcome {
            Outcome::Timeout => (MSG_TOO_LONG.to_string(), false),
            Outcome::Error(message) => {
                self.set_status_for(
                    id,
                    run,
                    Status::Failed {
                        message: message.clone(),
                    },
                );
                (message, false)
            }
            Outcome::Result(text, ok) => (text, ok),
        }
    }

    pub fn stderr_tail(&self, id: i64) -> Vec<String> {
        let ring = {
            let st = self.lock();
            st.entries.get(&id).map(|e| Arc::clone(&e.stderr))
        };
        let Some(ring) = ring else {
            return Vec::new();
        };
        let q = ring.lock().unwrap_or_else(|e| e.into_inner());
        q.iter().cloned().collect()
    }

    /// Called with (id, status) on every status change (the app forwards it to the webview later).
    pub fn on_change(&self, f: Box<dyn Fn(i64, Status) + Send + Sync>) {
        self.lock().listeners.push(Arc::from(f));
    }
}

fn tail_text(stderr: &StderrRing) -> String {
    let q = stderr.lock().unwrap_or_else(|e| e.into_inner());
    if q.is_empty() {
        "(no error output)".to_string()
    } else {
        q.iter().cloned().collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::config::ServerSpec;
    use crate::mcp::store::set_enabled;
    use crate::store::testutil::fresh;
    use serde_json::json;
    use std::time::Instant;

    async fn wait_for(m: &Manager, id: i64, secs: u64, pred: impl Fn(&Status) -> bool) -> Status {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let s = m.status(id);
            if pred(&s) || Instant::now() >= deadline {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    fn spec(name: &str, command: &str) -> ServerSpec {
        ServerSpec {
            name: name.into(),
            command: command.into(),
            args: Vec::new(),
            env: BTreeMap::new(),
        }
    }

    #[tokio::test]
    async fn call_on_an_unknown_id_says_it_isnt_running() {
        let m = Arc::new(Manager::default());
        let (text, ok) = m.call(999, "read", json!({})).await;
        assert!(!ok);
        assert!(text.contains("isn't running"), "{text}");
    }

    #[tokio::test]
    async fn start_on_an_unconfirmed_row_ends_stopped() {
        let (_d, _k, s) = fresh();
        let store = Arc::new(s);
        let row = store::add(&store, &spec("unconfirmed", "npx")).unwrap();
        let m = Arc::new(Manager::default());
        m.start(store, row.id);
        let status = wait_for(&m, row.id, 5, |s| *s == Status::Stopped).await;
        assert_eq!(status, Status::Stopped);
    }

    #[tokio::test]
    async fn start_with_a_missing_command_reports_a_failed_status() {
        let (_d, _k, s) = fresh();
        let store = Arc::new(s);
        let command = "nart-no-such-command-xyz";
        let row = store::add(&store, &spec("missing", command)).unwrap();
        set_enabled(&store, row.id, true).unwrap();
        store::set_confirmed(&store, row.id, true).unwrap();
        let m = Arc::new(Manager::default());
        m.start(store, row.id);
        let status = wait_for(&m, row.id, 5, |s| matches!(s, Status::Failed { .. })).await;
        assert_eq!(
            status,
            Status::Failed {
                message: format!("Nart couldn't find {command}. Is it installed?")
            }
        );
        let (text, ok) = m.call(row.id, "read", json!({})).await;
        assert!(!ok);
        assert_eq!(text, "The missing connection isn't running.");
    }

    #[tokio::test]
    async fn status_changes_reach_the_listener() {
        let (_d, _k, s) = fresh();
        let store = Arc::new(s);
        let row = store::add(&store, &spec("off", "npx")).unwrap();
        let m = Arc::new(Manager::default());
        let seen: Arc<Mutex<Vec<(i64, Status)>>> = Arc::new(Mutex::new(Vec::new()));
        let seen2 = Arc::clone(&seen);
        m.on_change(Box::new(move |id, status| {
            seen2.lock().unwrap().push((id, status));
        }));
        m.start(store, row.id);
        wait_for(&m, row.id, 5, |s| *s == Status::Stopped).await;
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen,
            vec![(row.id, Status::Starting), (row.id, Status::Stopped)]
        );
        assert_eq!(m.statuses().get(&row.id), Some(&Status::Stopped));
        assert!(m.ready_ids().is_empty());
    }

    /// A server that never quits by itself: it answers the handshake, writes
    /// its process id, and keeps running after its input closes. An update or
    /// a normal exit must not leave such a process behind.
    #[cfg(windows)]
    #[tokio::test]
    async fn stop_all_ends_a_server_that_will_not_quit() {
        const SERVER: &str = r#"
[IO.File]::WriteAllText($env:NART_TEST_PID, "$PID")
while ($null -ne ($line = [Console]::In.ReadLine())) {
  $m = $line | ConvertFrom-Json
  if ($m.method -eq 'initialize') {
    $r = '{"protocolVersion":"' + $m.params.protocolVersion + '","capabilities":{"tools":{}},"serverInfo":{"name":"t","version":"1"}}'
  } elseif ($m.method -eq 'tools/list') { $r = '{"tools":[]}' } else { continue }
  [Console]::Out.WriteLine('{"jsonrpc":"2.0","id":' + $m.id + ',"result":' + $r + '}')
}
Start-Sleep -Seconds 600
"#;
        fn running(pid: sysinfo::Pid) -> bool {
            let mut sys = sysinfo::System::new();
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
            sys.process(pid).is_some()
        }

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("server.ps1");
        std::fs::write(&script, SERVER).unwrap();
        let pid_file = dir.path().join("pid");
        let (_d, _k, s) = fresh();
        let store = Arc::new(s);
        let mut server = spec("stubborn", "powershell");
        server.args = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]
            .map(String::from)
            .to_vec();
        server.args.push(script.to_string_lossy().into_owned());
        server.env.insert(
            "NART_TEST_PID".into(),
            pid_file.to_string_lossy().into_owned(),
        );
        let row = store::add(&store, &server).unwrap();
        set_enabled(&store, row.id, true).unwrap();
        store::set_confirmed(&store, row.id, true).unwrap();
        let m = Arc::new(Manager::default());
        m.start(Arc::clone(&store), row.id);
        let status = wait_for(&m, row.id, 60, |s| {
            matches!(s, Status::Ready | Status::Failed { .. })
        })
        .await;
        assert_eq!(status, Status::Ready);
        let pid: u32 = std::fs::read_to_string(&pid_file).unwrap().parse().unwrap();
        let pid = sysinfo::Pid::from_u32(pid);
        assert!(running(pid), "the server was not running to begin with");

        m.stop_all().await;
        let deadline = Instant::now() + Duration::from_secs(10);
        while running(pid) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!running(pid), "the server outlived stop_all");
    }

    #[tokio::test]
    #[ignore = "needs npx and downloads @modelcontextprotocol/server-filesystem"]
    async fn live_filesystem_server_lists_and_reads_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hello.txt");
        std::fs::write(&file, "hello from nart").unwrap();
        let (_d, _k, s) = fresh();
        let store = Arc::new(s);
        let row = store::add(
            &store,
            &ServerSpec {
                name: "files".into(),
                command: "npx".into(),
                args: vec![
                    "-y".into(),
                    "@modelcontextprotocol/server-filesystem".into(),
                    dir.path().to_string_lossy().into_owned(),
                ],
                env: BTreeMap::new(),
            },
        )
        .unwrap();
        store::set_confirmed(&store, row.id, true).unwrap();
        let m = Arc::new(Manager::default());
        m.start(Arc::clone(&store), row.id);
        let status = wait_for(&m, row.id, 120, |s| {
            matches!(s, Status::Ready | Status::Failed { .. })
        })
        .await;
        assert_eq!(status, Status::Ready);
        assert!(m.ready_ids().contains(&row.id));

        let (text, ok) = m
            .call(
                row.id,
                "read_text_file",
                json!({"path": file.to_string_lossy()}),
            )
            .await;
        assert!(ok, "call failed: {text}");
        assert!(text.contains("hello from nart"), "got: {text}");

        m.stop_all().await;
        assert_eq!(m.status(row.id), Status::Stopped);
    }

    #[tokio::test]
    async fn unreadable_store_row_stops_cleanly() {
        let (_d, _k, s) = fresh();
        let store = Arc::new(s);
        let m = Arc::new(Manager::default());
        m.start(store, 123);
        let status = wait_for(&m, 123, 5, |s| *s == Status::Stopped).await;
        assert_eq!(status, Status::Stopped);
        assert!(m.stderr_tail(123).is_empty());
    }

    #[test]
    fn status_serializes_with_kind_tag() {
        assert_eq!(
            serde_json::to_string(&Status::Stopped).unwrap(),
            r#"{"kind":"stopped"}"#
        );
        assert_eq!(
            serde_json::to_string(&Status::Failed {
                message: "bad".into()
            })
            .unwrap(),
            r#"{"kind":"failed","message":"bad"}"#
        );
    }
}
