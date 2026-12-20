mod runner;
mod store;
mod terminal;

pub use runner::{StreamingScript, run_script, spawn_script_stream};
pub use store::{
    create_script, create_script_in, delete_script, delete_script_in, discover_scripts,
    discover_scripts_in, humanize_filename, parse_script_metadata, read_script_body, update_script,
    update_script_in,
};
pub use terminal::{TerminalBuffer, apply_terminal_output, looks_like_password_prompt, strip_ansi};

use crate::calc::format_unix_utc;
use crate::now_unix_secs;
use std::path::PathBuf;

pub(crate) const MAX_METADATA_LINES: usize = 30;
pub(crate) const DEFAULT_TIMEOUT_SECS: u64 = 30;
pub(crate) const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub(crate) const MAX_LINE_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScriptMode {
    Silent,
    #[default]
    Compact,
    Full,
    Interactive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptCommand {
    pub id: String,
    pub title: String,
    pub description: String,
    pub mode: ScriptMode,
    pub path: PathBuf,
    pub needs_arg: bool,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptEvent {
    Output(String),
    Finished {
        success: bool,
        error: Option<String>,
    },
}

/// Expand snippet placeholders: `{date}`, `{time}`, `{iso}`, `{clipboard}`.
pub fn expand_snippet(template: &str, clipboard_text: &str) -> String {
    expand_snippet_at(template, clipboard_text, now_unix_secs())
}

pub fn expand_snippet_at(template: &str, clipboard_text: &str, now_secs: u64) -> String {
    let iso = format_unix_utc(now_secs);
    let date = &iso[..10];
    let time = &iso[11..19];
    template
        .replace("{iso}", &iso)
        .replace("{date}", date)
        .replace("{time}", time)
        .replace("{clipboard}", clipboard_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_snippet_placeholders() {
        let out = expand_snippet_at(
            "Date={date} Time={time} ISO={iso} Clip={clipboard}",
            "hello",
            1_700_000_000,
        );
        assert_eq!(
            out,
            "Date=2023-11-14 Time=22:13:20 ISO=2023-11-14T22:13:20Z Clip=hello"
        );
    }
}
