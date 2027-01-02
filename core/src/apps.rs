#[cfg(target_os = "linux")]
use std::collections::HashMap;
use std::collections::HashSet;
#[cfg(not(target_os = "windows"))]
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "windows"))]
use std::process::Command;
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub icon: Option<String>,
    pub icon_path: Option<PathBuf>,
    pub keywords: Vec<String>,
    pub terminal: bool,
    pub working_dir: Option<PathBuf>,
    pub desktop_path: PathBuf,
}

/// Undo the desktop entry string escapes (`\s`, `\n`, `\t`, `\r`, `\\`), keeping unknown ones as written.
fn unescape_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            other => {
                out.push('\\');
                out.extend(other);
            }
        }
    }
    out
}

/// Parse an XDG `.desktop` file into an `AppEntry`.
pub fn parse_desktop_entry(content: &str, desktop_path: &Path) -> Option<AppEntry> {
    parse_desktop_entry_inner(content, desktop_path, None)
}

fn parse_desktop_entry_inner(
    content: &str,
    desktop_path: &Path,
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))] icon_index: Option<&IconIndex>,
) -> Option<AppEntry> {
    let mut in_desktop_entry = false;
    let mut entry_type: Option<String> = None;
    let mut name: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut generic_name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut icon: Option<String> = None;
    let mut keywords: Vec<String> = Vec::new();
    let mut terminal = false;
    let mut working_dir: Option<PathBuf> = None;
    let mut no_display = false;
    let mut hidden = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if in_desktop_entry {
                break;
            }
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "Type" => entry_type = Some(value.to_string()),
            "Name" => name = Some(unescape_value(value)),
            "Comment" => comment = Some(unescape_value(value)),
            "GenericName" => generic_name = Some(unescape_value(value)),
            "Exec" => exec = Some(unescape_value(value)),
            "Icon" if !value.is_empty() => icon = Some(unescape_value(value)),
            "Path" if !value.is_empty() => working_dir = Some(unescape_value(value).into()),
            "Keywords" => {
                keywords = value
                    .split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(unescape_value)
                    .collect();
            }
            "Terminal" => terminal = value.eq_ignore_ascii_case("true"),
            "NoDisplay" => no_display = value.eq_ignore_ascii_case("true"),
            "Hidden" => hidden = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    if no_display || hidden {
        return None;
    }
    if entry_type.as_deref() != Some("Application") {
        return None;
    }
    let name = name.filter(|s| !s.is_empty())?;
    let exec = exec.filter(|s| !s.is_empty())?;

    let id = desktop_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.clone());

    let icon_path = icon.as_deref().and_then(|name| {
        #[cfg(target_os = "linux")]
        if let Some(index) = icon_index {
            return index.resolve(name);
        }
        resolve_icon_path(name)
    });

    Some(AppEntry {
        id,
        name,
        comment: comment.or(generic_name).unwrap_or_default(),
        exec,
        icon,
        icon_path,
        keywords,
        terminal,
        working_dir,
        desktop_path: desktop_path.to_path_buf(),
    })
}

/// Split an XDG `Exec=` string into argv tokens while stripping field codes
/// (`%f`, `%F`, `%u`, `%U`, `%i`, `%c`, `%k`, etc.).
pub fn split_exec_args(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = exec.chars().peekable();
    let mut had_token = false;
    let mut quoted_has_content = false;

    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                current.push(c);
                quoted_has_content = true;
            }
            continue;
        }
        if in_double {
            match c {
                '"' => {
                    in_double = false;
                    if quoted_has_content {
                        had_token = true;
                    }
                    quoted_has_content = false;
                }
                '\\' => {
                    // Inside quotes only these four are escapable, so `"C:\foo"` keeps its backslash.
                    let escaped = chars.next_if(|c| matches!(c, '"' | '`' | '$' | '\\'));
                    current.push(escaped.unwrap_or('\\'));
                    quoted_has_content = true;
                }
                '%' => match chars.peek().copied() {
                    Some('%') => {
                        chars.next();
                        current.push('%');
                        quoted_has_content = true;
                    }
                    Some(
                        'f' | 'F' | 'u' | 'U' | 'i' | 'c' | 'k' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm',
                    ) => {
                        chars.next();
                    }
                    _ => {
                        current.push('%');
                        quoted_has_content = true;
                    }
                },
                _ => {
                    current.push(c);
                    quoted_has_content = true;
                }
            }
            continue;
        }

        match c {
            '\'' => {
                in_single = true;
                quoted_has_content = false;
            }
            '"' => {
                in_double = true;
                quoted_has_content = false;
            }
            '\\' => {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                    had_token = true;
                }
            }
            '%' => match chars.peek().copied() {
                Some('%') => {
                    chars.next();
                    current.push('%');
                    had_token = true;
                }
                Some(
                    'f' | 'F' | 'u' | 'U' | 'i' | 'c' | 'k' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm',
                ) => {
                    chars.next();
                }
                _ => {
                    current.push('%');
                    had_token = true;
                }
            },
            c if c.is_ascii_whitespace() => {
                if had_token || !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                    had_token = false;
                }
            }
            _ => {
                current.push(c);
                had_token = true;
            }
        }
    }

    if had_token || !current.is_empty() {
        args.push(current);
    }

    args
}

#[cfg(not(target_os = "linux"))]
struct IconIndex;

#[cfg(target_os = "linux")]
struct IconIndex {
    by_stem: HashMap<String, PathBuf>,
    by_name: HashMap<String, PathBuf>,
}

#[cfg(target_os = "linux")]
impl IconIndex {
    fn build() -> Self {
        let mut by_stem = HashMap::new();
        let mut by_name = HashMap::new();

        let (bases, pixmaps) = linux_icon_dirs();
        let themes = ["hicolor", "Adwaita", "breeze", "Papirus", "Papirus-Dark"];
        let subdirs = [
            "scalable/apps",
            "256x256/apps",
            "128x128/apps",
            "96x96/apps",
            "64x64/apps",
            "48x48/apps",
            "32x32/apps",
        ];

        for base in &bases {
            if !base.is_dir() {
                continue;
            }
            for theme in themes {
                let theme_dir = base.join(theme);
                if !theme_dir.is_dir() {
                    continue;
                }
                for sub in subdirs {
                    let dir = theme_dir.join(sub);
                    let Ok(entries) = fs::read_dir(&dir) else {
                        continue;
                    };
                    for entry in entries.filter_map(Result::ok) {
                        let path = entry.path();
                        let ext = path
                            .extension()
                            .and_then(|e| e.to_str())
                            .map(str::to_ascii_lowercase);
                        if !matches!(ext.as_deref(), Some("svg" | "svgz" | "png" | "xpm")) {
                            continue;
                        }
                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                            let priority = icon_ext_priority(ext.as_deref());
                            by_stem
                                .entry(stem.to_string())
                                .and_modify(|existing: &mut PathBuf| {
                                    let existing_ext = existing
                                        .extension()
                                        .and_then(|e| e.to_str())
                                        .map(str::to_ascii_lowercase);
                                    if priority < icon_ext_priority(existing_ext.as_deref()) {
                                        *existing = path.clone();
                                    }
                                })
                                .or_insert_with(|| path.clone());
                        }
                        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                            by_name.entry(name.to_string()).or_insert(path);
                        }
                    }
                }
            }
        }

        for pixmap_dir in &pixmaps {
            let Ok(entries) = fs::read_dir(pixmap_dir) else {
                continue;
            };
            for entry in entries.filter_map(Result::ok) {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    by_name
                        .entry(name.to_string())
                        .or_insert_with(|| path.clone());
                }
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    by_stem.entry(stem.to_string()).or_insert(path);
                }
            }
        }

        Self { by_stem, by_name }
    }

    fn resolve(&self, icon: &str) -> Option<PathBuf> {
        let as_path = Path::new(icon);
        if as_path.is_absolute() {
            return as_path.is_file().then(|| as_path.to_path_buf());
        }
        self.by_stem
            .get(icon)
            .or_else(|| self.by_name.get(icon))
            .cloned()
    }
}

#[cfg(target_os = "linux")]
fn icon_ext_priority(ext: Option<&str>) -> u8 {
    match ext {
        Some("svg") => 0,
        Some("svgz") => 1,
        Some("png") => 2,
        Some("xpm") => 3,
        _ => 4,
    }
}

#[cfg(target_os = "linux")]
fn linux_icon_dirs() -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut bases = Vec::new();
    let mut pixmaps = Vec::new();
    let push_unique = |list: &mut Vec<PathBuf>, path: PathBuf| {
        if !list.contains(&path) {
            list.push(path);
        }
    };

    if let Some(data) = dirs::data_local_dir() {
        push_unique(&mut bases, data.join("icons"));
        push_unique(&mut bases, data.join("flatpak/exports/share/icons"));
        push_unique(&mut pixmaps, data.join("pixmaps"));
    }
    if let Some(home) = dirs::home_dir() {
        push_unique(&mut bases, home.join(".icons"));
    }
    if let Ok(xdg_dirs) = std::env::var("XDG_DATA_DIRS") {
        for part in xdg_dirs.split(':').filter(|s| !s.is_empty()) {
            let root = PathBuf::from(part);
            push_unique(&mut bases, root.join("icons"));
            push_unique(&mut pixmaps, root.join("pixmaps"));
        }
    }
    for fallback in [
        "/usr/local/share/icons",
        "/usr/share/icons",
        "/var/lib/flatpak/exports/share/icons",
    ] {
        push_unique(&mut bases, PathBuf::from(fallback));
    }
    for fallback in ["/usr/local/share/pixmaps", "/usr/share/pixmaps"] {
        push_unique(&mut pixmaps, PathBuf::from(fallback));
    }
    (bases, pixmaps)
}

/// Resolve an icon name or absolute path across standard XDG icon directories.
pub fn resolve_icon_path(icon: &str) -> Option<PathBuf> {
    let as_path = Path::new(icon);
    if as_path.is_absolute() {
        return as_path.is_file().then(|| as_path.to_path_buf());
    }

    #[cfg(target_os = "linux")]
    {
        IconIndex::build().resolve(icon)
    }

    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Lightweight snapshot of application directories (mtime + entry counts) used to
/// detect installs/removals without re-reading every `.desktop` or `.lnk` file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppsFingerprint(Vec<(PathBuf, Option<SystemTime>, usize)>);

/// Compute a deterministic fingerprint across `roots` and their immediate subdirectories.
pub fn apps_fingerprint_for(roots: &[PathBuf]) -> AppsFingerprint {
    let mut entries = Vec::new();
    for root in roots {
        let Ok(meta) = fs::metadata(root) else {
            entries.push((root.clone(), None, 0));
            continue;
        };
        if !meta.is_dir() {
            entries.push((root.clone(), None, 0));
            continue;
        }
        let mut count = 0usize;
        if let Ok(rd) = fs::read_dir(root) {
            for entry in rd.filter_map(Result::ok) {
                count += 1;
                let path = entry.path();
                let is_dir = entry
                    .file_type()
                    .map(|ft| {
                        if ft.is_symlink() {
                            path.is_dir()
                        } else {
                            ft.is_dir()
                        }
                    })
                    .unwrap_or(false);
                if is_dir {
                    let sub_mtime = fs::metadata(&path).ok().and_then(|m| m.modified().ok());
                    let sub_count = fs::read_dir(&path)
                        .map(|it| it.filter_map(Result::ok).count())
                        .unwrap_or(0);
                    entries.push((path, sub_mtime, sub_count));
                }
            }
        }
        entries.push((root.clone(), meta.modified().ok(), count));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    AppsFingerprint(entries)
}

/// Compute a fingerprint of the platform's application directories.
pub fn apps_fingerprint() -> AppsFingerprint {
    apps_fingerprint_for(&application_dirs())
}

/// Discover installed applications and capture the pre-scan directory fingerprint.
pub fn discover_apps_with_fingerprint() -> (AppsFingerprint, Vec<AppEntry>) {
    let fp = apps_fingerprint();
    (fp, discover_apps())
}

/// Re-scan installed applications only when application directories changed since `last`.
pub fn discover_apps_if_changed(
    last: &AppsFingerprint,
) -> Option<(AppsFingerprint, Vec<AppEntry>)> {
    let current = apps_fingerprint();
    if current == *last {
        return None;
    }
    Some((current, discover_apps()))
}

fn application_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        linux_application_dirs()
    }
    #[cfg(target_os = "windows")]
    {
        windows_application_dirs()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Vec::new()
    }
}

#[cfg(target_os = "windows")]
fn windows_application_dirs() -> Vec<PathBuf> {
    let mut dirs_to_scan = Vec::new();
    if let Ok(program_data) = std::env::var("PROGRAMDATA") {
        dirs_to_scan
            .push(PathBuf::from(program_data).join("Microsoft/Windows/Start Menu/Programs"));
    }
    if let Ok(app_data) = std::env::var("APPDATA") {
        dirs_to_scan.push(PathBuf::from(app_data).join("Microsoft/Windows/Start Menu/Programs"));
    }
    dirs_to_scan
}

/// Discover installed applications on Linux (XDG `.desktop`) and Windows (Start Menu `.lnk`).
pub fn discover_apps() -> Vec<AppEntry> {
    let mut apps = Vec::new();
    let mut seen_ids = HashSet::new();

    #[cfg(target_os = "linux")]
    {
        let icon_index = IconIndex::build();
        for dir in linux_application_dirs() {
            if !dir.is_dir() {
                continue;
            }
            for path in walk_desktop_files(&dir) {
                let rel_id = path
                    .strip_prefix(&dir)
                    .ok()
                    .map(|p| p.to_string_lossy().replace('/', "-"))
                    .unwrap_or_else(|| {
                        path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    });
                if !seen_ids.insert(rel_id) {
                    continue;
                }
                let Ok(content) = fs::read_to_string(&path) else {
                    continue;
                };
                if let Some(app) = parse_desktop_entry_inner(&content, &path, Some(&icon_index)) {
                    apps.push(app);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        for dir in windows_application_dirs() {
            if !dir.is_dir() {
                continue;
            }
            for entry in walkdir::WalkDir::new(&dir)
                .into_iter()
                .filter_map(Result::ok)
            {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let is_lnk = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
                if !is_lnk {
                    continue;
                }
                let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                    continue;
                };
                if !seen_ids.insert(stem.to_ascii_lowercase()) {
                    continue;
                }
                apps.push(AppEntry {
                    id: format!("win:{stem}"),
                    name: stem,
                    comment: "Application".to_string(),
                    exec: path.to_string_lossy().into_owned(),
                    icon: None,
                    icon_path: None,
                    keywords: Vec::new(),
                    terminal: false,
                    working_dir: None,
                    desktop_path: path.to_path_buf(),
                });
            }
        }
    }

    let _ = &mut seen_ids;
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

#[cfg(target_os = "linux")]
fn linux_application_dirs() -> Vec<PathBuf> {
    let mut dirs_list = Vec::new();
    if let Some(data) = dirs::data_local_dir() {
        dirs_list.push(data.join("applications"));
        dirs_list.push(data.join("flatpak/exports/share/applications"));
    }
    if let Ok(xdg_dirs) = std::env::var("XDG_DATA_DIRS") {
        for part in xdg_dirs.split(':').filter(|s| !s.is_empty()) {
            let p = PathBuf::from(part).join("applications");
            if !dirs_list.contains(&p) {
                dirs_list.push(p);
            }
        }
    }
    for fallback in [
        "/usr/local/share/applications",
        "/usr/share/applications",
        "/var/lib/flatpak/exports/share/applications",
    ] {
        let p = PathBuf::from(fallback);
        if !dirs_list.contains(&p) {
            dirs_list.push(p);
        }
    }
    dirs_list
}

#[cfg(target_os = "linux")]
fn walk_desktop_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(root)
        .max_depth(3)
        .follow_links(true)
        .into_iter()
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if path.is_file() && path.extension().is_some_and(|ext| ext == "desktop") {
            files.push(path.to_path_buf());
        }
    }
    files
}

#[cfg(not(target_os = "windows"))]
const FALLBACK_TERMINALS: &[&str] = &[
    "xdg-terminal-exec",
    "ghostty",
    "kitty",
    "alacritty",
    "foot",
    "wezterm",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "xterm",
];

#[cfg(not(target_os = "windows"))]
fn terminal_exec_flags(term: &str) -> &'static [&'static str] {
    let name = Path::new(term)
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or(term);
    match name {
        "xdg-terminal-exec" => &[],
        "wezterm" => &["start", "--"],
        "kitty" | "foot" | "footclient" | "gnome-terminal" | "kgx" | "ptyxis" => &["--"],
        "xfce4-terminal" | "terminator" | "mate-terminal" => &["-x"],
        _ => &["-e"],
    }
}

/// Run a command in the user's terminal emulator, started in `dir` when given.
#[cfg(not(target_os = "windows"))]
pub(crate) fn open_in_terminal<S: AsRef<OsStr>>(argv: &[S], dir: Option<&Path>) -> io::Result<()> {
    let spawn = |term: &str| {
        let mut cmd = Command::new(term);
        cmd.args(terminal_exec_flags(term)).args(argv);
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        crate::spawn_detached(cmd)
    };
    if let Ok(term) = std::env::var("TERMINAL") {
        let term = term.trim();
        if !term.is_empty() && spawn(term).is_ok() {
            return Ok(());
        }
    }
    for term in FALLBACK_TERMINALS {
        if spawn(term).is_ok() {
            return Ok(());
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "no terminal emulator found",
    ))
}

/// Launch an application detached from the current process.
pub fn launch_app(app: &AppEntry) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        crate::shell_execute_open(std::ffi::OsStr::new(&app.exec))
    }

    #[cfg(not(target_os = "windows"))]
    {
        let argv = split_exec_args(&app.exec);
        let Some((program, args)) = argv.split_first() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "empty Exec command",
            ));
        };

        // A stale Path= would make the spawn fail, so it is ignored.
        let dir = app.working_dir.as_deref().filter(|dir| dir.is_dir());
        if app.terminal {
            return open_in_terminal(&argv, dir);
        }

        let mut cmd = Command::new(program);
        cmd.args(args);
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        crate::spawn_detached(cmd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_desktop_entry() {
        let content = r#"
[Desktop Entry]
Type=Application
Name=Visual Studio Code
Comment=Code Editing. Redefined.
Exec=/usr/bin/code --unity-launch %F
Icon=vscode
Keywords=editor;ide;rust;
Terminal=false
Categories=Development;IDE;

[Desktop Action new-empty-window]
Name=New Empty Window
Exec=/usr/bin/code --new-window %F
"#;
        let app = parse_desktop_entry(content, Path::new("/usr/share/applications/code.desktop"))
            .expect("should parse");
        assert_eq!(app.id, "code.desktop");
        assert_eq!(app.name, "Visual Studio Code");
        assert_eq!(app.comment, "Code Editing. Redefined.");
        assert_eq!(app.exec, "/usr/bin/code --unity-launch %F");
        assert_eq!(app.icon.as_deref(), Some("vscode"));
        assert_eq!(app.keywords, vec!["editor", "ide", "rust"]);
        assert!(!app.terminal);
    }

    #[test]
    fn skips_hidden_nodisplay_and_non_application() {
        let nodisplay = "[Desktop Entry]\nType=Application\nName=Foo\nExec=foo\nNoDisplay=true\n";
        assert!(parse_desktop_entry(nodisplay, Path::new("foo.desktop")).is_none());

        let hidden = "[Desktop Entry]\nType=Application\nName=Foo\nExec=foo\nHidden=true\n";
        assert!(parse_desktop_entry(hidden, Path::new("foo.desktop")).is_none());

        let link = "[Desktop Entry]\nType=Link\nName=Docs\nURL=https://example.com\n";
        assert!(parse_desktop_entry(link, Path::new("docs.desktop")).is_none());
    }

    #[test]
    fn splits_exec_args_and_strips_field_codes() {
        assert_eq!(
            split_exec_args(r#"/usr/bin/env "FOO=bar baz" app --flag %U %%literal"#),
            vec!["/usr/bin/env", "FOO=bar baz", "app", "--flag", "%literal"]
        );
        assert_eq!(split_exec_args("firefox %u"), vec!["firefox"]);
        assert_eq!(
            split_exec_args(r#"'/opt/My App/bin' --arg\ 1 %F"#),
            vec!["/opt/My App/bin", "--arg 1"]
        );
        assert_eq!(
            split_exec_args(r#"/usr/bin/app "%U""#),
            vec!["/usr/bin/app"]
        );
        assert_eq!(
            split_exec_args(r#"wine "C:\foo\\bar \"x\"""#),
            vec!["wine", r#"C:\foo\bar "x""#]
        );
    }

    #[test]
    fn string_escapes_are_undone_before_the_exec_line_is_split() {
        let content = r#"
[Desktop Entry]
Type=Application
Name=Foo\sBar
Exec=env "WINEPREFIX=/home/u/.wine" wine C:\\\\ProgramData\\\\Start\\ Menu\\\\Foo.lnk
"#;
        let app = parse_desktop_entry(content, Path::new("foo.desktop")).expect("should parse");
        assert_eq!(app.name, "Foo Bar");
        assert_eq!(
            split_exec_args(&app.exec),
            vec![
                "env",
                "WINEPREFIX=/home/u/.wine",
                "wine",
                r"C:\ProgramData\Start Menu\Foo.lnk"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn apps_start_in_their_path_folder() {
        let dir = std::env::temp_dir().join(format!("fletch-app-path-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create dir");
        fs::write(dir.join("start.sh"), "echo ok > started\n").expect("write script");
        let entry = |path: &Path| {
            let content = format!(
                "[Desktop Entry]\nType=Application\nName=Game\nExec=sh start.sh\nPath={}\n",
                path.display()
            );
            parse_desktop_entry(&content, Path::new("game.desktop")).expect("should parse")
        };
        launch_app(&entry(&dir)).expect("launch");
        let started = (0..500).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            dir.join("started").is_file()
        });
        let missing = launch_app(&entry(&dir.join("gone")));
        let _ = fs::remove_dir_all(&dir);
        assert!(started);
        assert!(missing.is_ok());
    }

    #[test]
    fn apps_fingerprint_detects_new_removed_and_created_dirs() {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("fletch-apps-fp-{}-{}", std::process::id(), nanos));
        let _ = fs::remove_dir_all(&base);

        let roots = vec![base.clone()];
        let missing = apps_fingerprint_for(&roots);

        fs::create_dir_all(&base).expect("create temp root");
        let empty = apps_fingerprint_for(&roots);
        assert_ne!(missing, empty);
        assert_eq!(empty, apps_fingerprint_for(&roots));

        let desktop = base.join("dropline.desktop");
        fs::write(
            &desktop,
            "[Desktop Entry]\nType=Application\nName=Dropline\nExec=dropline\n",
        )
        .expect("write desktop file");
        let with_file = apps_fingerprint_for(&roots);
        assert_ne!(empty, with_file);
        assert_eq!(with_file, apps_fingerprint_for(&roots));

        let sub = base.join("sub");
        fs::create_dir_all(&sub).expect("create subdir");
        let with_sub = apps_fingerprint_for(&roots);
        assert_ne!(with_file, with_sub);

        fs::write(sub.join("nested.desktop"), "").expect("write nested file");
        let with_nested = apps_fingerprint_for(&roots);
        assert_ne!(with_sub, with_nested);

        fs::remove_file(&desktop).expect("remove desktop file");
        let after_remove = apps_fingerprint_for(&roots);
        assert_ne!(with_nested, after_remove);

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn terminal_exec_flags_match_known_emulators_by_basename() {
        assert_eq!(terminal_exec_flags("gnome-terminal"), &["--"]);
        assert_eq!(terminal_exec_flags("/usr/bin/gnome-terminal"), &["--"]);
        assert_eq!(terminal_exec_flags("kgx"), &["--"]);
        assert_eq!(terminal_exec_flags("ptyxis"), &["--"]);
        assert_eq!(terminal_exec_flags("kitty"), &["--"]);
        assert_eq!(terminal_exec_flags("foot"), &["--"]);
        assert_eq!(terminal_exec_flags("xfce4-terminal"), &["-x"]);
        assert_eq!(terminal_exec_flags("/usr/bin/xfce4-terminal"), &["-x"]);
        assert_eq!(terminal_exec_flags("terminator"), &["-x"]);
        assert_eq!(terminal_exec_flags("mate-terminal"), &["-x"]);
        assert_eq!(terminal_exec_flags("wezterm"), &["start", "--"]);
        assert_eq!(terminal_exec_flags("xdg-terminal-exec"), &[] as &[&str]);
        assert_eq!(terminal_exec_flags("alacritty"), &["-e"]);
        assert_eq!(terminal_exec_flags("/opt/custom-term"), &["-e"]);
    }
}
