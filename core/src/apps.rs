use std::collections::HashSet;
#[cfg(target_os = "linux")]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
    pub desktop_path: PathBuf,
}

/// Parse an XDG `.desktop` file into an `AppEntry`.
pub fn parse_desktop_entry(content: &str, desktop_path: &Path) -> Option<AppEntry> {
    let mut in_desktop_entry = false;
    let mut entry_type: Option<String> = None;
    let mut name: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut generic_name: Option<String> = None;
    let mut exec: Option<String> = None;
    let mut icon: Option<String> = None;
    let mut keywords: Vec<String> = Vec::new();
    let mut terminal = false;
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
            "Name" => name = Some(value.to_string()),
            "Comment" => comment = Some(value.to_string()),
            "GenericName" => generic_name = Some(value.to_string()),
            "Exec" => exec = Some(value.to_string()),
            "Icon" if !value.is_empty() => icon = Some(value.to_string()),
            "Keywords" => {
                keywords = value
                    .split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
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

    let icon_path = icon.as_deref().and_then(resolve_icon_path);

    Some(AppEntry {
        id,
        name,
        comment: comment.or(generic_name).unwrap_or_default(),
        exec,
        icon,
        icon_path,
        keywords,
        terminal,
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

    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                current.push(c);
            }
            continue;
        }
        if in_double {
            match c {
                '"' => in_double = false,
                '\\' => {
                    if let Some(escaped) = chars.next() {
                        current.push(escaped);
                    }
                }
                '%' => match chars.peek().copied() {
                    Some('%') => {
                        chars.next();
                        current.push('%');
                    }
                    Some(
                        'f' | 'F' | 'u' | 'U' | 'i' | 'c' | 'k' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm',
                    ) => {
                        chars.next();
                    }
                    _ => current.push('%'),
                },
                _ => current.push(c),
            }
            continue;
        }

        match c {
            '\'' => {
                in_single = true;
                had_token = true;
            }
            '"' => {
                in_double = true;
                had_token = true;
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

/// Resolve an icon name or absolute path across standard XDG icon directories.
pub fn resolve_icon_path(icon: &str) -> Option<PathBuf> {
    let as_path = Path::new(icon);
    if as_path.is_absolute() {
        return as_path.is_file().then(|| as_path.to_path_buf());
    }

    #[cfg(target_os = "linux")]
    {
        let mut bases = Vec::new();
        if let Some(data) = dirs::data_local_dir() {
            bases.push(data.join("icons"));
            bases.push(data.join("flatpak/exports/share/icons"));
        }
        if let Some(home) = dirs::home_dir() {
            bases.push(home.join(".icons"));
        }
        bases.push(PathBuf::from("/usr/share/icons"));
        bases.push(PathBuf::from("/usr/local/share/icons"));
        bases.push(PathBuf::from("/var/lib/flatpak/exports/share/icons"));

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
        let exts = ["svg", "png", "xpm"];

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
                    for ext in exts {
                        let candidate = dir.join(format!("{icon}.{ext}"));
                        if candidate.is_file() {
                            return Some(candidate);
                        }
                    }
                }
            }
        }

        for pixmap_dir in [
            PathBuf::from("/usr/share/pixmaps"),
            PathBuf::from("/usr/local/share/pixmaps"),
        ] {
            for ext in exts {
                let candidate = pixmap_dir.join(format!("{icon}.{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            let direct = pixmap_dir.join(icon);
            if direct.is_file() {
                return Some(direct);
            }
        }
    }

    None
}

/// Discover installed applications on Linux (XDG `.desktop`) and Windows (Start Menu `.lnk`).
pub fn discover_apps() -> Vec<AppEntry> {
    let mut apps = Vec::new();
    let mut seen_ids = HashSet::new();

    #[cfg(target_os = "linux")]
    {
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
                if let Some(app) = parse_desktop_entry(&content, &path) {
                    apps.push(app);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let mut dirs_to_scan = Vec::new();
        if let Ok(program_data) = std::env::var("PROGRAMDATA") {
            dirs_to_scan
                .push(PathBuf::from(program_data).join("Microsoft/Windows/Start Menu/Programs"));
        }
        if let Ok(app_data) = std::env::var("APPDATA") {
            dirs_to_scan
                .push(PathBuf::from(app_data).join("Microsoft/Windows/Start Menu/Programs"));
        }
        for dir in dirs_to_scan {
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

/// Launch an application detached from the current process.
pub fn launch_app(app: &AppEntry) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", &app.exec])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        return Ok(());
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

        if app.terminal {
            let terminals: [(&str, &[&str]); 6] = [
                ("ghostty", &["-e"]),
                ("kitty", &["--"]),
                ("alacritty", &["-e"]),
                ("foot", &["--"]),
                ("wezterm", &["start", "--"]),
                ("xterm", &["-e"]),
            ];
            for (term, flag) in terminals {
                if let Ok(child) = Command::new(term)
                    .args(flag)
                    .arg(program)
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    let _ = child;
                    return Ok(());
                }
            }
        }

        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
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
    }
}
