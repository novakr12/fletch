use serde::{Deserialize, Serialize};

/// Maximum number of structured result items honoured from a script's stdout.
pub const MAX_SCRIPT_RESULT_ITEMS: usize = 50;

/// A single structured result emitted by a script as JSON on stdout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptResultItem {
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub copy: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
}

fn trim_optional(value: Option<String>) -> Option<String> {
    value
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

impl ScriptResultItem {
    fn normalized(self) -> Self {
        Self {
            title: self.title.trim().to_string(),
            subtitle: self.subtitle.trim().to_string(),
            copy: trim_optional(self.copy),
            url: trim_optional(self.url),
            icon: trim_optional(self.icon),
        }
    }
}

/// Parse structured JSON results from a script's stdout.
///
/// Returns `None` when stdout does not look like a JSON array, when parsing fails,
/// or when no item has a non-blank title. Valid items are trimmed and capped at
/// [`MAX_SCRIPT_RESULT_ITEMS`].
pub fn parse_script_results(stdout: &str) -> Option<Vec<ScriptResultItem>> {
    let trimmed = stdout.trim();
    if !trimmed.starts_with('[') {
        return None;
    }
    let items: Vec<ScriptResultItem> = serde_json::from_str(trimmed).ok()?;
    let items: Vec<ScriptResultItem> = items
        .into_iter()
        .map(ScriptResultItem::normalized)
        .filter(|item| !item.title.is_empty())
        .take(MAX_SCRIPT_RESULT_ITEMS)
        .collect();
    if items.is_empty() {
        return None;
    }
    Some(items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_json_array() {
        let stdout = r#"[
            {"title": "Rust", "subtitle": "Language", "copy": "rust", "url": "https://rust-lang.org", "icon": "rust.png"},
            {"title": "Go"}
        ]"#;
        let items = parse_script_results(stdout).expect("should parse");
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0],
            ScriptResultItem {
                title: "Rust".to_string(),
                subtitle: "Language".to_string(),
                copy: Some("rust".to_string()),
                url: Some("https://rust-lang.org".to_string()),
                icon: Some("rust.png".to_string()),
            }
        );
        assert_eq!(
            items[1],
            ScriptResultItem {
                title: "Go".to_string(),
                subtitle: String::new(),
                copy: None,
                url: None,
                icon: None,
            }
        );
    }

    #[test]
    fn returns_none_for_plain_text_stdout() {
        assert_eq!(parse_script_results("just some output\nno json here"), None);
        assert_eq!(parse_script_results(""), None);
        assert_eq!(parse_script_results("{\"title\": \"object\"}"), None);
    }

    #[test]
    fn returns_none_for_empty_array() {
        assert_eq!(parse_script_results("[]"), None);
        assert_eq!(parse_script_results("  \n [ ] \n "), None);
    }

    #[test]
    fn trims_fields_and_drops_blank_titles() {
        let stdout = r#"[
            {"title": "  Keep Me  ", "subtitle": "  sub  ", "copy": "  cp  ", "url": "   ", "icon": "  ic  "},
            {"title": "   "},
            {"title": "", "subtitle": "no title"}
        ]"#;
        let items = parse_script_results(stdout).expect("should parse");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Keep Me");
        assert_eq!(items[0].subtitle, "sub");
        assert_eq!(items[0].copy, Some("cp".to_string()));
        assert_eq!(items[0].url, None);
        assert_eq!(items[0].icon, Some("ic".to_string()));
    }

    #[test]
    fn returns_none_when_every_title_is_blank() {
        let stdout = r#"[{"title": ""}, {"title": "  "}]"#;
        assert_eq!(parse_script_results(stdout), None);
    }

    #[test]
    fn caps_results_at_fifty_items() {
        let entries: Vec<String> = (0..60)
            .map(|i| format!("{{\"title\": \"Item {i}\"}}"))
            .collect();
        let stdout = format!("[{}]", entries.join(","));
        let items = parse_script_results(&stdout).expect("should parse");
        assert_eq!(items.len(), 50);
        assert_eq!(items[0].title, "Item 0");
        assert_eq!(items[49].title, "Item 49");
    }

    #[test]
    fn cap_applies_after_blank_titles_are_dropped() {
        let mut entries: Vec<String> = (0..55).map(|_| "{\"title\": \"\"}".to_string()).collect();
        entries.extend((0..50).map(|i| format!("{{\"title\": \"Item {i}\"}}")));
        let stdout = format!("[{}]", entries.join(","));
        let items = parse_script_results(&stdout).expect("should parse");
        assert_eq!(items.len(), 50);
        assert_eq!(items[0].title, "Item 0");
    }

    #[test]
    fn returns_none_for_malformed_json_array() {
        assert_eq!(parse_script_results("[{\"title\": }]"), None);
        assert_eq!(parse_script_results("[\"plain string\"]"), None);
    }

    #[test]
    fn title_is_required_for_every_item() {
        assert_eq!(parse_script_results(r#"[{"subtitle": "no title"}]"#), None);
        assert_eq!(
            parse_script_results(r#"[{"title": "A"}, {"subtitle": "no title"}]"#),
            None
        );
    }
}
