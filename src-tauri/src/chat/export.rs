//! Exporting pages to files: one page or all of them, as Markdown or JSON.
//!
//! - Markdown is the readable copy: the active branch only (the path from the
//!   first message to the page's current end), with a note where older
//!   messages were condensed and a note naming each attached file.
//! - JSON is the full copy: every message on every branch, every condensation
//!   and the full text of every attached file, enough to rebuild the page.
//!
//! The files are plain text. Nothing here encrypts them; Settings says so.
//! Paths come from the system's save and folder pickers. Network shares and
//! device paths are refused, the same as for attachments.

use crate::brand::APP_NAME;
use crate::chat::attachments::is_remote_or_device_path;
use crate::chat::tree;
use crate::error::{AppError, Result};
use crate::store::Store;
use crate::store::conversations::{
    self, Condensation, ConversationId, ConversationSummary, Message, MessageId, MessageStatus,
    Role,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The version of the JSON layout, for whoever reads the file later.
pub const JSON_FORMAT_VERSION: u32 = 1;

pub const MSG_REMOTE_DEST: &str =
    "Files can only be saved to a folder on this computer. Choose a folder on this computer.";
pub const MSG_BAD_DEST: &str = "That location could not be used. Choose where to save it again.";
pub fn msg_wrong_extension(format: ExportFormat) -> String {
    format!(
        "Give the file a name ending in .{}, then save again.",
        format.extension()
    )
}
pub const MSG_WRITE_FAILED: &str = "The file could not be saved there. Check that the folder exists and is not read-only, then try again.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Markdown,
    Json,
}

impl ExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Markdown => "md",
            ExportFormat::Json => "json",
        }
    }
}

// ------------------------------------------------------------------ JSON

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedFile {
    pub filename: String,
    pub byte_size: u32,
    pub extracted_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedMessage {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub role: Role,
    pub content: String,
    pub status: MessageStatus,
    pub created_at: i64,
    pub token_count: Option<u32>,
    pub attachments: Vec<ExportedFile>,
    /// For a note that the model was switched here: its data, for example
    /// `{"switch":"model","to":"Qwen3.5 9B","where":"remote"}`. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marker: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedCondensation {
    pub id: i64,
    pub first_message_id: i64,
    pub last_message_id: i64,
    pub summary: String,
    pub token_count: u32,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedPage {
    pub app: String,
    pub format_version: u32,
    pub id: i64,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
    /// Where the page currently ends: the last message of the branch that is shown.
    pub active_leaf_id: Option<i64>,
    /// Every message, on every branch, oldest first. `parent_id` links the tree.
    pub messages: Vec<ExportedMessage>,
    pub condensations: Vec<ExportedCondensation>,
}

/// The whole page as data: every branch, condensation and file.
pub fn page_data(store: &Store, id: ConversationId) -> Result<ExportedPage> {
    let summary = conversations::get_conversation(store, id)?;
    let mut messages = Vec::new();
    for m in conversations::all_messages(store, id)? {
        let attachments = conversations::attachments_for(store, m.id)?
            .into_iter()
            .map(|a| ExportedFile {
                filename: a.filename,
                byte_size: a.byte_size,
                extracted_text: a.extracted_text,
            })
            .collect();
        messages.push(ExportedMessage {
            id: m.id.0,
            parent_id: m.parent_id.map(|p| p.0),
            role: m.role,
            content: m.content,
            status: m.status,
            created_at: m.created_at,
            token_count: m.token_count,
            attachments,
            marker: m
                .marker
                .as_deref()
                .and_then(|raw| serde_json::from_str(raw).ok()),
        });
    }
    let condensations = conversations::condensations_for(store, id)?
        .into_iter()
        .map(|c| ExportedCondensation {
            id: c.id,
            first_message_id: c.first_message_id.0,
            last_message_id: c.last_message_id.0,
            summary: c.summary,
            token_count: c.token_count,
            created_at: c.created_at,
        })
        .collect();
    Ok(ExportedPage {
        app: APP_NAME.to_string(),
        format_version: JSON_FORMAT_VERSION,
        id: summary.id.0,
        title: summary.title,
        created_at: summary.created_at,
        updated_at: summary.updated_at,
        active_leaf_id: summary.active_leaf_id.map(|m| m.0),
        messages,
        condensations,
    })
}

pub fn export_json(store: &Store, id: ConversationId) -> Result<String> {
    Ok(serde_json::to_string_pretty(&page_data(store, id)?)?)
}

// -------------------------------------------------------------- Markdown

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn kib(bytes: u32) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", f64::from(bytes) / (1024.0 * 1024.0))
    } else {
        format!("{} KB", bytes.div_ceil(1024).max(1))
    }
}

fn status_note(m: &Message) -> Option<&'static str> {
    match m.status {
        MessageStatus::Complete | MessageStatus::Streaming => None,
        MessageStatus::Stopped => Some("This reply was stopped before it finished."),
        MessageStatus::Interrupted => Some("This reply was interrupted before it finished."),
        MessageStatus::Error => Some("This reply ended with an error."),
    }
}

/// The block for each condensation that ends at message `after`. Written for
/// every kind of row, so a summary never vanishes because its anchor is a marker.
fn write_condensations(out: &mut String, condensations: &[Condensation], after: MessageId) {
    for c in condensations.iter().filter(|c| c.last_message_id == after) {
        out.push_str("\n> Older messages up to here were condensed to save memory. The model read this summary instead:\n>\n");
        for line in c.summary.trim().lines() {
            out.push_str(&format!("> {line}\n"));
        }
    }
}

/// The readable copy: the active branch only.
pub fn export_markdown(store: &Store, id: ConversationId) -> Result<String> {
    let page = conversations::get_conversation(store, id)?;
    let path = match page.active_leaf_id {
        Some(leaf) => tree::path_to(store, leaf)?,
        None => Vec::new(),
    };
    let condensations = conversations::condensations_for(store, id)?;
    let mut out = format!("# {}\n", one_line(&page.title));
    if path.is_empty() {
        out.push_str("\nThis page is empty.\n");
    }
    for m in &path {
        if m.marker.is_some() {
            // A switch is one quiet line, with no speaker and none of the
            // marker's stored text.
            if let Some(sw) = m.switch_marker() {
                if sw.switch == "preset" {
                    out.push_str(&format!("\n*Preset changed to {}.*\n", one_line(&sw.to)));
                    write_condensations(&mut out, &condensations, m.id);
                    continue;
                }
                let place = if sw.place == "remote" {
                    "your remote engine"
                } else {
                    "this computer"
                };
                out.push_str(&format!(
                    "\n*Switched to {} on {place}.*\n",
                    one_line(&sw.to)
                ));
            }
            write_condensations(&mut out, &condensations, m.id);
            continue;
        }
        let who = match m.role {
            Role::User => "You",
            Role::Assistant => "Assistant",
            Role::System => "Note",
        };
        out.push_str(&format!("\n**{who}**\n\n"));
        let files = conversations::attachments_for(store, m.id)?;
        if !files.is_empty() {
            let list: Vec<String> = files
                .iter()
                .map(|f| format!("{} ({})", one_line(&f.filename), kib(f.byte_size)))
                .collect();
            out.push_str(&format!("*Attached: {}*\n\n", list.join(", ")));
        }
        if m.role == Role::Assistant
            && let Some(r) = &m.reasoning
            && !r.trim().is_empty()
        {
            out.push_str("> **Thinking**\n>\n");
            for line in r.trim_end().lines() {
                if line.is_empty() {
                    out.push_str(">\n");
                } else {
                    out.push_str(&format!("> {line}\n"));
                }
            }
            out.push('\n');
        }
        out.push_str(m.content.trim_end());
        out.push('\n');
        if let Some(note) = status_note(m) {
            out.push_str(&format!("\n*{note}*\n"));
        }
        // A condensation ending here: later, the model read this summary
        // instead of everything up to this point.
        write_condensations(&mut out, &condensations, m.id);
    }
    Ok(out)
}

pub fn render(store: &Store, id: ConversationId, format: ExportFormat) -> Result<String> {
    match format {
        ExportFormat::Markdown => export_markdown(store, id),
        ExportFormat::Json => export_json(store, id),
    }
}

// ----------------------------------------------------------------- files

/// Refuses paths that are not a plain local absolute path.
pub fn check_dest(path: &Path) -> Result<()> {
    if is_remote_or_device_path(path) {
        return Err(AppError::Invalid(MSG_REMOTE_DEST.into()));
    }
    if !path.is_absolute() {
        return Err(AppError::Invalid(MSG_BAD_DEST.into()));
    }
    Ok(())
}

fn write_failed(path: &Path, e: &std::io::Error) -> AppError {
    // The detail goes to the log; the screen gets plain words.
    // Only the kind of target: the path can hold a user name or a title.
    let what = if path.extension().is_some() {
        format!("a file (.{})", path.extension().unwrap().to_string_lossy())
    } else {
        "a folder".to_string()
    };
    crate::log_error!("export write failed for {what}: {e}");
    AppError::Invalid(MSG_WRITE_FAILED.into())
}

/// Whether `path` ends in `.ext` (any letter case).
pub fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// Writes one page to `dest`, the exact file the user picked.
pub fn write_one(
    store: &Store,
    id: ConversationId,
    format: ExportFormat,
    dest: &Path,
) -> Result<()> {
    check_dest(dest)?;
    if dest.is_dir() {
        return Err(AppError::Invalid(MSG_BAD_DEST.into()));
    }
    // Only a Markdown or JSON file, matching the format: never a program
    // or a document of another kind.
    if !has_extension(dest, format.extension()) {
        return Err(AppError::Invalid(msg_wrong_extension(format)));
    }
    let text = render(store, id, format)?;
    std::fs::write(dest, text).map_err(|e| write_failed(dest, &e))
}

/// A file name for a page: its title with the characters Windows does not
/// allow removed, then the id (so two pages with one title never collide).
pub fn file_name(title: &str, id: ConversationId, format: ExportFormat) -> String {
    const RESERVED: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    let cleaned: String = one_line(title)
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let cleaned = one_line(&cleaned);
    let mut base: String = cleaned.chars().take(60).collect();
    base = base
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .to_string();
    if base.is_empty() || RESERVED.contains(&base.to_lowercase().as_str()) {
        base = "page".to_string();
    }
    format!("{base} ({}).{}", id.0, format.extension())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportAllResult {
    /// The new folder the files were written to.
    pub folder: String,
    pub count: u32,
}

/// Creates a new folder next to nothing else: "Nart export", then
/// "Nart export 2" and so on, so existing files are never overwritten.
fn new_export_folder(parent: &Path) -> Result<PathBuf> {
    for n in 1..=999 {
        let name = if n == 1 {
            format!("{APP_NAME} export")
        } else {
            format!("{APP_NAME} export {n}")
        };
        let p = parent.join(name);
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(write_failed(&p, &e)),
        }
    }
    Err(AppError::Invalid(MSG_WRITE_FAILED.into()))
}

/// Writes every page, one file each, into a new folder inside `dest_dir`.
/// When any comparison was voted on, one more file holds them
/// (`comparisons.json` / `comparisons.md`); `count` is still the pages.
pub fn write_all(store: &Store, format: ExportFormat, dest_dir: &Path) -> Result<ExportAllResult> {
    check_dest(dest_dir)?;
    if !dest_dir.is_dir() {
        return Err(AppError::Invalid(MSG_BAD_DEST.into()));
    }
    let pages: Vec<ConversationSummary> = conversations::list_conversations(store, None)?;
    let comparisons = crate::compare::export::render(store, format)?;
    let folder = new_export_folder(dest_dir)?;
    for p in &pages {
        let text = render(store, p.id, format)?;
        let file = folder.join(file_name(&p.title, p.id, format));
        std::fs::write(&file, text).map_err(|e| write_failed(&file, &e))?;
    }
    if let Some(text) = comparisons {
        let file = folder.join(crate::compare::export::file_name(format));
        std::fs::write(&file, text).map_err(|e| write_failed(&file, &e))?;
    }
    Ok(ExportAllResult {
        folder: folder.to_string_lossy().into_owned(),
        count: u32::try_from(pages.len()).unwrap_or(u32::MAX),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::conversations::*;
    use crate::store::testutil::fresh;

    fn msg(
        s: &Store,
        c: ConversationId,
        parent: Option<MessageId>,
        role: Role,
        text: &str,
    ) -> MessageId {
        let mut m = NewMessage::user(c, parent, text);
        m.role = role;
        insert_message(s, m).unwrap()
    }

    /// u1 -> a1 -> u2 -> a2 (shown), and a1 -> u2b -> a2b (an edited branch).
    /// The active leaf is a2. One file on u1, one condensation ending at a1.
    struct Page {
        c: ConversationId,
        ids: [MessageId; 6],
    }

    fn page(s: &Store) -> Page {
        let c = create_conversation(s, "Weekend plans", None, None).unwrap();
        let (u1, _) = insert_exchange_with(
            s,
            Some(NewMessage::user(c, None, "Where should I go?")),
            &[NewAttachment {
                filename: "budget.csv".into(),
                extracted_text: "a,b\n1,2".into(),
                byte_size: 7,
                picture: None,
            }],
            NewMessage {
                conversation_id: c,
                parent_id: None,
                role: Role::Assistant,
                content: "Somewhere green.".into(),
                status: MessageStatus::Complete,
                model_id: None,
                token_count: None,
            },
        )
        .map(|(u, a)| (u.unwrap(), a))
        .unwrap();
        let a1 = children(s, u1).unwrap()[0].id;
        let u2 = msg(s, c, Some(a1), Role::User, "How far?");
        let a2 = msg(s, c, Some(u2), Role::Assistant, "Under four hours.");
        let u2b = msg(s, c, Some(a1), Role::User, "Something cheaper?");
        let a2b = msg(s, c, Some(u2b), Role::Assistant, "Camping.");
        set_active_leaf(s, c, a2).unwrap();
        insert_condensation(
            s,
            NewCondensation {
                conversation_id: c,
                first_message_id: u1,
                last_message_id: a1,
                summary: "The user wants a green weekend.".into(),
                token_count: 7,
            },
        )
        .unwrap();
        Page {
            c,
            ids: [u1, a1, u2, a2, u2b, a2b],
        }
    }

    #[test]
    fn export_markdown_includes_active_branch_only() {
        let (_d, _k, s) = fresh();
        let p = page(&s);
        let md = export_markdown(&s, p.c).unwrap();
        assert!(md.starts_with("# Weekend plans\n"));
        for kept in [
            "Where should I go?",
            "Somewhere green.",
            "How far?",
            "Under four hours.",
        ] {
            assert!(md.contains(kept), "missing {kept}");
        }
        // The edited branch is not in the readable copy.
        assert!(!md.contains("Something cheaper?"));
        assert!(!md.contains("Camping."));
        // Order is the order of the conversation.
        assert!(md.find("How far?").unwrap() < md.find("Under four hours.").unwrap());
        // Files are named with their size, not pasted in.
        assert!(md.contains("*Attached: budget.csv (1 KB)*"));
        assert!(!md.contains("a,b"));
        // The condensation is marked where it happened.
        assert!(md.contains("> The user wants a green weekend."));
        assert!(md.find("Somewhere green.").unwrap() < md.find("> The user wants").unwrap());
        assert!(md.find("> The user wants").unwrap() < md.find("How far?").unwrap());
        // The other branch becomes the shown one when it is the active leaf.
        set_active_leaf(&s, p.c, p.ids[5]).unwrap();
        let md = export_markdown(&s, p.c).unwrap();
        assert!(md.contains("Camping.") && !md.contains("Under four hours."));
    }

    #[test]
    fn markdown_notes_unfinished_replies_and_empty_pages() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "Empty\none", None, None).unwrap();
        let md = export_markdown(&s, c).unwrap();
        assert_eq!(md, "# Empty one\n\nThis page is empty.\n");

        let u = msg(&s, c, None, Role::User, "Hi");
        let mut a = NewMessage::user(c, Some(u), "Half a rep");
        a.role = Role::Assistant;
        a.status = MessageStatus::Interrupted;
        let a = insert_message(&s, a).unwrap();
        set_active_leaf(&s, c, a).unwrap();
        let md = export_markdown(&s, c).unwrap();
        assert!(md.contains("Half a rep"));
        assert!(md.contains("*This reply was interrupted before it finished.*"));
    }

    #[test]
    fn thinking_is_exported_as_a_quote_above_the_answer() {
        let (_d, _k, s) = fresh();
        let c = create_conversation(&s, "Think", None, None).unwrap();
        let u = msg(&s, c, None, Role::User, "q");
        let a = msg(&s, c, Some(u), Role::Assistant, "the answer");
        set_active_leaf(&s, c, a).unwrap();
        update_message_reasoning(&s, a, "step one\n\nstep two", Some(5)).unwrap();
        let md = export_markdown(&s, c).unwrap();
        assert!(
            md.contains(
                "**Assistant**\n\n> **Thinking**\n>\n> step one\n>\n> step two\n\nthe answer\n"
            ),
            "{md}"
        );

        // A reply with no reasoning exports exactly as before.
        let plain = msg(&s, c, Some(a), Role::Assistant, "plain");
        set_active_leaf(&s, c, plain).unwrap();
        let md = export_markdown(&s, c).unwrap();
        assert!(md.contains("**Assistant**\n\nplain\n"), "{md}");
    }

    fn switch_to(to: &str, place: &str) -> conversations::SwitchMarker {
        conversations::SwitchMarker {
            switch: "model".into(),
            to: to.into(),
            place: place.into(),
        }
    }

    #[test]
    fn markdown_shows_a_switch_as_one_quiet_line() {
        let (_d, _k, s) = fresh();
        let p = page(&s);
        let k = conversations::insert_switch_marker(&s, p.c, &switch_to("Qwen3.5 9B", "remote"))
            .unwrap()
            .unwrap();
        msg(&s, p.c, Some(k), Role::User, "And now?");
        set_active_leaf(&s, p.c, children(&s, k).unwrap()[0].id).unwrap();
        let md = export_markdown(&s, p.c).unwrap();
        assert!(md.contains("\n*Switched to Qwen3.5 9B on your remote engine.*\n"));
        // No speaker label and no raw marker text.
        assert!(!md.contains("**Note**"));
        assert!(!md.contains(conversations::MARKER_CONTENT));
        assert!(!md.contains("\"switch\""));
        // It sits between the messages it came between.
        assert!(md.find("Under four hours.").unwrap() < md.find("Switched to").unwrap());
        assert!(md.find("Switched to").unwrap() < md.find("And now?").unwrap());
        // The same page, switched to this computer.
        let k2 = conversations::insert_switch_marker(&s, p.c, &switch_to("Llama 3", "local"))
            .unwrap()
            .unwrap();
        set_active_leaf(&s, p.c, k2).unwrap();
        let md = export_markdown(&s, p.c).unwrap();
        assert!(md.contains("*Switched to Llama 3 on this computer.*"));
    }

    #[test]
    fn a_summary_survives_when_its_anchor_is_a_marker() {
        let (_d, _k, s) = fresh();
        let p = page(&s);
        let k = conversations::insert_switch_marker(&s, p.c, &switch_to("Llama 3", "local"))
            .unwrap()
            .unwrap();
        let u = msg(&s, p.c, Some(k), Role::User, "After the switch");
        set_active_leaf(&s, p.c, u).unwrap();
        // A condensation whose last message is the marker (the shape older
        // code could write).
        insert_condensation(
            &s,
            NewCondensation {
                conversation_id: p.c,
                first_message_id: p.ids[0],
                last_message_id: k,
                summary: "Everything before the switch.".into(),
                token_count: 4,
            },
        )
        .unwrap();
        let md = export_markdown(&s, p.c).unwrap();
        assert!(md.contains("> Everything before the switch."));
        let at = md.find("> Everything before").unwrap();
        assert!(md.find("*Switched to Llama 3").unwrap() < at);
        assert!(at < md.find("After the switch").unwrap());
    }

    #[test]
    fn json_keeps_a_switch_as_data() {
        let (_d, _k, s) = fresh();
        let p = page(&s);
        let k = conversations::insert_switch_marker(&s, p.c, &switch_to("Qwen3.5 9B", "remote"))
            .unwrap()
            .unwrap();
        let text = export_json(&s, p.c).unwrap();
        let back: ExportedPage = serde_json::from_str(&text).unwrap();
        assert_eq!(back, page_data(&s, p.c).unwrap());
        assert_eq!(back.messages.len(), 7);
        let row = back.messages.iter().find(|m| m.id == k.0).unwrap();
        assert_eq!(row.role, Role::System);
        assert_eq!(
            row.marker,
            Some(serde_json::json!({"switch":"model","to":"Qwen3.5 9B","where":"remote"}))
        );
        assert_eq!(back.active_leaf_id, Some(k.0));
        // Ordinary messages carry no marker.
        assert!(
            back.messages
                .iter()
                .filter(|m| m.id != k.0)
                .all(|m| m.marker.is_none())
        );
    }

    #[test]
    fn export_json_round_trips_tree() {
        let (_d, _k, s) = fresh();
        let p = page(&s);
        let text = export_json(&s, p.c).unwrap();
        let back: ExportedPage = serde_json::from_str(&text).unwrap();
        assert_eq!(back, page_data(&s, p.c).unwrap());
        assert_eq!(back.format_version, JSON_FORMAT_VERSION);
        assert_eq!(back.app, APP_NAME);

        // Every branch is there, and the parent links rebuild the same tree.
        assert_eq!(back.messages.len(), 6);
        let texts: Vec<&str> = back.messages.iter().map(|m| m.content.as_str()).collect();
        assert!(texts.contains(&"Something cheaper?") && texts.contains(&"Camping."));
        let [u1, a1, u2, a2, u2b, a2b] = p.ids.map(|m| m.0);
        let parent = |id: i64| back.messages.iter().find(|m| m.id == id).unwrap().parent_id;
        assert_eq!(parent(u1), None);
        assert_eq!(parent(a1), Some(u1));
        assert_eq!(parent(u2), Some(a1));
        assert_eq!(parent(u2b), Some(a1));
        assert_eq!(parent(a2), Some(u2));
        assert_eq!(parent(a2b), Some(u2b));
        assert_eq!(back.active_leaf_id, Some(a2));

        // The condensation and the file's full text are kept.
        assert_eq!(back.condensations.len(), 1);
        assert_eq!(back.condensations[0].last_message_id, a1);
        assert_eq!(
            back.condensations[0].summary,
            "The user wants a green weekend."
        );
        let first = back.messages.iter().find(|m| m.id == u1).unwrap();
        assert_eq!(first.attachments.len(), 1);
        assert_eq!(first.attachments[0].filename, "budget.csv");
        assert_eq!(first.attachments[0].extracted_text, "a,b\n1,2");
        // Roles and statuses are written as the words the interface uses.
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["messages"][0]["role"], "user");
        assert_eq!(v["messages"][0]["status"], "complete");
    }

    #[test]
    fn exporting_a_missing_page_is_not_found() {
        let (_d, _k, s) = fresh();
        assert!(matches!(
            export_markdown(&s, ConversationId(9)),
            Err(AppError::NotFound)
        ));
        assert!(matches!(
            export_json(&s, ConversationId(9)),
            Err(AppError::NotFound)
        ));
    }

    #[test]
    fn network_and_device_paths_are_refused_for_export() {
        let (d, _k, s) = fresh();
        let p = page(&s);
        for bad in [
            r"\\host\share\page.md",
            r"\\?\C:\page.md",
            r"\\.\PhysicalDrive0",
            "//host/share/page.md",
        ] {
            assert!(
                matches!(
                    write_one(&s, p.c, ExportFormat::Markdown, Path::new(bad)),
                    Err(AppError::Invalid(m)) if m == MSG_REMOTE_DEST
                ),
                "{bad}"
            );
            assert!(
                matches!(
                    write_all(&s, ExportFormat::Json, Path::new(bad)),
                    Err(AppError::Invalid(m)) if m == MSG_REMOTE_DEST
                ),
                "{bad}"
            );
        }
        // Only the right kind of file is written.
        for (fmt, name) in [
            (ExportFormat::Markdown, "page.exe"),
            (ExportFormat::Markdown, "page.json"),
            (ExportFormat::Markdown, "page"),
            (ExportFormat::Json, "page.md"),
        ] {
            let e = write_one(&s, p.c, fmt, &d.path().join(name)).unwrap_err();
            assert!(
                matches!(e, AppError::Invalid(m) if m == msg_wrong_extension(fmt)),
                "{name}"
            );
            assert!(!d.path().join(name).exists());
        }
        assert!(write_one(&s, p.c, ExportFormat::Markdown, &d.path().join("A.MD")).is_ok());
        // Relative paths and a folder in place of a file are refused too.
        assert!(matches!(
            write_one(&s, p.c, ExportFormat::Markdown, Path::new("page.md")),
            Err(AppError::Invalid(m)) if m == MSG_BAD_DEST
        ));
        assert!(matches!(
            write_one(&s, p.c, ExportFormat::Markdown, d.path()),
            Err(AppError::Invalid(m)) if m == MSG_BAD_DEST
        ));
        // Nothing was written next to the database.
        assert!(!d.path().join("page.md").exists());
    }

    #[test]
    fn write_one_saves_the_picked_file() {
        let (d, _k, s) = fresh();
        let p = page(&s);
        let md = d.path().join("page.md");
        write_one(&s, p.c, ExportFormat::Markdown, &md).unwrap();
        assert_eq!(
            std::fs::read_to_string(&md).unwrap(),
            export_markdown(&s, p.c).unwrap()
        );
        // A folder that does not exist gives a plain message.
        let err = write_one(
            &s,
            p.c,
            ExportFormat::Json,
            &d.path().join("nope").join("p.json"),
        )
        .unwrap_err();
        assert!(matches!(err, AppError::Invalid(m) if m == MSG_WRITE_FAILED));
    }

    #[test]
    fn write_all_makes_a_new_folder_with_one_file_per_page() {
        let (d, _k, s) = fresh();
        let p = page(&s);
        let other = create_conversation(&s, "Same: title?", None, None).unwrap();
        let same = create_conversation(&s, "Same: title?", None, None).unwrap();
        let out = tempfile::tempdir().unwrap();

        let r = write_all(&s, ExportFormat::Json, out.path()).unwrap();
        assert_eq!(r.count, 3);
        let folder = PathBuf::from(&r.folder);
        assert_eq!(folder, out.path().join("Nart export"));
        let mut names: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                format!("Same title ({}).json", other.0),
                format!("Same title ({}).json", same.0),
                format!("Weekend plans ({}).json", p.c.0),
            ]
        );
        // A second export never overwrites the first.
        let r2 = write_all(&s, ExportFormat::Markdown, out.path()).unwrap();
        assert_eq!(PathBuf::from(&r2.folder), out.path().join("Nart export 2"));
        assert!(
            std::fs::read_to_string(folder.join(format!("Weekend plans ({}).json", p.c.0)))
                .unwrap()
                .contains("Camping.")
        );
        // The picked path must be a real folder.
        assert!(matches!(
            write_all(&s, ExportFormat::Json, &d.path().join("missing")),
            Err(AppError::Invalid(m)) if m == MSG_BAD_DEST
        ));
    }

    #[test]
    fn export_all_includes_voted_comparisons() {
        use crate::store::compare::{
            Side, SideStatus, Verdict, cast_vote, create_session, set_side,
        };
        let (_d, _k, s) = fresh();
        create_conversation(&s, "A page", None, None).unwrap();
        let out = tempfile::tempdir().unwrap();
        let names = |folder: &str| -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(folder)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };

        // None at all, and one nobody voted on: no comparisons file.
        let r = write_all(&s, ExportFormat::Json, out.path()).unwrap();
        assert_eq!(names(&r.folder).len(), 1);
        let hidden =
            create_session(&s, "hidden prompt", (1, "Zebra-9B"), (2, "Quokka-4B")).unwrap();
        set_side(&s, hidden, Side::A, SideStatus::Done, Some("hidden a")).unwrap();
        set_side(&s, hidden, Side::B, SideStatus::Done, Some("hidden b")).unwrap();
        let r = write_all(&s, ExportFormat::Markdown, out.path()).unwrap();
        assert_eq!(names(&r.folder).len(), 1);

        // A voted one: the file appears (and the page count is still pages).
        let id = create_session(
            &s,
            "Why is the sky blue?",
            (1, "Zebra-9B"),
            (2, "Quokka-4B"),
        )
        .unwrap();
        set_side(&s, id, Side::A, SideStatus::Done, Some("Light scatters.")).unwrap();
        set_side(&s, id, Side::B, SideStatus::Done, Some("Because air.")).unwrap();
        cast_vote(&s, id, Verdict::Tie).unwrap();
        for (format, file) in [
            (ExportFormat::Json, "comparisons.json"),
            (ExportFormat::Markdown, "comparisons.md"),
        ] {
            let r = write_all(&s, format, out.path()).unwrap();
            assert_eq!(r.count, 1);
            assert!(names(&r.folder).contains(&file.to_string()));
            let text = std::fs::read_to_string(PathBuf::from(&r.folder).join(file)).unwrap();
            for must in [
                "Why is the sky blue?",
                "Light scatters.",
                "Because air.",
                "Zebra-9B",
                "Quokka-4B",
            ] {
                assert!(text.contains(must), "{file} lacks {must}");
            }
            assert!(!text.contains("hidden"), "{file} has an unvoted comparison");
        }
    }

    #[test]
    fn file_names_are_safe_on_windows() {
        let id = ConversationId(4);
        let f = |t: &str| file_name(t, id, ExportFormat::Markdown);
        assert_eq!(f("A/B:C*D?"), "A B C D (4).md");
        assert_eq!(f("CON"), "page (4).md");
        assert_eq!(f("  ..  "), "page (4).md");
        assert_eq!(f("what.."), "what (4).md");
        assert_eq!(f(&"x".repeat(200)).chars().count(), 60 + " (4).md".len());
        assert_eq!(f("tab\there"), "tab here (4).md");
    }
}
