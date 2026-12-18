use crate::store::Store;
use crate::store::projects::{self, ProjectId};
use rusqlite::{OptionalExtension, params};
use std::path::Path;

const MSG_NO_FILES: &str = "The folder has no readable files.";
const MSG_CONTINUES: &str = "\n[…the file continues]";
const MSG_NO_FOLDER: &str = "This project has no folder.";
const MSG_UNREADABLE: &str = "The file could not be read.";

pub fn list(store: &Store, project: ProjectId) -> String {
    let conn = store.conn();
    let mut stmt = match conn.prepare(
        "SELECT rel_path FROM project_files
          WHERE project_id = ?1 AND status = 'ok'
          ORDER BY rel_path LIMIT 201",
    ) {
        Ok(s) => s,
        Err(_) => return MSG_NO_FILES.into(),
    };
    let rows = match stmt.query_map(params![project.0], |r| r.get::<_, String>(0)) {
        Ok(rows) => rows,
        Err(_) => return MSG_NO_FILES.into(),
    };
    let paths: Vec<String> = rows.flatten().collect();
    if paths.is_empty() {
        return MSG_NO_FILES.into();
    }
    let more = paths.len() > 200;
    let mut out = paths
        .iter()
        .take(200)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    if more {
        out.push_str("\n…and more files not shown.");
    }
    out
}

pub(crate) struct PreparedRead {
    root: String,
    rel_path: String,
    path: String,
}

fn no_file(path: &str) -> String {
    format!("There is no file called {path} in the folder.")
}

pub(crate) fn prepare(
    store: &Store,
    project: ProjectId,
    path: &str,
) -> Result<PreparedRead, String> {
    let trimmed = path.trim();
    let normalized = trimmed.replace('\\', "/");
    let alt = trimmed.replace('/', "\\");
    let found = {
        let conn = store.conn();
        lookup(&conn, project, &normalized, &alt)?
    };
    let Some(rel_path) = found else {
        return Err(no_file(path));
    };
    let root = projects::get(store, project)
        .map_err(|e| e.to_string())?
        .folder
        .ok_or_else(|| MSG_NO_FOLDER.to_string())?;
    Ok(PreparedRead {
        root,
        rel_path,
        path: path.to_string(),
    })
}

fn lookup(
    conn: &rusqlite::Connection,
    project: ProjectId,
    normalized: &str,
    alt: &str,
) -> Result<Option<String>, String> {
    const SQL: &str = "SELECT rel_path FROM project_files
        WHERE project_id = ?1 AND status = 'ok' AND rel_path = ?2";
    let query = |rel: &str| -> Result<Option<String>, String> {
        conn.query_row(SQL, params![project.0, rel], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())
    };
    if let Some(found) = query(normalized)? {
        return Ok(Some(found));
    }
    if alt != normalized {
        return query(alt);
    }
    Ok(None)
}

pub(crate) fn read_prepared(prepared: PreparedRead, max_chars: usize) -> Result<String, String> {
    let root_c = std::fs::canonicalize(&prepared.root).map_err(|_| MSG_UNREADABLE.to_string())?;
    let joined = Path::new(&prepared.root).join(&prepared.rel_path);
    let file_c = std::fs::canonicalize(&joined).map_err(|_| MSG_UNREADABLE.to_string())?;
    if !file_c.starts_with(&root_c) {
        return Err(no_file(&prepared.path));
    }
    let extracted = crate::chat::attachments::extract(&file_c).map_err(|e| e.to_string())?;
    let mut text = extracted.text;
    if text.chars().count() > max_chars {
        let end = text
            .char_indices()
            .nth(max_chars)
            .map_or(text.len(), |(i, _)| i);
        text.truncate(end);
        text.push_str(MSG_CONTINUES);
    }
    Ok(text)
}

pub fn read(
    store: &Store,
    project: ProjectId,
    path: &str,
    max_chars: usize,
) -> Result<String, String> {
    let prepared = prepare(store, project, path)?;
    read_prepared(prepared, max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::fresh;

    fn project_with_folder(store: &Store, root: &Path) -> ProjectId {
        let p = projects::create(store, "Project").unwrap();
        projects::set_folder(store, p.id, Some(root.to_str().unwrap())).unwrap();
        p.id
    }

    fn add_row(store: &Store, project: ProjectId, rel_path: &str, status: &str) {
        store
            .conn()
            .execute(
                "INSERT INTO project_files (project_id, rel_path, size, mtime, status)
                 VALUES (?1, ?2, 0, 0, ?3)",
                params![project.0, rel_path, status],
            )
            .unwrap();
    }

    #[test]
    fn list_is_sorted_and_empty_says_so() {
        let (_d, _k, store) = fresh();
        let p = projects::create(&store, "P").unwrap();
        assert_eq!(list(&store, p.id), MSG_NO_FILES);
        add_row(&store, p.id, "b.txt", "ok");
        add_row(&store, p.id, "a.txt", "ok");
        add_row(&store, p.id, "c.txt", "skipped");
        assert_eq!(list(&store, p.id), "a.txt\nb.txt");
    }

    #[test]
    fn list_shows_at_most_200_and_says_more() {
        let (_d, _k, store) = fresh();
        let p = projects::create(&store, "P").unwrap();
        for i in 0..201 {
            add_row(&store, p.id, &format!("f{i:03}.txt"), "ok");
        }
        let out = list(&store, p.id);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 201);
        assert_eq!(lines[0], "f000.txt");
        assert_eq!(lines[199], "f199.txt");
        assert_eq!(lines[200], "…and more files not shown.");
    }

    #[test]
    fn reads_an_indexed_file() {
        let (_d, _k, store) = fresh();
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("notes.txt"), "hello budget").unwrap();
        let id = project_with_folder(&store, &root);
        add_row(&store, id, "notes.txt", "ok");
        assert_eq!(read(&store, id, "notes.txt", 1000).unwrap(), "hello budget");
    }

    #[test]
    fn refuses_a_file_on_disk_that_is_not_indexed() {
        let (_d, _k, store) = fresh();
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("unindexed.txt"), "not indexed").unwrap();
        let id = project_with_folder(&store, &root);
        let err = read(&store, id, "unindexed.txt", 1000).unwrap_err();
        assert_eq!(err, "There is no file called unindexed.txt in the folder.");
    }

    #[test]
    fn refuses_an_indexed_row_that_points_outside_the_root() {
        let (_d, _k, store) = fresh();
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(outer.path().join("secret.txt"), "outside").unwrap();
        let id = project_with_folder(&store, &root);
        add_row(&store, id, "../secret.txt", "ok");
        let err = read(&store, id, "../secret.txt", 1000).unwrap_err();
        assert_eq!(err, "There is no file called ../secret.txt in the folder.");
    }

    #[test]
    fn refuses_a_skipped_row() {
        let (_d, _k, store) = fresh();
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("blob.bin"), "skipped body").unwrap();
        let id = project_with_folder(&store, &root);
        add_row(&store, id, "blob.bin", "skipped");
        let err = read(&store, id, "blob.bin", 1000).unwrap_err();
        assert_eq!(err, "There is no file called blob.bin in the folder.");
    }

    #[test]
    fn cuts_a_long_file_and_marks_it() {
        let (_d, _k, store) = fresh();
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("long.txt"), "abcdefghij").unwrap();
        let id = project_with_folder(&store, &root);
        add_row(&store, id, "long.txt", "ok");
        let out = read(&store, id, "long.txt", 4).unwrap();
        assert_eq!(out, "abcd\n[…the file continues]");
    }
}
