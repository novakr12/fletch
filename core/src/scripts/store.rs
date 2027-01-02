use super::{
    DEFAULT_TIMEOUT_SECS, MAX_METADATA_LINES, ScriptCommand, ScriptMode, default_timeout_secs,
};
use crate::config::scripts_dir;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn sanitize_header_value(raw: &str) -> String {
    raw.chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

fn strip_fletch_directive(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    trimmed
        .strip_prefix("# @fletch.")
        .or_else(|| trimmed.strip_prefix("// @fletch."))
        .or_else(|| trimmed.strip_prefix("#@fletch."))
        .or_else(|| trimmed.strip_prefix("//@fletch."))
}

fn strip_bom(content: &str) -> &str {
    content.strip_prefix('\u{feff}').unwrap_or(content)
}

fn split_script_parts(content: &str) -> (Option<String>, String) {
    let mut shebang: Option<String> = None;
    let mut body_lines: Vec<&str> = Vec::new();

    for (idx, line) in strip_bom(content).lines().enumerate() {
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
    let mut timeout_secs: Option<u64> = None;
    let mut saw_directive = false;

    for line in strip_bom(content).lines().take(MAX_METADATA_LINES) {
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
                    "terminal-window" => ScriptMode::TerminalWindow,
                    _ => ScriptMode::Compact,
                };
            }
            "arg" | "argument" => {
                needs_arg = !matches!(value.to_ascii_lowercase().as_str(), "false" | "0" | "no");
            }
            "timeout" => {
                if let Ok(secs) = value.parse::<u64>() {
                    timeout_secs = Some(secs.min(3_600));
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
        timeout_secs: timeout_secs.unwrap_or_else(|| default_timeout_secs(mode)),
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        has_script_ext
            || fs::metadata(path).is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        has_script_ext
    }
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

#[cfg(not(target_os = "windows"))]
fn shell_single_quote(raw: &str) -> String {
    format!("'{}'", raw.replace('\'', "'\\''"))
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn ps_single_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('\'');
    for ch in raw.chars() {
        // PowerShell treats curly single quotes as string delimiters as well.
        if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(ch);
        }
        out.push(ch);
    }
    out.push('\'');
    out
}

fn format_script_contents(lines: &[String], with_bom: bool) -> String {
    let extra = if with_bom { '\u{feff}'.len_utf8() } else { 0 };
    let len: usize =
        extra + lines.iter().map(String::len).sum::<usize>() + lines.len().saturating_sub(1);
    let mut out = String::with_capacity(len);
    if with_bom {
        out.push('\u{feff}');
    }
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(line);
    }
    out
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
    let safe_title = sanitize_header_value(title);
    let safe_desc = sanitize_header_value(description);
    let mode_str = match mode {
        ScriptMode::Silent => "silent",
        ScriptMode::Compact => "compact",
        ScriptMode::Full => "full",
        ScriptMode::Interactive => "interactive",
        ScriptMode::TerminalWindow => "terminal-window",
    };
    let timeout = timeout_secs.min(3_600);
    let mut lines = Vec::new();
    if let Some(sb) = shebang {
        lines.push(sanitize_header_value(sb));
    }
    lines.push(format!("{prefix} @fletch.title {safe_title}"));
    if !safe_desc.is_empty() {
        lines.push(format!("{prefix} @fletch.description {safe_desc}"));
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
        // The script runs later, from another working directory.
        let path = std::path::absolute(trimmed).unwrap_or_else(|_| trimmed.into());
        #[cfg(target_os = "windows")]
        {
            format!("& {} @args", ps_single_quote(&path.to_string_lossy()))
        }
        #[cfg(not(target_os = "windows"))]
        {
            let quoted = shell_single_quote(&path.to_string_lossy());
            match super::runner::script_interpreter(&path) {
                Some(interp) => format!("exec {interp} {quoted} \"$@\""),
                None => format!("exec {quoted} \"$@\""),
            }
        }
    } else {
        trimmed.to_string()
    }
}

/// Comment marker for the metadata lines: `//` for JavaScript, `#` for the rest.
fn comment_prefix(ext: Option<&str>, shebang: Option<&str>) -> &'static str {
    let js_ext = matches!(ext, Some("js" | "mjs" | "cjs" | "ts" | "mts" | "cts"));
    let js_shebang = shebang.is_some_and(|line| {
        line.split(['/', ' ', '\t'])
            .any(|word| matches!(word, "node" | "nodejs" | "deno" | "bun"))
    });
    if js_ext || js_shebang { "//" } else { "#" }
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
/// Uses `create_new` to avoid TOCTOU collisions and sanitizes metadata headers.
pub fn create_script_in(
    dir: &Path,
    title: &str,
    description: &str,
    command_or_path: &str,
    mode: ScriptMode,
    needs_arg: bool,
    timeout_secs: u64,
) -> io::Result<PathBuf> {
    let safe_title = sanitize_header_value(title);
    let body_input = command_or_path.trim();
    if safe_title.is_empty() {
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
    let base_slug = slugify(&safe_title);
    #[cfg(target_os = "windows")]
    let (ext, shebang) = ("ps1", None);
    #[cfg(not(target_os = "windows"))]
    let (ext, shebang) = ("sh", Some("#!/usr/bin/env bash"));

    let mut lines = build_script_header(
        shebang,
        "#",
        &safe_title,
        description,
        mode,
        needs_arg,
        timeout_secs,
    );
    lines.push(format_command_body(body_input));
    lines.push(String::new());
    // Windows PowerShell 5.1 reads BOM-less .ps1 files in the legacy ANSI code page.
    let contents = format_script_contents(&lines, ext == "ps1");

    let mut suffix = 1usize;
    let path = loop {
        let name = if suffix == 1 {
            format!("{base_slug}.{ext}")
        } else {
            format!("{base_slug}-{suffix}.{ext}")
        };
        let candidate = dir.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                file.write_all(contents.as_bytes())?;
                break candidate;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                suffix += 1;
                continue;
            }
            Err(err) => return Err(err),
        }
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&path)?.permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms)?;
    }

    Ok(path)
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

/// Update an existing script inside the default Fletch scripts directory,
/// refusing to overwrite the body if the file on disk changed since
/// `expected_body` was loaded.
#[allow(clippy::too_many_arguments)]
pub fn update_script_if_unchanged(
    path: &Path,
    title: &str,
    description: &str,
    expected_body: &str,
    new_command: &str,
    mode: ScriptMode,
    needs_arg: bool,
    timeout_secs: u64,
) -> io::Result<PathBuf> {
    update_script_in_inner(
        &scripts_dir(),
        path,
        title,
        description,
        BodyUpdate::ReplaceIfUnchanged {
            expected: expected_body,
            replacement: new_command,
        },
        mode,
        needs_arg,
        timeout_secs,
    )
}

/// Update an existing script inside `dir`, refusing to overwrite the body if
/// the file on disk changed since `expected_body` was loaded.
#[allow(clippy::too_many_arguments)]
pub fn update_script_in_if_unchanged(
    dir: &Path,
    path: &Path,
    title: &str,
    description: &str,
    expected_body: &str,
    new_command: &str,
    mode: ScriptMode,
    needs_arg: bool,
    timeout_secs: u64,
) -> io::Result<PathBuf> {
    update_script_in_inner(
        dir,
        path,
        title,
        description,
        BodyUpdate::ReplaceIfUnchanged {
            expected: expected_body,
            replacement: new_command,
        },
        mode,
        needs_arg,
        timeout_secs,
    )
}

enum BodyUpdate<'a> {
    Keep,
    Replace(&'a str),
    ReplaceIfUnchanged {
        expected: &'a str,
        replacement: &'a str,
    },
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
    let body_update = match command_or_path {
        Some(cmd) => BodyUpdate::Replace(cmd),
        None => BodyUpdate::Keep,
    };
    update_script_in_inner(
        dir,
        path,
        title,
        description,
        body_update,
        mode,
        needs_arg,
        timeout_secs,
    )
}

#[allow(clippy::too_many_arguments)]
fn update_script_in_inner(
    dir: &Path,
    path: &Path,
    title: &str,
    description: &str,
    body_update: BodyUpdate<'_>,
    mode: ScriptMode,
    needs_arg: bool,
    timeout_secs: u64,
) -> io::Result<PathBuf> {
    let safe_title = sanitize_header_value(title);
    if safe_title.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "script title cannot be empty",
        ));
    }
    let replacement = match body_update {
        BodyUpdate::Keep => None,
        BodyUpdate::Replace(cmd)
        | BodyUpdate::ReplaceIfUnchanged {
            replacement: cmd, ..
        } => {
            if cmd.trim().is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "command or script path cannot be empty",
                ));
            }
            Some(cmd)
        }
    };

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
    if let BodyUpdate::ReplaceIfUnchanged { expected, .. } = body_update
        && existing_body != expected
    {
        return Err(io::Error::other(
            "script file changed on disk since Edit opened; reopen Edit to avoid overwriting it",
        ));
    }
    let ext = canon_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let prefix = comment_prefix(ext.as_deref(), existing_shebang.as_deref());
    let shebang = existing_shebang
        .or_else(|| (ext.as_deref() == Some("sh")).then(|| "#!/usr/bin/env bash".to_string()));

    let mut lines = build_script_header(
        shebang.as_deref(),
        prefix,
        &safe_title,
        description,
        mode,
        needs_arg,
        timeout_secs,
    );
    match replacement {
        Some(raw_cmd) => lines.push(format_command_body(raw_cmd)),
        None => lines.push(existing_body),
    }
    lines.push(String::new());

    let with_bom = existing.starts_with('\u{feff}') || ext.as_deref() == Some("ps1");
    let contents = format_script_contents(&lines, with_bom);

    #[cfg(unix)]
    let mut perms = fs::metadata(&canon_path)?.permissions();
    crate::write_file_atomic(&canon_path, contents.as_bytes())?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if ext.as_deref() == Some("sh") || shebang.is_some() {
            perms.set_mode(perms.mode() | 0o100);
        }
        fs::set_permissions(&canon_path, perms)?;
    }

    Ok(canon_path)
}

/// Delete a script file inside the default Fletch scripts directory.
pub fn delete_script(path: &Path) -> io::Result<()> {
    delete_script_in(&scripts_dir(), path)
}

/// Delete `path` only if it lies directly inside `dir`. A symlink is removed
/// itself; the script it points to stays.
pub fn delete_script_in(dir: &Path, path: &Path) -> io::Result<()> {
    let canon_dir = fs::canonicalize(dir)?;
    let canon_parent = path.parent().map(fs::canonicalize).transpose()?;
    match path.file_name() {
        Some(name) if canon_parent.as_ref() == Some(&canon_dir) => {
            fs::remove_file(canon_dir.join(name))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing to delete file outside scripts directory",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "fletch-scripts-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn sanitizes_newlines_in_metadata_headers() {
        let dir = temp_dir("inject");
        let path = create_script_in(
            &dir,
            "Safe\nrm -rf /",
            "Desc\r\necho injected",
            "echo ok",
            ScriptMode::Full,
            false,
            30,
        )
        .expect("create sanitized script");
        let content = fs::read_to_string(&path).expect("read");
        let _ = fs::remove_dir_all(&dir);
        assert!(content.contains("# @fletch.title Safe rm -rf /"));
        assert!(content.contains("# @fletch.description Desc  echo injected"));
        assert!(!content.lines().any(|l| l.starts_with("rm -rf")));
        assert!(!content.lines().any(|l| l.starts_with("echo injected")));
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

    #[test]
    fn humanizes_and_discovers_headerless_scripts_and_creates_wrappers() {
        assert_eq!(
            humanize_filename(Path::new("/tmp/update-soundscape_now.sh")),
            "Update Soundscape Now"
        );

        let dir = temp_dir("auto");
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
        assert!(wrapped_content.contains("exec sh '") || wrapped_content.contains("& '"));
        assert!(wrapped_content.contains("@fletch.timeout 120"));

        let discovered = discover_scripts_in(&dir);
        let titles: Vec<&str> = discovered.iter().map(|s| s.title.as_str()).collect();
        let _ = fs::remove_dir_all(&dir);

        assert!(titles.contains(&"Quick Check"));
        assert!(titles.contains(&"My Task"));
        assert!(titles.contains(&"Real"));
    }

    #[test]
    fn parses_interactive_mode_and_safely_deletes_scripts() {
        let content = "#!/usr/bin/env bash\n# @fletch.title Topgrade\n# @fletch.mode interactive\n";
        let parsed = parse_script_metadata(content, Path::new("/tmp/topgrade.sh")).expect("parse");
        assert_eq!(parsed.mode, ScriptMode::Interactive);
        assert_eq!(parsed.timeout_secs, 0);

        let compat = "#!/usr/bin/env bash\n# @fletch.title Old\n# @fletch.mode terminal\n";
        let parsed_old = parse_script_metadata(compat, Path::new("/tmp/old.sh")).expect("parse");
        assert_eq!(parsed_old.mode, ScriptMode::Interactive);

        let base = temp_dir("del");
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

    #[cfg(unix)]
    #[test]
    fn deleting_a_symlink_keeps_the_script_it_points_to() {
        let base = temp_dir("del-link");
        let dir = base.join("scripts");
        fs::create_dir_all(&dir).expect("create dir");
        for target in [dir.join("real.sh"), base.join("outside.sh")] {
            fs::write(&target, "echo ok\n").expect("write target");
            let link = dir.join("alias.sh");
            std::os::unix::fs::symlink(&target, &link).expect("link");
            delete_script_in(&dir, &link).expect("delete link");
            assert!(!link.is_symlink());
            assert!(target.exists());
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn a_wrapped_file_runs_without_the_execute_bit() {
        let dir = temp_dir("wrap");
        fs::create_dir_all(&dir).expect("create dir");
        let target = dir.join("it's plain.sh");
        fs::write(&target, "echo \"ran $1\"\n").expect("write target");
        let wrapper = create_script_in(
            &dir,
            "Wrapper",
            "",
            &target.to_string_lossy(),
            ScriptMode::Full,
            true,
            30,
        )
        .expect("create wrapper");
        let out = std::process::Command::new("bash")
            .arg(&wrapper)
            .arg("arg")
            .output()
            .expect("run wrapper");
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "ran arg\n");
    }

    #[test]
    fn a_relative_script_path_is_saved_as_an_absolute_one() {
        // Tests run in the crate's own folder.
        let body = format_command_body("./Cargo.toml");
        let full = std::env::current_dir().expect("cwd").join("Cargo.toml");
        assert!(body.contains(&*full.to_string_lossy()), "{body}");
    }

    #[test]
    fn editing_keeps_a_leading_bom_and_valid_javascript() {
        let dir = temp_dir("bom-js");
        fs::create_dir_all(&dir).expect("create dir");
        let retitle = |name: &str, content: &str| {
            let path = dir.join(name);
            fs::write(&path, content).expect("write");
            update_script_in(&dir, &path, "New", "", None, ScriptMode::Full, false, 30)
                .expect("update");
            fs::read_to_string(&path).expect("read")
        };
        let header = |c: &str| {
            format!("{c} @fletch.title New\n{c} @fletch.mode full\n{c} @fletch.timeout 30\n\n")
        };

        let ps1 = "\u{feff}# @fletch.title Old\n\nWrite-Output 'é'\nexit\n";
        let meta = parse_script_metadata(ps1, Path::new("a.ps1")).expect("first line is read");
        assert_eq!(meta.title, "Old");
        assert_eq!(
            retitle("a.ps1", ps1),
            format!("\u{feff}{}Write-Output 'é'\nexit\n", header("#"))
        );

        // A .ps1 file without a BOM gets one on save so PowerShell 5.1 reads UTF-8.
        let ps1_no_bom = "# @fletch.title Željko\n\nWrite-Output 'Završeno'\n";
        let saved_ps1 = retitle("b.ps1", ps1_no_bom);
        assert!(saved_ps1.starts_with('\u{feff}'));
        assert!(saved_ps1.contains("Write-Output 'Završeno'"));
        assert_eq!(
            parse_script_metadata(&saved_ps1, Path::new("b.ps1"))
                .expect("parse bom ps1")
                .title,
            "New"
        );

        // format_script_contents prepends BOM when requested without disturbing directives.
        let rendered = format_script_contents(
            &[
                "# @fletch.title Čišćenje".to_string(),
                String::new(),
                "Write-Output 'é'".to_string(),
            ],
            true,
        );
        assert!(rendered.starts_with('\u{feff}'));
        assert_eq!(
            parse_script_metadata(&rendered, Path::new("c.ps1"))
                .expect("parse rendered")
                .title,
            "Čišćenje"
        );

        for (name, shebang) in [
            ("tool", "#!/usr/bin/env node\n"),
            ("deno-tool", "#!/usr/bin/env -S deno run\n"),
            ("m.mjs", ""),
        ] {
            assert_eq!(
                retitle(name, &format!("{shebang}let a;\nlet b;\n")),
                format!("{shebang}{}let a;\nlet b;\n", header("//"))
            );
        }
        assert!(retitle("node-helper", "#!/bin/sh\n:\n").contains(&header("#")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_refuses_to_overwrite_a_body_changed_on_disk() {
        let dir = temp_dir("edit-conflict");
        fs::create_dir_all(&dir).expect("create dir");
        let path = create_script_in(&dir, "Sync", "", "echo old", ScriptMode::Full, false, 30)
            .expect("create");
        let loaded = read_script_body(&path).expect("read body");

        // External editor expands the script into multiple lines.
        let edited = "#!/usr/bin/env bash\n# @fletch.title Sync\n\necho step 1\necho step 2\n";
        fs::write(&path, edited).expect("write external edit");

        // Updating metadata only (None) keeps the externally edited body.
        update_script_in(
            &dir,
            &path,
            "Sync Updated",
            "",
            None,
            ScriptMode::Full,
            false,
            60,
        )
        .expect("keep body");
        assert_eq!(
            read_script_body(&path).expect("body"),
            "echo step 1\necho step 2"
        );

        // Updating the body with a stale expected_body fails and keeps disk contents.
        let err = update_script_in_if_unchanged(
            &dir,
            &path,
            "Sync Conflict",
            "",
            &loaded,
            "echo form edit",
            ScriptMode::Full,
            false,
            60,
        )
        .expect_err("should detect disk change");
        assert!(err.to_string().contains("changed on disk"), "{err}");
        assert_eq!(
            read_script_body(&path).expect("body preserved"),
            "echo step 1\necho step 2"
        );

        // Matching expected_body allows replacing it.
        update_script_in_if_unchanged(
            &dir,
            &path,
            "Sync Replaced",
            "",
            "echo step 1\necho step 2",
            "echo new",
            ScriptMode::Full,
            false,
            60,
        )
        .expect("replace when unchanged");
        assert_eq!(read_script_body(&path).expect("body replaced"), "echo new");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zero_timeout_means_no_limit_in_headers() {
        let full = "# @fletch.mode full\n# @fletch.timeout 0\n";
        let parsed_full =
            parse_script_metadata(full, Path::new("/tmp/full.sh")).expect("parse full");
        assert_eq!(parsed_full.timeout_secs, 0);

        let interactive = "# @fletch.mode interactive\n# @fletch.timeout 45\n";
        let parsed_interactive =
            parse_script_metadata(interactive, Path::new("/tmp/inter.sh")).expect("parse inter");
        assert_eq!(parsed_interactive.timeout_secs, 45);

        let huge = "# @fletch.timeout 99999\n";
        let parsed_huge =
            parse_script_metadata(huge, Path::new("/tmp/huge.sh")).expect("parse huge");
        assert_eq!(parsed_huge.timeout_secs, 3_600);

        let dir = temp_dir("nolimit");
        let path = create_script_in(
            &dir,
            "No Limit",
            "Run forever",
            "echo ok",
            ScriptMode::Interactive,
            false,
            0,
        )
        .expect("create script");
        let content = fs::read_to_string(&path).expect("read");
        assert!(content.contains("@fletch.timeout 0"));
        let meta = parse_script_metadata(&content, &path).expect("parse created");
        assert_eq!(meta.timeout_secs, 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_and_updates_single_multiline_and_js_scripts() {
        let base = temp_dir("edit");
        let dir = base.join("scripts");
        fs::create_dir_all(&dir).expect("create dir");
        let outside = base.join("outside.sh");
        fs::write(&outside, "#!/bin/sh\necho outside\n").expect("write outside");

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

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&sh_path, fs::Permissions::from_mode(0o700)).expect("chmod");
            update_script_in(
                &dir,
                &sh_path,
                "New Title",
                "New desc",
                None,
                ScriptMode::Full,
                false,
                60,
            )
            .expect("update private sh");
            let mode = fs::metadata(&sh_path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "a private script should stay private");
        }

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
