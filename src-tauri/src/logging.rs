//! The release log: one small rotating file in the data folder.
//!
//! In a release build the app has no console, so this file is the only place
//! a raw cause (SQLite, keyring or OS text) can be read afterwards. It holds
//! diagnostics only: never message text, file contents, keys, connection
//! codes or addresses with a query. Callers pass short fixed descriptions
//! plus the raw cause of an error.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The active log file name.
pub const LOG_NAME: &str = "nart.log";
/// A file is closed and rotated once it would grow past this.
pub const MAX_BYTES: u64 = 1024 * 1024;
/// The active file plus older ones kept.
pub const KEEP_FILES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warn,
    Info,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
        }
    }
}

/// A rotating log file. `nart.log` is the newest; `nart.log.1` and
/// `nart.log.2` are older.
pub struct Logger {
    dir: PathBuf,
    cap: u64,
    keep: usize,
    size: u64,
}

impl Logger {
    pub fn new(dir: &Path, cap: u64, keep: usize) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let size = fs::metadata(dir.join(LOG_NAME))
            .map(|m| m.len())
            .unwrap_or(0);
        Ok(Self {
            dir: dir.to_path_buf(),
            cap,
            keep: keep.max(1),
            size,
        })
    }

    fn path(&self, n: usize) -> PathBuf {
        if n == 0 {
            self.dir.join(LOG_NAME)
        } else {
            self.dir.join(format!("{LOG_NAME}.{n}"))
        }
    }

    fn rotate(&mut self) -> std::io::Result<()> {
        let _ = fs::remove_file(self.path(self.keep - 1));
        for n in (0..self.keep - 1).rev() {
            if self.path(n).exists() {
                fs::rename(self.path(n), self.path(n + 1))?;
            }
        }
        self.size = 0;
        Ok(())
    }

    /// Appends one line, rotating first when it would pass the cap.
    pub fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        let bytes = line.len() as u64 + 1;
        if self.size > 0 && self.size + bytes > self.cap && self.rotate().is_err() {
            // The old file is locked or cannot move: keep writing to this
            // one rather than retrying the rename on every line.
            self.size = 0;
        }
        let mut f: File = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(0))?;
        writeln!(f, "{line}")?;
        self.size += bytes;
        Ok(())
    }
}

static LOGGER: Mutex<Option<Logger>> = Mutex::new(None);
/// Lines written before `init` (the data folder is not known yet). Written
/// out by `init`; dropped if it never runs.
static EARLY: Mutex<Vec<String>> = Mutex::new(Vec::new());
const EARLY_MAX: usize = 200;

/// Starts logging to `nart.log` in `data_dir`. Call it as early as possible.
/// A folder that cannot be written leaves logging off (debug builds still
/// print to the console).
pub fn init(data_dir: &Path) {
    match Logger::new(data_dir, MAX_BYTES, KEEP_FILES) {
        Ok(mut l) => {
            let early = std::mem::take(&mut *EARLY.lock().unwrap_or_else(|e| e.into_inner()));
            for line in early {
                let _ = l.write_line(&line);
            }
            *LOGGER.lock().unwrap_or_else(|e| e.into_inner()) = Some(l);
        }
        Err(e) => {
            #[cfg(debug_assertions)]
            eprintln!("log file could not be opened: {e}");
            #[cfg(not(debug_assertions))]
            let _ = e;
        }
    }
}

/// Days since 1970-01-01 to a civil date (proleptic Gregorian).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// `2026-11-28T14:03:09Z` for a Unix time in seconds.
fn timestamp(secs: i64) -> String {
    let (y, m, d) = civil(secs.div_euclid(86_400));
    let t = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}

fn format_line(level: Level, msg: &str) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // One entry per line, whatever the text holds.
    let one_line = msg.replace(['\r', '\n'], " ");
    format!("{} {:<5} {one_line}", timestamp(secs), level.label())
}

/// Writes one line to the log. Debug builds also print it to stderr.
pub fn log(level: Level, msg: &str) {
    let line = format_line(level, msg);
    #[cfg(debug_assertions)]
    eprintln!("{line}");
    match LOGGER.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        Some(l) => {
            let _ = l.write_line(&line);
        }
        None => {
            let mut early = EARLY.lock().unwrap_or_else(|e| e.into_inner());
            if early.len() < EARLY_MAX {
                early.push(line);
            }
        }
    }
}

/// `log(Level::Error, ..)` with `format!` arguments.
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::Level::Error, &format!($($arg)*)) };
}
/// `log(Level::Warn, ..)` with `format!` arguments.
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::Level::Warn, &format!($($arg)*)) };
}
/// `log(Level::Info, ..)` with `format!` arguments.
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { $crate::logging::log($crate::logging::Level::Info, &format!($($arg)*)) };
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Tests that touch the process-wide logger run one at a time.
    pub(crate) static GLOBAL: Mutex<()> = Mutex::new(());

    pub(crate) fn reset() {
        *LOGGER.lock().unwrap_or_else(|e| e.into_inner()) = None;
        EARLY.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    #[test]
    fn log_rotates_at_cap() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = Logger::new(dir.path(), MAX_BYTES, KEEP_FILES).unwrap();
        let line = "x".repeat(1000);
        // About 5 MB: far more than three files can hold.
        for _ in 0..5000 {
            l.write_line(&line).unwrap();
        }
        let mut names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["nart.log", "nart.log.1", "nart.log.2"]);
        for n in &names {
            let len = fs::metadata(dir.path().join(n)).unwrap().len();
            assert!(len <= MAX_BYTES, "{n} is {len} bytes");
        }
    }

    #[test]
    fn timestamps_are_utc_dates() {
        assert_eq!(timestamp(0), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(1_795_874_589), "2026-11-28T14:03:09Z");
        assert_eq!(timestamp(951_782_400), "2000-02-29T00:00:00Z");
    }

    #[test]
    fn entries_stay_on_one_line() {
        let line = format_line(Level::Error, "a\nb\r\nc");
        assert!(line.ends_with("ERROR a b  c"), "{line}");
    }

    #[test]
    fn app_error_logs_raw_cause() {
        use crate::error::AppError;
        let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        let dir = tempfile::tempdir().unwrap();
        init(dir.path());
        let e = AppError::Database("database is locked".into());
        // Sending the error to the window is what logs its cause.
        let sent = serde_json::to_value(&e).unwrap();
        assert!(!sent["message"].as_str().unwrap().contains("locked"));
        assert!(!e.to_string().contains("locked"));
        let text = fs::read_to_string(dir.path().join(LOG_NAME)).unwrap();
        assert!(text.contains("database is locked"), "{text}");
        reset();
    }

    #[test]
    fn early_lines_are_kept_until_init() {
        let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        log(Level::Error, "data folder unknown");
        let dir = tempfile::tempdir().unwrap();
        init(dir.path());
        log(Level::Info, "later");
        let text = fs::read_to_string(dir.path().join(LOG_NAME)).unwrap();
        let (a, b) = (
            text.find("data folder unknown").unwrap(),
            text.find("later").unwrap(),
        );
        assert!(a < b, "{text}");
        // Bounded.
        reset();
        for i in 0..EARLY_MAX + 50 {
            log(Level::Info, &format!("n{i}"));
        }
        assert_eq!(EARLY.lock().unwrap().len(), EARLY_MAX);
        reset();
    }

    #[test]
    fn serde_values_never_reach_the_log() {
        use crate::error::AppError;
        let _g = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
        reset();
        let dir = tempfile::tempdir().unwrap();
        init(dir.path());
        let err = serde_json::from_str::<bool>("\"sk-secret-hunter2\"").unwrap_err();
        assert!(
            err.to_string().contains("sk-secret"),
            "premise: serde quotes it"
        );
        let e: AppError = err.into();
        assert!(!format!("{e:?}").contains("sk-secret"));
        let _ = serde_json::to_value(&e).unwrap();
        crate::log_error!("{e:?}");
        let text = fs::read_to_string(dir.path().join(LOG_NAME)).unwrap();
        assert!(text.contains("line 1"), "{text}");
        assert!(
            !text.contains("sk-secret") && !text.contains("hunter2"),
            "{text}"
        );
        reset();
    }

    #[test]
    fn a_failed_rotation_does_not_stop_logging() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = Logger::new(dir.path(), 50, 3).unwrap();
        // A directory where nart.log.1 must go makes the rename fail.
        fs::create_dir(dir.path().join("nart.log.1")).unwrap();
        fs::write(dir.path().join("nart.log.1").join("x"), "x").unwrap();
        for _ in 0..10 {
            l.write_line(&"y".repeat(30)).unwrap();
        }
        assert!(fs::metadata(dir.path().join(LOG_NAME)).unwrap().len() >= 60);
    }
}
