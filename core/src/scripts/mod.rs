pub mod provider;
mod runner;
mod store;
mod terminal;

pub use provider::{ScriptResultItem, parse_script_results};

#[cfg(unix)]
pub use runner::stop_running_scripts;
pub use runner::{
    StreamingScript, has_running_scripts, open_script_in_terminal, run_script, spawn_script_stream,
};
pub use store::{
    create_script, create_script_in, delete_script, delete_script_in, discover_scripts,
    discover_scripts_in, humanize_filename, parse_script_metadata, read_script_body, update_script,
    update_script_if_unchanged, update_script_in, update_script_in_if_unchanged,
};
pub use terminal::{
    TerminalBuffer, apply_terminal_output, looks_like_password_prompt, looks_like_question,
    strip_ansi,
};

use crate::calc::format_unix_utc;
use crate::now_unix_secs;
use std::path::PathBuf;

pub(crate) const MAX_METADATA_LINES: usize = 30;
pub(crate) const DEFAULT_TIMEOUT_SECS: u64 = 30;
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024;
pub(crate) const MAX_LINE_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScriptMode {
    Silent,
    #[default]
    Compact,
    Full,
    Interactive,
    TerminalWindow,
}

pub fn default_timeout_secs(mode: ScriptMode) -> u64 {
    match mode {
        ScriptMode::Interactive | ScriptMode::TerminalWindow => 0,
        _ => DEFAULT_TIMEOUT_SECS,
    }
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
    InputHidden(bool),
    Finished {
        success: bool,
        error: Option<String>,
    },
}

/// Expand snippet placeholders: `{date}`, `{time}`, `{iso}`, `{clipboard}`.
pub fn expand_snippet(template: &str, clipboard_text: &str) -> String {
    let now_secs = now_unix_secs();
    expand_snippet_at(template, clipboard_text, now_secs, &local_time(now_secs))
}

#[cfg(unix)]
fn local_time(now_secs: u64) -> String {
    let secs = now_secs as libc::time_t;
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::tzset();
        libc::localtime_r(&secs, &mut local);
    }
    format_unix_utc(now_secs.saturating_add_signed(local.tm_gmtoff))
}

#[cfg(target_os = "windows")]
fn local_time(_now_secs: u64) -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

pub fn expand_snippet_at(
    template: &str,
    clipboard_text: &str,
    now_secs: u64,
    local: &str,
) -> String {
    let iso = format_unix_utc(now_secs);
    let date = &local[..10];
    let time = &local[11..19];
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
            "2023-11-15T00:13:20",
        );
        assert_eq!(
            out,
            "Date=2023-11-15 Time=00:13:20 ISO=2023-11-14T22:13:20Z Clip=hello"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn local_time_matches_the_system_clock_settings() {
        for secs in [1_700_000_000, 1_720_000_000] {
            let out = std::process::Command::new("date")
                .args(["-d", &format!("@{secs}"), "+%FT%T"])
                .output()
                .expect("run date");
            let expected = String::from_utf8(out.stdout).expect("utf8");
            assert_eq!(&local_time(secs)[..19], expected.trim());
        }
    }
}
