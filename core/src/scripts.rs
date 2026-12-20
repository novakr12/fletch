use crate::calc::format_unix_utc;
use crate::config::scripts_dir;
use crate::now_unix_secs;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

const MAX_METADATA_LINES: usize = 30;
const DEFAULT_TIMEOUT_SECS: u64 = 30;
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_LINE_CHARS: usize = 2_000;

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

pub struct StreamingScript {
    pub events: mpsc::UnboundedReceiver<ScriptEvent>,
    pub stdin: Option<mpsc::UnboundedSender<Vec<u8>>>,
    pub cancel: oneshot::Sender<()>,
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

/// Strip ANSI CSI, OSC, ST-terminated string sequences, charset designations,
/// and simple 2-byte escape sequences from terminal output.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']' | 'P' | '_' | '^' | 'X') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '\x07' || next == '\x18' || next == '\x1a' {
                        break;
                    }
                    if next == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some('(' | ')' | '*' | '+' | '#') => {
                chars.next();
                chars.next();
            }
            Some(_) => {
                chars.next();
            }
            None => break,
        }
    }

    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AnsiState {
    #[default]
    Normal,
    Esc,
    Csi,
    Osc,
    OscEsc,
    StringSeq,
    StringSeqEsc,
    Charset,
}

/// Stateful terminal line buffer that preserves ANSI parser state and cursor
/// position across PTY/pipe read chunks so split escape sequences never leak
/// and in-place progress redraws (`\r`, `CSI A/B/C/D/E/F/G/K/J`) update cleanly.
#[derive(Debug, Clone)]
pub struct TerminalBuffer {
    lines: Vec<String>,
    row: usize,
    col: usize,
    max_lines: usize,
    parser: AnsiState,
    csi_params: String,
    saved_cursor: Option<(usize, usize)>,
}

impl TerminalBuffer {
    pub fn new(max_lines: usize) -> Self {
        Self {
            lines: Vec::new(),
            row: 0,
            col: 0,
            max_lines,
            parser: AnsiState::Normal,
            csi_params: String::new(),
            saved_cursor: None,
        }
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn current_line(&self) -> Option<&str> {
        self.lines.get(self.row).map(String::as_str)
    }

    pub fn push_str(&mut self, chunk: &str) {
        for ch in chunk.chars() {
            match self.parser {
                AnsiState::Normal => match ch {
                    '\x1b' => self.parser = AnsiState::Esc,
                    '\r' => self.col = 0,
                    '\n' => self.newline(),
                    '\x08' => {
                        if self.col > 0 {
                            self.col -= 1;
                            if let Some(line) = self.lines.get_mut(self.row)
                                && line.chars().count() == self.col + 1
                            {
                                line.pop();
                            }
                        }
                    }
                    c if c.is_control() && c != '\t' => {}
                    c => {
                        self.ensure_row(self.row);
                        if let Some(line) = self.lines.get_mut(self.row) {
                            write_char_at(line, self.col, c);
                        }
                        self.col = (self.col + 1).min(MAX_LINE_CHARS);
                    }
                },
                AnsiState::Esc => match ch {
                    '[' => {
                        self.csi_params.clear();
                        self.parser = AnsiState::Csi;
                    }
                    ']' => self.parser = AnsiState::Osc,
                    'P' | '_' | '^' | 'X' => self.parser = AnsiState::StringSeq,
                    '(' | ')' | '*' | '+' | '#' => self.parser = AnsiState::Charset,
                    '7' => {
                        self.saved_cursor = Some((self.row, self.col));
                        self.parser = AnsiState::Normal;
                    }
                    '8' => {
                        self.restore_cursor();
                        self.parser = AnsiState::Normal;
                    }
                    _ => self.parser = AnsiState::Normal,
                },
                AnsiState::Charset => {
                    self.parser = AnsiState::Normal;
                }
                AnsiState::Osc => match ch {
                    '\x07' | '\x18' | '\x1a' => self.parser = AnsiState::Normal,
                    '\x1b' => self.parser = AnsiState::OscEsc,
                    _ => {}
                },
                AnsiState::OscEsc => match ch {
                    '\\' | '\x07' | '\x18' | '\x1a' => self.parser = AnsiState::Normal,
                    '\x1b' => {}
                    _ => self.parser = AnsiState::Osc,
                },
                AnsiState::StringSeq => match ch {
                    '\x07' | '\x18' | '\x1a' => self.parser = AnsiState::Normal,
                    '\x1b' => self.parser = AnsiState::StringSeqEsc,
                    _ => {}
                },
                AnsiState::StringSeqEsc => match ch {
                    '\\' | '\x07' | '\x18' | '\x1a' => self.parser = AnsiState::Normal,
                    '\x1b' => {}
                    _ => self.parser = AnsiState::StringSeq,
                },
                AnsiState::Csi => match ch {
                    '@'..='~' => {
                        let params = std::mem::take(&mut self.csi_params);
                        self.parser = AnsiState::Normal;
                        self.handle_csi(&params, ch);
                    }
                    '\x1b' => {
                        self.csi_params.clear();
                        self.parser = AnsiState::Esc;
                    }
                    '\x18' | '\x1a' => {
                        self.csi_params.clear();
                        self.parser = AnsiState::Normal;
                    }
                    _ => {
                        if self.csi_params.len() < 64 {
                            self.csi_params.push(ch);
                        }
                    }
                },
            }
        }
    }

    fn handle_csi(&mut self, params: &str, final_char: char) {
        if params.starts_with(['?', '>', '!', '=']) {
            return;
        }
        let max_jump = self.max_lines.max(256);
        match final_char {
            'G' | '`' => {
                self.col = csi_first_param(params, 1)
                    .saturating_sub(1)
                    .min(MAX_LINE_CHARS);
            }
            'D' => {
                self.col = self.col.saturating_sub(csi_first_param(params, 1).max(1));
            }
            'C' => {
                self.col = (self.col + csi_first_param(params, 1).max(1)).min(MAX_LINE_CHARS);
            }
            'A' => {
                self.row = self.row.saturating_sub(csi_first_param(params, 1).max(1));
            }
            'F' => {
                self.row = self.row.saturating_sub(csi_first_param(params, 1).max(1));
                self.col = 0;
            }
            'B' => {
                let n = csi_first_param(params, 1).clamp(1, max_jump);
                self.row += n;
                self.ensure_row(self.row);
            }
            'E' => {
                let n = csi_first_param(params, 1).clamp(1, max_jump);
                self.col = 0;
                self.row += n;
                self.ensure_row(self.row);
            }
            'K' => {
                if let Some(line) = self.lines.get_mut(self.row) {
                    match csi_first_param(params, 0) {
                        0 => truncate_chars(line, self.col),
                        1 => erase_chars_to_cursor(line, self.col),
                        2 => line.clear(),
                        _ => {}
                    }
                }
            }
            'J' => {
                if csi_first_param(params, 0) == 0 && self.row < self.lines.len() {
                    if let Some(line) = self.lines.get_mut(self.row) {
                        truncate_chars(line, self.col);
                    }
                    self.lines.truncate(self.row + 1);
                }
            }
            's' => {
                self.saved_cursor = Some((self.row, self.col));
            }
            'u' => {
                self.restore_cursor();
            }
            _ => {}
        }
    }

    fn newline(&mut self) {
        self.col = 0;
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.row += 1;
        while self.lines.len() <= self.row {
            self.lines.push(String::new());
        }
        self.trim_scrollback();
    }

    fn ensure_row(&mut self, target: usize) {
        while self.lines.len() <= target {
            self.lines.push(String::new());
        }
        self.trim_scrollback();
    }

    fn trim_scrollback(&mut self) {
        if self.max_lines > 0 && self.lines.len() > self.max_lines {
            let drop_count = self.lines.len() - self.max_lines;
            self.lines.drain(0..drop_count);
            self.row = self.row.saturating_sub(drop_count);
            if let Some((sr, sc)) = self.saved_cursor {
                self.saved_cursor = Some((sr.saturating_sub(drop_count), sc));
            }
        }
    }

    fn restore_cursor(&mut self) {
        if let Some((sr, sc)) = self.saved_cursor {
            self.row = sr.min(self.lines.len().saturating_sub(1));
            self.col = sc.min(MAX_LINE_CHARS);
        }
    }
}

fn csi_first_param(params: &str, default: usize) -> usize {
    let first = params.split(';').next().unwrap_or("");
    if first.is_empty() {
        default
    } else {
        first.parse::<usize>().unwrap_or(default)
    }
}

fn write_char_at(line: &mut String, col: usize, ch: char) {
    if col >= MAX_LINE_CHARS {
        return;
    }
    let mut count = 0usize;
    let mut target_range = None;
    for (byte_idx, existing) in line.char_indices() {
        if count == col {
            target_range = Some(byte_idx..byte_idx + existing.len_utf8());
            break;
        }
        count += 1;
    }
    if let Some(range) = target_range {
        let mut utf8 = [0u8; 4];
        line.replace_range(range, ch.encode_utf8(&mut utf8));
    } else {
        for _ in count..col {
            line.push(' ');
        }
        line.push(ch);
    }
}

fn truncate_chars(line: &mut String, max_chars: usize) {
    if let Some((byte_idx, _)) = line.char_indices().nth(max_chars) {
        line.truncate(byte_idx);
    }
}

fn erase_chars_to_cursor(line: &mut String, col: usize) {
    let mut count = 0usize;
    let mut end_byte = line.len();
    for (byte_idx, _) in line.char_indices() {
        if count > col {
            end_byte = byte_idx;
            break;
        }
        count += 1;
    }
    if count > 0 {
        line.replace_range(..end_byte, &" ".repeat(count));
    }
}

/// Append a terminal output chunk into a bounded line buffer, handling `\r\n`,
/// standalone `\r` progress overwrites, CSI redraws, and `\x08` backspaces.
pub fn apply_terminal_output(lines: &mut Vec<String>, chunk: &str, max_lines: usize) {
    let existing = std::mem::take(lines);
    let row = existing.len().saturating_sub(1);
    let col = existing
        .last()
        .map_or(0, |l| l.chars().count())
        .min(MAX_LINE_CHARS);
    let mut buf = TerminalBuffer {
        lines: existing,
        row,
        col,
        max_lines,
        parser: AnsiState::Normal,
        csi_params: String::new(),
        saved_cursor: None,
    };
    buf.push_str(chunk);
    *lines = buf.lines;
}

/// Heuristic detection for password/passphrase/PIN prompts so the inline UI
/// automatically masks input.
pub fn looks_like_password_prompt(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.ends_with(':') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("password") || lower.contains("passphrase") || lower.ends_with("pin:")
}

fn strip_fletch_directive(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    trimmed
        .strip_prefix("# @fletch.")
        .or_else(|| trimmed.strip_prefix("// @fletch."))
        .or_else(|| trimmed.strip_prefix("#@fletch."))
        .or_else(|| trimmed.strip_prefix("//@fletch."))
}

fn split_script_parts(content: &str) -> (Option<String>, String) {
    let mut shebang: Option<String> = None;
    let mut body_lines: Vec<&str> = Vec::new();

    for (idx, line) in content.lines().enumerate() {
        if idx == 0 && line.starts_with("#!") {
            shebang = Some(line.to_string());
            continue;
        }
        if idx < MAX_METADATA_LINES && strip_fletch_directive(line).is_some() {
            continue;
        }
        body_lines.push(line);
    }

    let start = body_lines
        .iter()
        .position(|l| !l.trim().is_empty())
        .unwrap_or(body_lines.len());
    let end = body_lines
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map_or(start, |i| i + 1);
    (shebang, body_lines[start..end].join("\n"))
}

/// Read a script's body without its leading shebang or `@fletch.*` metadata directives.
pub fn read_script_body(path: &Path) -> io::Result<String> {
    let content = fs::read_to_string(path)?;
    Ok(split_script_parts(&content).1)
}

/// Parse `@fletch.*` metadata directives from the first 30 lines of a script.
pub fn parse_script_metadata(content: &str, path: &Path) -> Option<ScriptCommand> {
    let mut title: Option<String> = None;
    let mut description = String::new();
    let mut mode = ScriptMode::Compact;
    let mut needs_arg = false;
    let mut timeout_secs = DEFAULT_TIMEOUT_SECS;
    let mut saw_directive = false;

    for line in content.lines().take(MAX_METADATA_LINES) {
        let Some(rest) = strip_fletch_directive(line) else {
            continue;
        };

        let (key, value) = match rest.split_once(char::is_whitespace) {
            Some((k, v)) => (k.trim(), v.trim()),
            None => (rest.trim(), ""),
        };
        saw_directive = true;
        match key {
            "title" if !value.is_empty() => title = Some(value.to_string()),
            "description" => description = value.to_string(),
            "mode" => {
                mode = match value.to_ascii_lowercase().as_str() {
                    "silent" => ScriptMode::Silent,
                    "full" => ScriptMode::Full,
                    "interactive" | "terminal" => ScriptMode::Interactive,
                    _ => ScriptMode::Compact,
                };
            }
            "arg" | "argument" => {
                needs_arg = !matches!(value.to_ascii_lowercase().as_str(), "false" | "0" | "no");
            }
            "timeout" => {
                if let Ok(secs) = value.parse::<u64>() {
                    timeout_secs = secs.clamp(1, 3_600);
                }
            }
            _ => {}
        }
    }

    if !saw_directive {
        return None;
    }

    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let fallback_title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.clone());

    Some(ScriptCommand {
        id: format!("script:{file_name}"),
        title: title.unwrap_or(fallback_title),
        description,
        mode,
        path: path.to_path_buf(),
        needs_arg,
        timeout_secs,
    })
}

/// Discover user script commands in the default Fletch scripts directory.
pub fn discover_scripts() -> Vec<ScriptCommand> {
    discover_scripts_in(&scripts_dir())
}

/// Convert a script filename such as `update-soundscape.sh` into `"Update Soundscape"`.
pub fn humanize_filename(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let words: Vec<String> = stem
        .split(['-', '_', ' '])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect();
    if words.is_empty() {
        "Script".to_string()
    } else {
        words.join(" ")
    }
}

fn is_auto_script_file(path: &Path) -> bool {
    let has_script_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "sh" | "py" | "js" | "ps1"));
    if has_script_ext {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(path) {
            return meta.permissions().mode() & 0o111 != 0;
        }
    }
    false
}

/// Discover user script commands in a given directory.
/// Files with `@fletch.*` headers use their metadata; other script files
/// (`.sh`, `.py`, `.js`, `.ps1`, or executable files) are auto-discovered.
pub fn discover_scripts_in(dir: &Path) -> Vec<ScriptCommand> {
    if !dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut scripts = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        if let Some(script) = parse_script_metadata(&content, &path) {
            scripts.push(script);
        } else if is_auto_script_file(&path) {
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            scripts.push(ScriptCommand {
                id: format!("script:{file_name}"),
                title: humanize_filename(&path),
                description: String::new(),
                mode: ScriptMode::Full,
                path,
                needs_arg: false,
                timeout_secs: DEFAULT_TIMEOUT_SECS,
            });
        }
    }
    scripts.sort_by_key(|a| a.title.to_lowercase());
    scripts
}

fn slugify(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "script".to_string()
    } else {
        trimmed.to_string()
    }
}

fn shell_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

/// Create a new script in the default Fletch scripts directory.
pub fn create_script(
    title: &str,
    description: &str,
    command_or_path: &str,
    mode: ScriptMode,
    needs_arg: bool,
    timeout_secs: u64,
) -> io::Result<PathBuf> {
    create_script_in(
        &scripts_dir(),
        title,
        description,
        command_or_path,
        mode,
        needs_arg,
        timeout_secs,
    )
}

/// Create a new executable script file inside `dir`.
/// If `command_or_path` points to an existing file, wraps it with `exec '<path>' "$@"`.
pub fn create_script_in(
    dir: &Path,
    title: &str,
    description: &str,
    command_or_path: &str,
    mode: ScriptMode,
    needs_arg: bool,
    timeout_secs: u64,
) -> io::Result<PathBuf> {
    let title = title.trim();
    let body_input = command_or_path.trim();
    if title.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "script title cannot be empty",
        ));
    }
    if body_input.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "command or script path cannot be empty",
        ));
    }

    fs::create_dir_all(dir)?;
    let base_slug = slugify(title);
    let mut path = dir.join(format!("{base_slug}.sh"));
    let mut suffix = 2usize;
    while path.exists() {
        path = dir.join(format!("{base_slug}-{suffix}.sh"));
        suffix += 1;
    }

    let mode_str = match mode {
        ScriptMode::Silent => "silent",
        ScriptMode::Compact => "compact",
        ScriptMode::Full => "full",
        ScriptMode::Interactive => "interactive",
    };
    let timeout = timeout_secs.clamp(1, 3_600);
    let mut lines = vec![
        "#!/usr/bin/env bash".to_string(),
        format!("# @fletch.title {title}"),
    ];
    if !description.trim().is_empty() {
        lines.push(format!("# @fletch.description {}", description.trim()));
    }
    lines.push(format!("# @fletch.mode {mode_str}"));
    if needs_arg {
        lines.push("# @fletch.arg true".to_string());
    }
    lines.push(format!("# @fletch.timeout {timeout}"));
    lines.push(String::new());

    if Path::new(body_input).is_file() {
        lines.push(format!("exec {} \"$@\"", shell_single_quote(body_input)));
    } else {
        lines.push(body_input.to_string());
    }
    lines.push(String::new());

    fs::write(&path, lines.join("\n"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms)?;
    }

    Ok(path)
}

fn build_script_header(
    shebang: Option<&str>,
    prefix: &str,
    title: &str,
    description: &str,
    mode: ScriptMode,
    needs_arg: bool,
    timeout_secs: u64,
) -> Vec<String> {
    let mode_str = match mode {
        ScriptMode::Silent => "silent",
        ScriptMode::Compact => "compact",
        ScriptMode::Full => "full",
        ScriptMode::Interactive => "interactive",
    };
    let timeout = timeout_secs.clamp(1, 3_600);
    let mut lines = Vec::new();
    if let Some(sb) = shebang {
        lines.push(sb.to_string());
    }
    lines.push(format!("{prefix} @fletch.title {title}"));
    if !description.trim().is_empty() {
        lines.push(format!(
            "{prefix} @fletch.description {}",
            description.trim()
        ));
    }
    lines.push(format!("{prefix} @fletch.mode {mode_str}"));
    if needs_arg {
        lines.push(format!("{prefix} @fletch.arg true"));
    }
    lines.push(format!("{prefix} @fletch.timeout {timeout}"));
    lines.push(String::new());
    lines
}

fn format_command_body(raw_cmd: &str) -> String {
    let trimmed = raw_cmd.trim();
    if Path::new(trimmed).is_file() {
        format!("exec {} \"$@\"", shell_single_quote(trimmed))
    } else {
        trimmed.to_string()
    }
}

/// Update an existing script inside the default Fletch scripts directory.
#[allow(clippy::too_many_arguments)]
pub fn update_script(
    path: &Path,
    title: &str,
    description: &str,
    command_or_path: Option<&str>,
    mode: ScriptMode,
    needs_arg: bool,
    timeout_secs: u64,
) -> io::Result<PathBuf> {
    update_script_in(
        &scripts_dir(),
        path,
        title,
        description,
        command_or_path,
        mode,
        needs_arg,
        timeout_secs,
    )
}

/// Update an existing script inside `dir`, preserving filename and shebang.
/// Pass `command_or_path: None` to update metadata without modifying a multi-line body.
#[allow(clippy::too_many_arguments)]
pub fn update_script_in(
    dir: &Path,
    path: &Path,
    title: &str,
    description: &str,
    command_or_path: Option<&str>,
    mode: ScriptMode,
    needs_arg: bool,
    timeout_secs: u64,
) -> io::Result<PathBuf> {
    let title = title.trim();
    if title.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "script title cannot be empty",
        ));
    }
    if let Some(cmd) = command_or_path
        && cmd.trim().is_empty()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "command or script path cannot be empty",
        ));
    }

    let canon_dir = fs::canonicalize(dir)?;
    let canon_path = fs::canonicalize(path)?;
    if canon_path.parent() != Some(canon_dir.as_path()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing to edit file outside scripts directory",
        ));
    }

    let existing = fs::read_to_string(&canon_path)?;
    let (existing_shebang, existing_body) = split_script_parts(&existing);
    let ext = canon_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let prefix = if ext.as_deref() == Some("js") {
        "//"
    } else {
        "#"
    };
    let shebang = existing_shebang
        .or_else(|| (ext.as_deref() == Some("sh")).then(|| "#!/usr/bin/env bash".to_string()));

    let mut lines = build_script_header(
        shebang.as_deref(),
        prefix,
        title,
        description,
        mode,
        needs_arg,
        timeout_secs,
    );
    match command_or_path {
        Some(raw_cmd) => lines.push(format_command_body(raw_cmd)),
        None => lines.push(existing_body),
    }
    lines.push(String::new());

    fs::write(&canon_path, lines.join("\n"))?;

    #[cfg(unix)]
    if ext.as_deref() == Some("sh") || shebang.is_some() {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&canon_path)?.permissions();
        perms.set_mode(perms.mode() | 0o755);
        fs::set_permissions(&canon_path, perms)?;
    }

    Ok(canon_path)
}

/// Delete a script file inside the default Fletch scripts directory.
pub fn delete_script(path: &Path) -> io::Result<()> {
    delete_script_in(&scripts_dir(), path)
}

/// Delete `path` only if it resolves directly inside `dir`.
pub fn delete_script_in(dir: &Path, path: &Path) -> io::Result<()> {
    let canon_dir = fs::canonicalize(dir)?;
    let canon_path = fs::canonicalize(path)?;
    if canon_path.parent() != Some(canon_dir.as_path()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing to delete file outside scripts directory",
        ));
    }
    fs::remove_file(canon_path)
}

/// Run a script command to completion with timeout and 64 KB output cap per stream.
pub async fn run_script(script: &ScriptCommand, arg: Option<&str>) -> io::Result<ScriptOutput> {
    let mut cmd = build_tokio_command(&script.path);
    if let Some(value) = arg {
        cmd.arg(value);
        cmd.env("FLETCH_ARG", value);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = cmd.spawn()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let wait_future = async {
        let out_task = tokio::spawn(async move {
            match stdout_pipe {
                Some(pipe) => read_capped(pipe, MAX_OUTPUT_BYTES).await,
                None => String::new(),
            }
        });
        let err_task = tokio::spawn(async move {
            match stderr_pipe {
                Some(pipe) => read_capped(pipe, MAX_OUTPUT_BYTES).await,
                None => String::new(),
            }
        });
        let status = child.wait().await?;
        let stdout = out_task.await.unwrap_or_default();
        let stderr = err_task.await.unwrap_or_default();
        Ok::<ScriptOutput, io::Error>(ScriptOutput {
            success: status.success(),
            stdout,
            stderr,
        })
    };

    tokio::time::timeout(Duration::from_secs(script.timeout_secs), wait_future)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "script execution timed out"))?
}

/// Spawn a script and stream stdout/stderr chunks in real time.
/// On Unix, `ScriptMode::Interactive` allocates a real PTY so interactive prompts
/// (like `sudo` passwords or `topgrade` confirmations) work directly inside Fletch.
pub fn spawn_script_stream(
    script: &ScriptCommand,
    arg: Option<&str>,
) -> io::Result<StreamingScript> {
    #[cfg(unix)]
    if script.mode == ScriptMode::Interactive {
        return spawn_pty_stream(script, arg);
    }

    spawn_pipe_stream(script, arg)
}

#[cfg(unix)]
fn spawn_pty_stream(script: &ScriptCommand, arg: Option<&str>) -> io::Result<StreamingScript> {
    use std::ffi::CStr;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;

    let master_raw = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if master_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let master_fd = unsafe { OwnedFd::from_raw_fd(master_raw) };

    if unsafe { libc::grantpt(master_fd.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::unlockpt(master_fd.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }

    let slave_path = pty_slave_path(master_fd.as_raw_fd())?;
    let slave_c = std::ffi::CString::new(slave_path)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid pty path"))?;
    let slave_raw = unsafe { libc::open(slave_c.as_ptr(), libc::O_RDWR | libc::O_NOCTTY) };
    if slave_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let slave_fd = unsafe { OwnedFd::from_raw_fd(slave_raw) };

    let ws = libc::winsize {
        ws_row: 24,
        ws_col: 90,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let _ = unsafe { libc::ioctl(slave_fd.as_raw_fd(), libc::TIOCSWINSZ, &ws) };

    let mut cmd = build_std_command(&script.path);
    if let Some(value) = arg {
        cmd.arg(value);
        cmd.env("FLETCH_ARG", value);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("NO_COLOR", "1");

    let slave_for_child = slave_fd.as_raw_fd();
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(slave_for_child, libc::TIOCSCTTY, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            for target in [0, 1, 2] {
                if libc::dup2(slave_for_child, target) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            if slave_for_child > 2 {
                libc::close(slave_for_child);
            }
            Ok(())
        });
    }

    let _ = CStr::from_bytes_with_nul; // keep import tidy if unused on Linux
    let mut child = cmd.spawn()?;
    // Drop slave fd in parent immediately so master hits EOF when the child exits.
    drop(slave_fd);

    let reader_fd = master_fd.try_clone()?;
    let writer_fd = master_fd;
    let mut reader_file = fs::File::from(reader_fd);
    let mut writer_file = fs::File::from(writer_fd);

    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let (stdin_tx, mut stdin_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    let timeout_secs = script.timeout_secs;

    // Dedicated blocking reader thread so partial prompts without `\n` stream immediately.
    let reader_tx = ev_tx.clone();
    let reader_handle = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader_file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                    if reader_tx.send(ScriptEvent::Output(text)).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    // On Linux, reading a PTY master after the slave closes returns EIO.
                    if err.raw_os_error() == Some(libc::EIO) {
                        break;
                    }
                    if err.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
            }
        }
    });

    // Forward stdin writes (including Ctrl+C on cancel) on a blocking helper.
    let (write_ctrl_tx, write_ctrl_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        while let Ok(bytes) = write_ctrl_rx.recv() {
            if writer_file.write_all(&bytes).is_err() {
                break;
            }
            let _ = writer_file.flush();
        }
    });
    let write_ctrl_for_stdin = write_ctrl_tx.clone();
    tokio::spawn(async move {
        while let Some(bytes) = stdin_rx.recv().await {
            if write_ctrl_for_stdin.send(bytes).is_err() {
                break;
            }
        }
    });

    // Wait for exit, cancellation, or timeout.
    tokio::spawn(async move {
        let mut sleep = Box::pin(tokio::time::sleep(Duration::from_secs(timeout_secs)));
        let (exit_tx, mut exit_rx) = oneshot::channel();
        let pid = child.id();

        std::thread::spawn(move || {
            let res = child.wait();
            let _ = exit_tx.send(res);
        });

        let (success, error) = tokio::select! {
            res = &mut exit_rx => match res {
                Ok(Ok(status)) => (status.success(), None),
                Ok(Err(err)) => (false, Some(err.to_string())),
                Err(_) => (false, Some("Script wait failed".to_string())),
            },
            _ = &mut cancel_rx => {
                let _ = write_ctrl_tx.send(vec![0x03]);
                let _ = unsafe { libc::kill(-(pid as i32), libc::SIGTERM) };
                tokio::time::sleep(Duration::from_millis(120)).await;
                let _ = unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
                (false, Some("Stopped".to_string()))
            }
            _ = &mut sleep => {
                let _ = unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
                (false, Some(format!("Timed out after {timeout_secs}s")))
            }
        };

        let _ = tokio::task::spawn_blocking(move || {
            let _ = reader_handle.join();
        })
        .await;
        let _ = ev_tx.send(ScriptEvent::Finished { success, error });
    });

    Ok(StreamingScript {
        events: ev_rx,
        stdin: Some(stdin_tx),
        cancel: cancel_tx,
    })
}

#[cfg(unix)]
fn pty_slave_path(master_fd: libc::c_int) -> io::Result<String> {
    #[cfg(target_os = "linux")]
    {
        let mut buf = [0u8; 256];
        let rc = unsafe { libc::ptsname_r(master_fd, buf.as_mut_ptr().cast(), buf.len()) };
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        let cstr = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr().cast()) };
        Ok(cstr.to_string_lossy().into_owned())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let ptr = unsafe { libc::ptsname(master_fd) };
        if ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let cstr = unsafe { std::ffi::CStr::from_ptr(ptr) };
        Ok(cstr.to_string_lossy().into_owned())
    }
}

fn spawn_pipe_stream(script: &ScriptCommand, arg: Option<&str>) -> io::Result<StreamingScript> {
    let mut cmd = build_tokio_command(&script.path);
    if let Some(value) = arg {
        cmd.arg(value);
        cmd.env("FLETCH_ARG", value);
    }
    let interactive = script.mode == ScriptMode::Interactive;
    cmd.stdin(if interactive {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    let mut child = cmd.spawn()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdin_pipe = child.stdin.take();
    let timeout_secs = script.timeout_secs;

    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    let stdin_tx = stdin_pipe.map(|mut pipe| {
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            while let Some(bytes) = rx.recv().await {
                if pipe.write_all(&bytes).await.is_err() {
                    break;
                }
                let _ = pipe.flush().await;
            }
        });
        tx
    });

    tokio::spawn(async move {
        let out_task = stdout_pipe.map(|pipe| {
            let tx = ev_tx.clone();
            tokio::spawn(stream_reader_chunks(pipe, tx))
        });
        let err_task = stderr_pipe.map(|pipe| {
            let tx = ev_tx.clone();
            tokio::spawn(stream_reader_chunks(pipe, tx))
        });

        let sleep = tokio::time::sleep(Duration::from_secs(timeout_secs));
        tokio::pin!(sleep);

        let (success, error) = tokio::select! {
            status_res = child.wait() => match status_res {
                Ok(status) => (status.success(), None),
                Err(err) => (false, Some(err.to_string())),
            },
            _ = &mut cancel_rx => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                (false, Some("Stopped".to_string()))
            }
            _ = &mut sleep => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                (false, Some(format!("Timed out after {timeout_secs}s")))
            }
        };

        if let Some(t) = out_task {
            let _ = t.await;
        }
        if let Some(t) = err_task {
            let _ = t.await;
        }
        let _ = ev_tx.send(ScriptEvent::Finished { success, error });
    });

    Ok(StreamingScript {
        events: ev_rx,
        stdin: stdin_tx,
        cancel: cancel_tx,
    })
}

async fn stream_reader_chunks<R: tokio::io::AsyncRead + Unpin>(
    mut reader: R,
    tx: mpsc::UnboundedSender<ScriptEvent>,
) {
    let mut buf = [0u8; 4096];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let text = String::from_utf8_lossy(&buf[..n]).into_owned();
                if tx.send(ScriptEvent::Output(text)).is_err() {
                    break;
                }
            }
        }
    }
}

fn script_interpreter(path: &Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("sh") => {
            let is_bash = fs::read_to_string(path)
                .ok()
                .and_then(|s| s.lines().next().map(|l| l.contains("bash")))
                .unwrap_or(false);
            Some(if is_bash { "bash" } else { "sh" })
        }
        Some("py") => Some("python3"),
        Some("js") => Some("node"),
        #[cfg(target_os = "windows")]
        Some("ps1") => Some("powershell"),
        _ => None,
    }
}

fn build_tokio_command(path: &Path) -> Command {
    match script_interpreter(path) {
        #[cfg(target_os = "windows")]
        Some("powershell") => {
            let mut c = Command::new("powershell");
            c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]);
            c.arg(path);
            c
        }
        Some(interp) => {
            let mut c = Command::new(interp);
            c.arg(path);
            c
        }
        None => Command::new(path),
    }
}

#[cfg(unix)]
fn build_std_command(path: &Path) -> std::process::Command {
    match script_interpreter(path) {
        Some(interp) => {
            let mut c = std::process::Command::new(interp);
            c.arg(path);
            c
        }
        None => std::process::Command::new(path),
    }
}

async fn read_capped<R: tokio::io::AsyncRead + Unpin>(reader: R, limit: usize) -> String {
    let mut buf = Vec::new();
    let _ = reader.take(limit as u64).read_to_end(&mut buf).await;
    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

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

    #[test]
    fn strips_ansi_and_applies_terminal_controls() {
        assert_eq!(
            strip_ansi("\x1b[32mOK\x1b[0m \x1b]0;title\x07done"),
            "OK done"
        );

        let mut lines = Vec::new();
        apply_terminal_output(&mut lines, "10%\r50%\r100%\r\nDone!\x08", 10);
        assert_eq!(lines, vec!["100%", "Done"]);

        // Single line is capped at MAX_LINE_CHARS while preserving subsequent lines.
        let mut long_lines = Vec::new();
        let long_chunk = format!("{}\nnext", "a".repeat(MAX_LINE_CHARS + 500));
        apply_terminal_output(&mut long_lines, &long_chunk, 10);
        assert_eq!(long_lines.len(), 2);
        assert_eq!(long_lines[0].chars().count(), MAX_LINE_CHARS);
        assert_eq!(long_lines[1], "next");

        // strip_ansi also handles ST-terminated string sequences and charset designations.
        assert_eq!(
            strip_ansi("\x1b_ignored\x1b\\\x1b(B\x1bP1$q\x1b\\visible"),
            "visible"
        );
    }

    #[test]
    fn terminal_buffer_handles_split_escape_sequences() {
        let mut buf = TerminalBuffer::new(50);
        // Split Topgrade OSC 7501 sequence across multiple chunks (BEL terminator).
        buf.push_str("Start\x1b]7501;state=work");
        buf.push_str("ing:progress=53:msg=UnVubmluZw==:app=topgrade");
        buf.push_str("\x07 ok\n");
        // Split APC/DCS sequence (ST terminator) and split CSI sequence across chunks.
        buf.push_str("\x1b_hidden");
        buf.push_str("\x1b\\line\x1b[");
        buf.push_str("1G\x1b[");
        buf.push_str("2Kreplaced");
        assert_eq!(buf.lines(), &["Start ok", "replaced"]);
    }

    #[test]
    fn terminal_buffer_handles_in_place_single_and_multiline_redraws() {
        // fwupdmgr / spinner style single-line redraw with UTF-8 braille + box chars.
        let mut spinner = TerminalBuffer::new(50);
        spinner.push_str("Downloading… ▕ ⣾ ▏");
        spinner.push_str("\x1b[1G\x1b[2KDownloading… ▕ ⣽ ▏");
        spinner.push_str("\x1b[3D\x1b[0K⣿ ▏");
        assert_eq!(spinner.lines(), &["Downloading… ▕ ⣿ ▏"]);

        // dnf5 style multi-line block redraw using cursor-up (CSI A) + EL/ED.
        let mut dnf = TerminalBuffer::new(50);
        dnf.push_str("Header\nRepo A 10%\nRepo B 20%\nRepo C 30%");
        dnf.push_str("\x1b[2A\x1b[1G\x1b[0J");
        dnf.push_str("Repo A 100%\nRepo B 100%");
        assert_eq!(dnf.lines(), &["Header", "Repo A 100%", "Repo B 100%"]);
    }

    #[test]
    fn detects_password_prompts() {
        assert!(looks_like_password_prompt("[sudo] password for novak:"));
        assert!(looks_like_password_prompt("Enter passphrase:"));
        assert!(!looks_like_password_prompt("Continue? [y/N]:"));
        assert!(!looks_like_password_prompt(
            "Password updated successfully."
        ));
    }

    #[test]
    fn parses_shell_and_js_script_metadata() {
        let sh = "#!/usr/bin/env bash\n\
                  # @fletch.title Greet User\n\
                  # @fletch.description Print a greeting\n\
                  # @fletch.mode full\n\
                  # @fletch.arg true\n\
                  # @fletch.timeout 120\n\
                  echo \"Hi $1\"\n";
        let parsed = parse_script_metadata(sh, Path::new("/tmp/greet.sh")).expect("parse sh");
        assert_eq!(parsed.title, "Greet User");
        assert_eq!(parsed.description, "Print a greeting");
        assert_eq!(parsed.mode, ScriptMode::Full);
        assert!(parsed.needs_arg);
        assert_eq!(parsed.timeout_secs, 120);

        let js = "// @fletch.title Ping\n// @fletch.mode silent\nconsole.log('ok');\n";
        let parsed_js = parse_script_metadata(js, Path::new("/tmp/ping.js")).expect("parse js");
        assert_eq!(parsed_js.title, "Ping");
        assert_eq!(parsed_js.mode, ScriptMode::Silent);
        assert!(!parsed_js.needs_arg);
        assert_eq!(parsed_js.timeout_secs, DEFAULT_TIMEOUT_SECS);

        assert!(parse_script_metadata("echo no headers\n", Path::new("/tmp/plain.sh")).is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn discovers_and_runs_shell_script_with_arg() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("fletch-scripts-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("echo.sh");
        fs::write(
            &path,
            "#!/bin/sh\n# @fletch.title Echo\n# @fletch.arg true\nprintf '%s|%s' \"$1\" \"$FLETCH_ARG\"\n",
        )
        .expect("write script");

        let scripts = discover_scripts_in(&dir);
        assert_eq!(scripts.len(), 1);
        let out = run_script(&scripts[0], Some("world"))
            .await
            .expect("run script");
        let _ = fs::remove_dir_all(&dir);

        assert!(out.success);
        assert_eq!(out.stdout, "world|world");
    }

    #[test]
    fn humanizes_and_discovers_headerless_scripts_and_creates_wrappers() {
        assert_eq!(
            humanize_filename(Path::new("/tmp/update-soundscape_now.sh")),
            "Update Soundscape Now"
        );

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "fletch-scripts-auto-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create dir");
        fs::write(dir.join("quick-check.sh"), "echo ok\n").expect("write headerless");

        let target = dir.join("real.sh");
        fs::write(&target, "#!/bin/sh\necho wrapped\n").expect("write target");

        let p1 = create_script_in(
            &dir,
            "My Task",
            "Run inline",
            "echo hi",
            ScriptMode::Compact,
            false,
            60,
        )
        .expect("create inline");
        let p2 = create_script_in(
            &dir,
            "My Task",
            "Wrap file",
            &target.to_string_lossy(),
            ScriptMode::Full,
            true,
            120,
        )
        .expect("create wrapper");

        assert_ne!(p1, p2);
        let wrapped_content = fs::read_to_string(&p2).expect("read wrapper");
        assert!(wrapped_content.contains("exec '"));
        assert!(wrapped_content.contains("@fletch.timeout 120"));

        let discovered = discover_scripts_in(&dir);
        let titles: Vec<&str> = discovered.iter().map(|s| s.title.as_str()).collect();
        let _ = fs::remove_dir_all(&dir);

        assert!(titles.contains(&"Quick Check"));
        assert!(titles.contains(&"My Task"));
        assert!(titles.contains(&"Real"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn streams_script_lines_live() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "fletch-scripts-stream-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("stream.sh");
        fs::write(
            &path,
            "#!/bin/sh\n# @fletch.title Stream Test\n# @fletch.mode full\necho line-one\necho line-two >&2\n",
        )
        .expect("write script");

        let scripts = discover_scripts_in(&dir);
        let mut stream = spawn_script_stream(&scripts[0], None).expect("spawn stream");
        let mut lines = Vec::new();
        let mut finished = None;
        while let Some(ev) = stream.events.recv().await {
            match ev {
                ScriptEvent::Output(chunk) => apply_terminal_output(&mut lines, &chunk, 50),
                ScriptEvent::Finished { success, error } => {
                    finished = Some((success, error));
                    break;
                }
            }
        }
        let _ = fs::remove_dir_all(&dir);

        let joined = lines.join("\n");
        assert!(joined.contains("line-one"), "got: {joined}");
        assert!(joined.contains("line-two"), "got: {joined}");
        assert_eq!(finished, Some((true, None)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interactive_pty_receives_stdin_and_streams_prompt() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("fletch-scripts-pty-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("ask.sh");
        fs::write(
            &path,
            "#!/bin/sh\n# @fletch.title Ask\n# @fletch.mode interactive\nprintf 'Name: '\nread -r name\necho \"Hello $name\"\n",
        )
        .expect("write script");

        let scripts = discover_scripts_in(&dir);
        let mut stream = spawn_script_stream(&scripts[0], None).expect("spawn pty");
        let stdin_tx = stream.stdin.take().expect("pty stdin");

        let mut lines = Vec::new();
        let mut sent = false;
        let mut finished = None;
        let deadline = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = stream.events.recv().await {
                match ev {
                    ScriptEvent::Output(chunk) => {
                        apply_terminal_output(&mut lines, &chunk, 50);
                        if !sent && lines.join("\n").contains("Name:") {
                            stdin_tx.send(b"world\n".to_vec()).expect("send stdin");
                            sent = true;
                        }
                    }
                    ScriptEvent::Finished { success, error } => {
                        finished = Some((success, error));
                        break;
                    }
                }
            }
        })
        .await;

        let _ = fs::remove_dir_all(&dir);
        assert!(deadline.is_ok(), "interactive pty timed out: {lines:?}");
        assert!(sent, "prompt was never seen: {lines:?}");
        assert!(lines.join("\n").contains("Hello world"), "got: {lines:?}");
        assert_eq!(finished, Some((true, None)));
    }

    #[test]
    fn parses_interactive_mode_and_safely_deletes_scripts() {
        let content = "#!/usr/bin/env bash\n# @fletch.title Topgrade\n# @fletch.mode interactive\n";
        let parsed = parse_script_metadata(content, Path::new("/tmp/topgrade.sh")).expect("parse");
        assert_eq!(parsed.mode, ScriptMode::Interactive);

        let compat = "#!/usr/bin/env bash\n# @fletch.title Old\n# @fletch.mode terminal\n";
        let parsed_old = parse_script_metadata(compat, Path::new("/tmp/old.sh")).expect("parse");
        assert_eq!(parsed_old.mode, ScriptMode::Interactive);

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base =
            std::env::temp_dir().join(format!("fletch-scripts-del-{}-{nanos}", std::process::id()));
        let dir = base.join("scripts");
        fs::create_dir_all(&dir).expect("create dir");
        let inside = dir.join("ok.sh");
        let outside = base.join("outside.sh");
        fs::write(&inside, "echo ok\n").expect("write inside");
        fs::write(&outside, "echo nope\n").expect("write outside");

        assert!(delete_script_in(&dir, &outside).is_err());
        assert!(outside.exists());

        delete_script_in(&dir, &inside).expect("delete inside");
        assert!(!inside.exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn reads_and_updates_single_multiline_and_js_scripts() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "fletch-scripts-edit-{}-{nanos}",
            std::process::id()
        ));
        let dir = base.join("scripts");
        fs::create_dir_all(&dir).expect("create dir");
        let outside = base.join("outside.sh");
        fs::write(&outside, "#!/bin/sh\necho outside\n").expect("write outside");

        // Refuses to edit files outside the scripts directory.
        let err = update_script_in(
            &dir,
            &outside,
            "Hack",
            "",
            Some("echo no"),
            ScriptMode::Full,
            false,
            30,
        )
        .expect_err("must reject outside path");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);

        // Single-line .sh update preserves filename, updates metadata and body.
        let sh_path = create_script_in(
            &dir,
            "Old Title",
            "Old desc",
            "echo old",
            ScriptMode::Compact,
            false,
            30,
        )
        .expect("create sh");
        assert_eq!(read_script_body(&sh_path).expect("read body"), "echo old");

        let updated_sh = update_script_in(
            &dir,
            &sh_path,
            "New Title",
            "New desc",
            Some("echo new"),
            ScriptMode::Interactive,
            true,
            180,
        )
        .expect("update sh");
        assert_eq!(updated_sh, fs::canonicalize(&sh_path).expect("canon"));
        let sh_content = fs::read_to_string(&sh_path).expect("read updated sh");
        let sh_meta = parse_script_metadata(&sh_content, &sh_path).expect("parse updated sh");
        assert_eq!(sh_meta.title, "New Title");
        assert_eq!(sh_meta.description, "New desc");
        assert_eq!(sh_meta.mode, ScriptMode::Interactive);
        assert!(sh_meta.needs_arg);
        assert_eq!(sh_meta.timeout_secs, 180);
        assert_eq!(
            read_script_body(&sh_path).expect("read new body"),
            "echo new"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&sh_path).expect("meta").permissions().mode();
            assert_ne!(mode & 0o111, 0, "script should remain executable");
        }

        // Multi-line .py metadata update keeps shebang and body verbatim.
        let py_path = dir.join("multi.py");
        let py_body = "def main():\n    print('hi')\n\nmain()";
        fs::write(
            &py_path,
            format!("#!/usr/bin/env python3\n# @fletch.title Py Old\n\n{py_body}\n"),
        )
        .expect("write py");
        update_script_in(
            &dir,
            &py_path,
            "Py New",
            "Updated py",
            None,
            ScriptMode::Full,
            false,
            120,
        )
        .expect("update py");
        let py_content = fs::read_to_string(&py_path).expect("read updated py");
        assert!(py_content.starts_with("#!/usr/bin/env python3\n"));
        assert_eq!(read_script_body(&py_path).expect("read py body"), py_body);
        let py_meta = parse_script_metadata(&py_content, &py_path).expect("parse py");
        assert_eq!(py_meta.title, "Py New");
        assert_eq!(py_meta.description, "Updated py");
        assert_eq!(py_meta.timeout_secs, 120);

        // .js script uses // @fletch.* comments without adding a bash shebang.
        let js_path = dir.join("ping.js");
        fs::write(&js_path, "// @fletch.title Ping\nconsole.log('old');\n").expect("write js");
        update_script_in(
            &dir,
            &js_path,
            "Pong",
            "JS check",
            Some("console.log('new');"),
            ScriptMode::Silent,
            false,
            60,
        )
        .expect("update js");
        let js_content = fs::read_to_string(&js_path).expect("read updated js");
        assert!(!js_content.starts_with("#!"));
        assert!(js_content.starts_with("// @fletch.title Pong\n"));
        assert_eq!(
            read_script_body(&js_path).expect("read js body"),
            "console.log('new');"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
