//! Turns an MCP tool result into the text a model sees.
use rmcp::model::{CallToolResult, ContentBlock};

/// Returns (text, ok). Text blocks are joined with blank lines; images and
/// other blocks become placeholders; structured output is used when there are
/// no blocks at all.
pub fn result_text(r: &CallToolResult) -> (String, bool) {
    let ok = r.is_error != Some(true);
    let mut parts = Vec::new();
    for block in &r.content {
        if let Some(text) = block.as_text() {
            parts.push(text.text.clone());
        } else if matches!(block, ContentBlock::Image(_)) {
            parts.push("[picture]".to_string());
        } else {
            parts.push("[other content]".to_string());
        }
    }
    let text = if !parts.is_empty() {
        parts.join("\n\n")
    } else if let Some(structured) = &r.structured_content {
        structured.to_string()
    } else {
        "(no output)".to_string()
    };
    (text, ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn result(v: serde_json::Value) -> CallToolResult {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn joins_text_blocks_with_blank_lines() {
        let r = result(json!({
            "content": [
                {"type": "text", "text": "first"},
                {"type": "text", "text": "second"}
            ]
        }));
        assert_eq!(result_text(&r), ("first\n\nsecond".to_string(), true));
    }

    #[test]
    fn replaces_images_and_other_blocks() {
        let r = result(json!({
            "content": [
                {"type": "text", "text": "before"},
                {"type": "image", "data": "AAAA", "mimeType": "image/png"},
                {"type": "audio", "data": "AAAA", "mimeType": "audio/wav"},
                {"type": "text", "text": "after"}
            ]
        }));
        assert_eq!(
            result_text(&r),
            (
                "before\n\n[picture]\n\n[other content]\n\nafter".to_string(),
                true
            )
        );
    }

    #[test]
    fn falls_back_to_structured_then_no_output() {
        let r = result(json!({
            "content": [],
            "structuredContent": {"a": 1, "b": [true, null]}
        }));
        assert_eq!(
            result_text(&r),
            (json!({"a": 1, "b": [true, null]}).to_string(), true)
        );
        let empty = result(json!({"content": []}));
        assert_eq!(result_text(&empty), ("(no output)".to_string(), true));
    }

    #[test]
    fn content_wins_over_structured_and_is_error_sets_ok_false() {
        let r = result(json!({
            "content": [{"type": "text", "text": "shown"}],
            "structuredContent": {"hidden": true},
            "isError": true
        }));
        assert_eq!(result_text(&r), ("shown".to_string(), false));
    }
}
