//! Finds the program a connection names, using PATH and PATHEXT on Windows.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

fn extensions(pathext: Option<&OsStr>) -> Vec<String> {
    let raw = match pathext {
        Some(p) => p.to_string_lossy().into_owned(),
        None => DEFAULT_PATHEXT.to_string(),
    };
    raw.split(';')
        .filter_map(|part| {
            let part = part.trim();
            if part.is_empty() {
                None
            } else if part.starts_with('.') {
                Some(part.to_string())
            } else {
                Some(format!(".{part}"))
            }
        })
        .collect()
}

/// Returns `candidate` if it is a file. On Windows it first looks up the
/// actual casing in the directory, because extension probing may differ in
/// case from the file on disk.
fn existing(candidate: PathBuf) -> Option<PathBuf> {
    if !candidate.is_file() {
        return None;
    }
    #[cfg(windows)]
    {
        if let (Some(parent), Some(name)) = (candidate.parent(), candidate.file_name()) {
            let want = name.to_string_lossy();
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.flatten() {
                    if entry
                        .file_name()
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&want)
                    {
                        return Some(entry.path());
                    }
                }
            }
        }
    }
    Some(candidate)
}

fn has_separator(command: &str) -> bool {
    command.chars().any(std::path::is_separator)
}

/// Resolves `command` against an explicit PATH and PATHEXT.
pub fn resolve(
    command: &str,
    path_var: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> Option<PathBuf> {
    if command.is_empty() {
        return None;
    }
    let exts = extensions(pathext);
    if has_separator(command) || Path::new(command).is_absolute() {
        let path = PathBuf::from(command);
        if path.is_file() {
            return Some(path);
        }
        #[cfg(windows)]
        if path.extension().is_none() {
            for ext in &exts {
                let mut candidate = path.as_os_str().to_os_string();
                candidate.push(ext);
                if let Some(found) = existing(PathBuf::from(candidate)) {
                    return Some(found);
                }
            }
        }
        return None;
    }

    let path_var = path_var?;
    let has_extension = Path::new(command).extension().is_some();
    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if !has_extension {
            for ext in &exts {
                let candidate = dir.join(format!("{command}{ext}"));
                if let Some(found) = existing(candidate) {
                    return Some(found);
                }
            }
        }
        if let Some(found) = existing(dir.join(command)) {
            return Some(found);
        }
    }
    None
}

/// Resolves a command using this process's PATH and PATHEXT.
pub fn resolve_here(command: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH");
    let pathext = std::env::var_os("PATHEXT");
    resolve(command, path_var.as_deref(), pathext.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn path_env(dir: &Path) -> std::ffi::OsString {
        std::env::join_paths([dir]).unwrap()
    }

    #[test]
    fn finds_commands_by_pathext_or_bare_name() {
        let d = tempdir().unwrap();
        fs::write(d.path().join("npx.cmd"), "").unwrap();
        fs::write(d.path().join("tool.exe"), "").unwrap();
        fs::write(d.path().join("plain"), "").unwrap();
        let path = path_env(d.path());
        let pathext = OsStr::new(".COM;.EXE;.BAT;.CMD");
        assert_eq!(
            resolve("npx", Some(&path), Some(pathext)),
            Some(d.path().join("npx.cmd"))
        );
        assert_eq!(
            resolve("tool", Some(&path), Some(pathext)),
            Some(d.path().join("tool.exe"))
        );
        assert_eq!(
            resolve("plain", Some(&path), Some(pathext)),
            Some(d.path().join("plain"))
        );
        assert_eq!(resolve("missing", Some(&path), Some(pathext)), None);
        assert_eq!(resolve("npx", None, Some(pathext)), None);
    }

    #[test]
    fn absolute_and_relative_paths_work() {
        let d = tempdir().unwrap();
        let file = d.path().join("tool.exe");
        fs::write(&file, "").unwrap();
        let abs = file.to_str().unwrap();
        assert_eq!(
            resolve(abs, None, Some(OsStr::new(".EXE"))),
            Some(file.clone())
        );
        let no_ext = d.path().join("tool");
        assert_eq!(
            resolve(no_ext.to_str().unwrap(), None, Some(OsStr::new(".EXE"))),
            Some(file)
        );
        assert_eq!(
            resolve(d.path().join("missing").to_str().unwrap(), None, None),
            None
        );
        let path = path_env(d.path());
        let rel = format!(
            "{}{}tool.exe",
            d.path().display(),
            std::path::MAIN_SEPARATOR
        );
        assert_eq!(
            resolve(&rel, Some(&path), None),
            Some(d.path().join("tool.exe"))
        );
    }

    #[test]
    fn resolve_here_returns_none_for_a_missing_command() {
        assert_eq!(resolve_here("nart-no-such-command-xyz"), None);
    }
}
