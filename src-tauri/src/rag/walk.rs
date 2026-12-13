//! Finding the readable files of a project's folder.
//!
//! Only `std::fs` is used: a plain recursive walk that never follows a
//! symlink, skips the usual build and dependency folders, and leaves the
//! folder exactly as it found it.

use crate::chat::attachments::MAX_FILE_BYTES;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Most files a project index will hold.
pub const MAX_FILES: usize = 5000;
/// Folder names whose contents are not part of a project.
pub const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    "dist",
    "build",
    "__pycache__",
    ".venv",
    "venv",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundFile {
    /// Path inside the folder, with `/` separators.
    pub rel_path: String,
    pub abs: PathBuf,
    pub size: u64,
    /// Seconds since the Unix epoch.
    pub mtime: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk {
    pub files: Vec<FoundFile>,
    /// Files that were found but left out because the limit was reached.
    pub left_out: usize,
}

/// Recursive, sorted by `rel_path`. Dot entries, `SKIP_DIRS`, symlinks,
/// unreadable entries and files over the attachment limit are skipped.
pub fn walk(root: &Path) -> Walk {
    walk_with_cap(root, MAX_FILES)
}

fn walk_with_cap(root: &Path, cap: usize) -> Walk {
    let mut out = Walk {
        files: Vec::new(),
        left_out: 0,
    };
    visit(root, "", cap, &mut out);
    out.files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

fn visit(dir: &Path, rel: &str, cap: usize, out: &mut Walk) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        // Never follow a link: it could leave the folder or loop.
        if kind.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let rel_path = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if kind.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            visit(&entry.path(), &rel_path, cap, out);
        } else if kind.is_file() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.len() > MAX_FILE_BYTES {
                continue;
            }
            if out.files.len() >= cap {
                out.left_out += 1;
                continue;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            out.files.push(FoundFile {
                rel_path,
                abs: entry.path(),
                size: meta.len(),
                mtime,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, body: &str) {
        let p = dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(p, body).unwrap();
    }

    #[test]
    fn walks_sorted_skips_dot_and_build_dirs() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "b.txt", "b");
        write(d.path(), "a.md", "a");
        write(d.path(), "dir/c.txt", "c");
        write(d.path(), ".hidden.txt", "hidden");
        write(d.path(), "dir/.also-hidden", "hidden");
        write(d.path(), "node_modules/pkg/index.js", "no");
        write(d.path(), "target/debug/out.txt", "no");
        let w = walk(d.path());
        assert_eq!(
            w.files
                .iter()
                .map(|f| f.rel_path.as_str())
                .collect::<Vec<_>>(),
            ["a.md", "b.txt", "dir/c.txt"]
        );
        assert!(
            w.files
                .iter()
                .all(|f| f.rel_path.contains('/') || !f.rel_path.contains('\\'))
        );
        assert!(w.files.iter().all(|f| f.mtime > 0));
        assert_eq!(w.left_out, 0);
    }

    #[test]
    fn cap_counts_the_rest_as_left_out() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), "a.txt", "a");
        write(d.path(), "b.txt", "b");
        write(d.path(), "c.txt", "c");
        let w = walk_with_cap(d.path(), 2);
        assert_eq!(w.files.len(), 2);
        assert_eq!(w.left_out, 1);
    }

    #[test]
    fn a_missing_root_is_an_empty_walk() {
        let d = tempfile::tempdir().unwrap();
        let w = walk(&d.path().join("gone"));
        assert!(w.files.is_empty());
        assert_eq!(w.left_out, 0);
    }
}
