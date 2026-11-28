//! Ties the engine process to the app's lifetime on Windows.
//!
//! Every llama-server the app starts is put in one Windows Job Object that
//! has `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. The app never closes the job's
//! handle itself, so Windows closes it when the app's process ends, however
//! it ends (a normal close, a crash, Task Manager, a stopped dev run), and
//! that kills every process still in the job. The normal close also stops the
//! engine first (see `crate::shutdown_engine`); the job is the backstop.

use std::sync::OnceLock;

/// A Windows handle kept as a plain number so it can live in a static.
#[derive(Clone, Copy, Debug)]
pub struct JobHandle(usize);

/// Creates a job that kills its processes once its last handle closes.
pub fn create_kill_on_close_job() -> windows::core::Result<JobHandle> {
    use windows::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    // SAFETY: plain Win32 calls; `info` lives across the call and its size is passed.
    unsafe {
        let job = CreateJobObjectW(None, windows::core::PCWSTR::null())?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if let Err(e) = set {
            let _ = windows::Win32::Foundation::CloseHandle(job);
            return Err(e);
        }
        Ok(JobHandle(job.0 as usize))
    }
}

/// Puts the process behind `process` (a live process handle) in `job`.
pub fn assign(
    job: JobHandle,
    process: std::os::windows::io::RawHandle,
) -> windows::core::Result<()> {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::AssignProcessToJobObject;
    // SAFETY: both handles are valid for the duration of the call.
    unsafe {
        AssignProcessToJobObject(
            HANDLE(job.0 as *mut std::ffi::c_void),
            HANDLE(process.cast()),
        )
    }
}

/// Closes the job's handle. Processes still in it are killed.
#[cfg(test)]
pub fn close(job: JobHandle) {
    // SAFETY: the handle came from `create_kill_on_close_job` and is closed once.
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(windows::Win32::Foundation::HANDLE(
            job.0 as *mut std::ffi::c_void,
        ));
    }
}

/// The app-wide job, created on first use and never closed.
fn app_job() -> Option<JobHandle> {
    static JOB: OnceLock<Option<JobHandle>> = OnceLock::new();
    *JOB.get_or_init(|| match create_kill_on_close_job() {
        Ok(j) => Some(j),
        Err(e) => {
            crate::log_error!("engine job object could not be created: {e}");
            None
        }
    })
}

/// Ties `process` to the app's lifetime. Returns the raw reason on failure
/// (the caller logs it; the engine still runs, it is only less tidy).
pub fn tie_to_app(process: std::os::windows::io::RawHandle) -> std::result::Result<(), String> {
    let job = app_job().ok_or("no job object")?;
    assign(job, process).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use std::time::{Duration, Instant};

    fn wait_exit(child: &mut std::process::Child, within: Duration) -> bool {
        let deadline = Instant::now() + within;
        while Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// A sleeping helper (ping on the loopback address, about a minute) is
    /// killed as soon as the job's last handle closes.
    #[test]
    fn closing_the_job_kills_the_child() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let job = create_kill_on_close_job().unwrap();
        assign(job, child.as_raw_handle()).unwrap();
        assert!(
            !wait_exit(&mut child, Duration::from_millis(300)),
            "the helper exited by itself"
        );
        close(job);
        let killed = wait_exit(&mut child, Duration::from_secs(5));
        if !killed {
            let _ = child.kill();
        }
        assert!(killed, "the child outlived its job");
    }

    #[test]
    fn the_app_job_accepts_a_child() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let r = tie_to_app(child.as_raw_handle());
        let _ = child.kill();
        let _ = child.wait();
        r.unwrap();
    }
}
