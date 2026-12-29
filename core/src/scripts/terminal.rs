use super::MAX_LINE_CHARS;
use std::collections::VecDeque;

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

#[derive(Debug, Clone, Default)]
struct TerminalLine {
    text: String,
    char_len: usize,
}

impl TerminalLine {
    fn new(text: String) -> Self {
        let char_len = text.chars().count();
        Self { text, char_len }
    }

    fn clear(&mut self) {
        self.text.clear();
        self.char_len = 0;
    }

    fn pop_if_at(&mut self, expected_len: usize) {
        if self.char_len == expected_len {
            self.text.pop();
            self.char_len = self.char_len.saturating_sub(1);
        }
    }

    fn write_char_at(&mut self, col: usize, ch: char) {
        if col >= MAX_LINE_CHARS {
            return;
        }
        // Fast path: appending at the end is O(1).
        if col == self.char_len {
            self.text.push(ch);
            self.char_len += 1;
            return;
        }
        if col > self.char_len {
            let pad = col - self.char_len;
            self.text.reserve(pad + ch.len_utf8());
            for _ in 0..pad {
                self.text.push(' ');
            }
            self.text.push(ch);
            self.char_len = col + 1;
            return;
        }
        if let Some((byte_idx, existing)) = self.text.char_indices().nth(col) {
            let mut utf8 = [0u8; 4];
            self.text.replace_range(
                byte_idx..byte_idx + existing.len_utf8(),
                ch.encode_utf8(&mut utf8),
            );
        }
    }

    fn truncate_chars(&mut self, max_chars: usize) {
        if max_chars >= self.char_len {
            return;
        }
        if let Some((byte_idx, _)) = self.text.char_indices().nth(max_chars) {
            self.text.truncate(byte_idx);
            self.char_len = max_chars;
        }
    }

    fn erase_to_cursor(&mut self, col: usize) {
        if self.char_len == 0 {
            return;
        }
        let erase_count = (col + 1).min(self.char_len);
        let end_byte = if erase_count >= self.char_len {
            self.text.len()
        } else {
            self.text
                .char_indices()
                .nth(erase_count)
                .map_or(self.text.len(), |(idx, _)| idx)
        };
        self.text
            .replace_range(..end_byte, &" ".repeat(erase_count));
    }
}

/// Stateful terminal line buffer that preserves ANSI parser state and cursor
/// position across PTY/pipe read chunks so split escape sequences never leak
/// and in-place progress redraws (`\r`, `CSI A/B/C/D/E/F/G/K/J`) update cleanly.
#[derive(Debug, Clone)]
pub struct TerminalBuffer {
    lines: VecDeque<TerminalLine>,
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
            lines: VecDeque::new(),
            row: 0,
            col: 0,
            max_lines,
            parser: AnsiState::Normal,
            csi_params: String::new(),
            saved_cursor: None,
        }
    }

    pub fn iter_lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().map(|l| l.text.as_str())
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn join_lines(&self) -> String {
        let total_len: usize = self
            .lines
            .iter()
            .map(|l| l.text.len() + 1)
            .sum::<usize>()
            .saturating_sub(1);
        let mut out = String::with_capacity(total_len);
        for (i, line) in self.lines.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&line.text);
        }
        out
    }

    pub fn current_line(&self) -> Option<&str> {
        self.lines.get(self.row).map(|l| l.text.as_str())
    }

    /// Best-effort detection of the prompt a script is currently waiting on.
    ///
    /// Multi-line TUIs (`@clack/prompts`, `inquirer`, `dialoguer`) draw the
    /// question several rows above the cursor and follow it with a radio or
    /// confirm selector, so the last rows are scanned instead of only the
    /// cursor row.
    pub fn prompt_question(&self) -> Option<&str> {
        if let Some(found) = self
            .lines
            .iter()
            .rev()
            .take(PROMPT_SCAN_LINES)
            .find(|line| looks_like_question(&line.text))
        {
            return Some(found.text.as_str());
        }
        let len = self.lines.len();
        let selector_idx = (len.saturating_sub(SELECTOR_SCAN_LINES)..len)
            .rev()
            .find(|&idx| is_tui_selector(&self.lines[idx].text))?;
        // The selector row itself is UI chrome; the prompt text lives above it.
        if let Some(above) = self
            .lines
            .iter()
            .take(selector_idx)
            .rev()
            .find(|line| has_prompt_text(&line.text))
        {
            return Some(above.text.as_str());
        }
        Some(self.lines[selector_idx].text.as_str())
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
                            if let Some(line) = self.lines.get_mut(self.row) {
                                line.pop_if_at(self.col + 1);
                            }
                        }
                    }
                    c if c.is_control() && c != '\t' => {}
                    c => {
                        self.ensure_row(self.row);
                        if let Some(line) = self.lines.get_mut(self.row) {
                            line.write_char_at(self.col, c);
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
                self.col = self
                    .col
                    .saturating_add(csi_first_param(params, 1).max(1))
                    .min(MAX_LINE_CHARS);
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
                        0 => line.truncate_chars(self.col),
                        1 => line.erase_to_cursor(self.col),
                        2 => line.clear(),
                        _ => {}
                    }
                }
            }
            'J' => {
                if csi_first_param(params, 0) == 0 && self.row < self.lines.len() {
                    if let Some(line) = self.lines.get_mut(self.row) {
                        line.truncate_chars(self.col);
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
            self.lines.push_back(TerminalLine::default());
        }
        self.row += 1;
        while self.lines.len() <= self.row {
            self.lines.push_back(TerminalLine::default());
        }
        self.trim_scrollback();
    }

    fn ensure_row(&mut self, target: usize) {
        while self.lines.len() <= target {
            self.lines.push_back(TerminalLine::default());
        }
        self.trim_scrollback();
    }

    fn trim_scrollback(&mut self) {
        if self.max_lines > 0 && self.lines.len() > self.max_lines {
            let drop_count = self.lines.len() - self.max_lines;
            for _ in 0..drop_count {
                self.lines.pop_front();
            }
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

/// Append a terminal output chunk into a bounded line buffer, handling `\r\n`,
/// standalone `\r` progress overwrites, CSI redraws, and `\x08` backspaces.
pub fn apply_terminal_output(lines: &mut Vec<String>, chunk: &str, max_lines: usize) {
    let existing: VecDeque<TerminalLine> = lines.drain(..).map(TerminalLine::new).collect();
    let row = existing.len().saturating_sub(1);
    let col = existing
        .back()
        .map_or(0, |l| l.char_len)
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
    *lines = buf.lines.into_iter().map(|l| l.text).collect();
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

pub fn looks_like_question(line: &str) -> bool {
    let lower = line.trim().to_ascii_lowercase();
    lower.ends_with(':')
        || lower.contains("y/n")
        || lower.starts_with("press ")
        || lower.split_whitespace().any(|word| word.ends_with('?'))
}

/// How many trailing rows are scanned for a question line.
const PROMPT_SCAN_LINES: usize = 4;
/// How many trailing rows are scanned for a TUI radio/confirm selector.
const SELECTOR_SCAN_LINES: usize = 3;

/// Leading box-drawing decorations used to frame TUI prompts.
fn trim_box_prefix(line: &str) -> &str {
    line.trim_start_matches(|c: char| c.is_whitespace() || is_box_char(c))
}

fn is_box_char(c: char) -> bool {
    matches!(c, '│' | '├' | '└' | '◆' | '◇')
}

/// True when the line carries text besides box-drawing chrome (`│`, `└`, …).
fn has_prompt_text(line: &str) -> bool {
    !trim_box_prefix(line).trim().is_empty()
}

/// Radio (`○`/`●`) or confirm (`❯`/`▸`) selector row rendered by TUI prompts.
fn is_tui_selector(line: &str) -> bool {
    if line.contains('○') && line.contains('●') {
        return true;
    }
    let trimmed = trim_box_prefix(line);
    trimmed.starts_with("❯ ") || trimmed.starts_with("▸ ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_applies_terminal_controls() {
        assert_eq!(
            strip_ansi("\x1b[32mOK\x1b[0m \x1b]0;title\x07done"),
            "OK done"
        );

        let mut lines = Vec::new();
        apply_terminal_output(&mut lines, "10%\r50%\r100%\r\nDone!\x08", 10);
        assert_eq!(lines, vec!["100%", "Done"]);

        let mut long_lines = Vec::new();
        let long_chunk = format!("{}\nnext", "a".repeat(MAX_LINE_CHARS + 500));
        apply_terminal_output(&mut long_lines, &long_chunk, 10);
        assert_eq!(long_lines.len(), 2);
        assert_eq!(long_lines[0].chars().count(), MAX_LINE_CHARS);
        assert_eq!(long_lines[1], "next");

        assert_eq!(
            strip_ansi("\x1b_ignored\x1b\\\x1b(B\x1bP1$q\x1b\\visible"),
            "visible"
        );
    }

    #[test]
    fn terminal_buffer_handles_split_escape_sequences() {
        let mut buf = TerminalBuffer::new(50);
        buf.push_str("Start\x1b]7501;state=work");
        buf.push_str("ing:progress=53:msg=UnVubmluZw==:app=topgrade");
        buf.push_str("\x07 ok\n");
        buf.push_str("\x1b_hidden");
        buf.push_str("\x1b\\line\x1b[");
        buf.push_str("1G\x1b[");
        buf.push_str("2Kreplaced");
        assert_eq!(
            buf.iter_lines().collect::<Vec<_>>(),
            vec!["Start ok", "replaced"]
        );
    }

    #[test]
    fn terminal_buffer_handles_in_place_single_and_multiline_redraws() {
        let mut spinner = TerminalBuffer::new(50);
        spinner.push_str("Downloading… ▕ ⣾ ▏");
        spinner.push_str("\x1b[1G\x1b[2KDownloading… ▕ ⣽ ▏");
        spinner.push_str("\x1b[3D\x1b[0K⣿ ▏");
        assert_eq!(
            spinner.iter_lines().collect::<Vec<_>>(),
            vec!["Downloading… ▕ ⣿ ▏"]
        );

        let mut dnf = TerminalBuffer::new(50);
        dnf.push_str("Header\nRepo A 10%\nRepo B 20%\nRepo C 30%");
        dnf.push_str("\x1b[2A\x1b[1G\x1b[0J");
        dnf.push_str("Repo A 100%\nRepo B 100%");
        assert_eq!(
            dnf.iter_lines().collect::<Vec<_>>(),
            vec!["Header", "Repo A 100%", "Repo B 100%"]
        );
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
    fn detects_multiline_tui_prompt_questions() {
        let mut buf = TerminalBuffer::new(50);
        buf.push_str(
            "│  Snyk · 3 issues\n│\n◆  Install the update for find-skills anyway?\n│  ○ Yes / ● No\n└",
        );
        assert_eq!(
            buf.prompt_question(),
            Some("◆  Install the update for find-skills anyway?")
        );

        // A selector without a `?`/`:` fallback still resolves to the row above.
        let mut selector = TerminalBuffer::new(50);
        selector.push_str("│  Pick a package manager\n│  ○ npm / ● pnpm\n└");
        assert_eq!(
            selector.prompt_question(),
            Some("│  Pick a package manager")
        );

        // Progress and status chatter is never reported as a prompt.
        let mut status = TerminalBuffer::new(50);
        status.push_str("│  Snyk · 3 issues\n│\nDownloading 45% [====>     ] 1.2 MiB/s\n└");
        assert_eq!(status.prompt_question(), None);

        let mut building = TerminalBuffer::new(50);
        building.push_str("Building fletch v0.1.13\nGET https://example.com/?page=2\n└");
        assert_eq!(building.prompt_question(), None);
    }

    #[test]
    fn tells_questions_from_progress() {
        for line in [
            ":: Proceed with installation? [Y/n] ",
            "Retry? (y)es/(N)o/(q)uit",
            "Overwrite file (y/n) ",
            "Enter a number: ",
            "Press Enter to continue",
        ] {
            assert!(looks_like_question(line), "{line}");
        }
        for line in [
            "",
            "Downloading 45% [====>     ] 1.2 MiB/s",
            "GET https://example.com/?page=2",
            "Building fletch v0.1.13",
        ] {
            assert!(!looks_like_question(line), "{line}");
        }
    }
}
