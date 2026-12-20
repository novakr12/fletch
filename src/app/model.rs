use fletch_core::apps::AppEntry;
use fletch_core::config::Snippet;
use fletch_core::files::FileEntry;
use fletch_core::frecency::FrecencyStore;
use fletch_core::fuzzy;
use fletch_core::scripts::{ScriptCommand, ScriptMode};
use fletch_core::system::SystemCommand;
use fletch_core::windows::WindowEntry;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteMode {
    Search,
    Clipboard,
    Settings,
    AddScript {
        editing_path: Option<PathBuf>,
        title: String,
        description: String,
        command: String,
        is_multiline: bool,
        mode: ScriptMode,
        timeout_secs: u64,
        needs_arg: bool,
    },
    ScriptArg {
        script: ScriptCommand,
        input: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchFilter {
    #[default]
    All,
    Apps,
    Windows,
    Files,
    Scripts,
}

impl SearchFilter {
    pub const ALL: [SearchFilter; 5] = [
        SearchFilter::All,
        SearchFilter::Apps,
        SearchFilter::Windows,
        SearchFilter::Files,
        SearchFilter::Scripts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Apps => "Apps",
            Self::Windows => "Windows",
            Self::Files => "Files",
            Self::Scripts => "Scripts",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Apps,
            Self::Apps => Self::Windows,
            Self::Windows => Self::Files,
            Self::Files => Self::Scripts,
            Self::Scripts => Self::All,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchItem {
    App(AppEntry),
    Window(WindowEntry),
    System(SystemCommand),
    Script(ScriptCommand),
    Snippet(Snippet),
    File(FileEntry),
    OpenMode {
        title: String,
        subtitle: String,
        target: PaletteMode,
    },
}

impl SearchItem {
    pub fn badge(&self) -> &'static str {
        match self {
            Self::App(_) => "App",
            Self::Window(_) => "Window",
            Self::System(_) => "System",
            Self::Script(_) => "Script",
            Self::Snippet(_) => "Snippet",
            Self::File(f) => {
                if f.is_dir {
                    "Folder"
                } else {
                    "File"
                }
            }
            Self::OpenMode { .. } => "View",
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::App(a) => &a.name,
            Self::Window(w) => &w.title,
            Self::System(s) => &s.name,
            Self::Script(s) => &s.title,
            Self::Snippet(s) => &s.name,
            Self::File(f) => &f.name,
            Self::OpenMode { title, .. } => title,
        }
    }

    pub fn subtitle(&self) -> String {
        match self {
            Self::App(a) => a.comment.clone(),
            Self::Window(w) => match &w.workspace {
                Some(ws) => format!("{}  ·  Workspace {ws}", w.app_class),
                None => w.app_class.clone(),
            },
            Self::System(s) => s.subtitle.clone(),
            Self::Script(s) => {
                if s.description.is_empty() {
                    s.path.display().to_string()
                } else {
                    s.description.clone()
                }
            }
            Self::Snippet(s) => format!("{}  ·  {}", s.trigger, s.content.replace('\n', " ")),
            Self::File(f) => f.parent_display.clone(),
            Self::OpenMode { subtitle, .. } => subtitle.clone(),
        }
    }

    pub fn frecency_id(&self) -> Option<String> {
        match self {
            Self::App(a) => Some(format!("app:{}", a.id)),
            Self::System(s) => Some(s.id.clone()),
            Self::Script(s) => Some(s.id.clone()),
            Self::Snippet(s) => Some(format!("snip:{}", s.trigger)),
            Self::File(f) => Some(format!("file:{}", f.path.display())),
            Self::Window(_) | Self::OpenMode { .. } => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RankedItem {
    pub item: SearchItem,
    pub score: f64,
    pub indices: Vec<usize>,
}

/// Detect quick prefix shortcuts (`w `, `f `, `s `, `cb `).
/// Returns `(effective_filter, stripped_query, show_clipboard_view)`.
pub fn parse_prefixed_query(raw: &str, active: SearchFilter) -> (SearchFilter, &str, bool) {
    if let Some(rest) = raw.strip_prefix("w ") {
        (SearchFilter::Windows, rest, false)
    } else if let Some(rest) = raw.strip_prefix("f ") {
        (SearchFilter::Files, rest, false)
    } else if let Some(rest) = raw.strip_prefix("s ") {
        (SearchFilter::Scripts, rest, false)
    } else if let Some(rest) = raw.strip_prefix("cb ") {
        (active, rest, true)
    } else {
        (active, raw, false)
    }
}

fn frecency_bonus(frec: f64, query_empty: bool, title_matched: bool, weight: f64) -> f64 {
    if frec <= 0.0 {
        return 0.0;
    }
    let base = (1.0 + frec).ln() * weight;
    if query_empty {
        base.min(72.0)
    } else if title_matched {
        base.min(48.0)
    } else {
        (base * 0.25).min(12.0)
    }
}

#[allow(clippy::too_many_arguments)]
pub fn rank_results(
    raw_query: &str,
    active_filter: SearchFilter,
    apps: &[AppEntry],
    windows: &[WindowEntry],
    system_commands: &[SystemCommand],
    scripts: &[ScriptCommand],
    snippets: &[Snippet],
    files: &[FileEntry],
    frecency: &FrecencyStore,
    clipboard_count: usize,
    max_results: usize,
) -> Vec<RankedItem> {
    if max_results == 0 {
        return Vec::new();
    }
    let (filter, query, _) = parse_prefixed_query(raw_query, active_filter);
    let q = query.trim();
    let mut out = Vec::new();

    if matches!(filter, SearchFilter::All | SearchFilter::Apps) {
        for app in apps {
            let kw: Vec<&str> = app.keywords.iter().map(String::as_str).collect();
            if let Some(m) = fuzzy::score_fields(q, &app.name, &app.comment, &kw) {
                let frec = frecency.score(&format!("app:{}", app.id));
                let boost = if q.is_empty() { 10.0 } else { 14.0 };
                out.push(RankedItem {
                    item: SearchItem::App(app.clone()),
                    score: m.score as f64
                        + frecency_bonus(frec, q.is_empty(), !m.indices.is_empty(), 16.0)
                        + boost,
                    indices: m.indices,
                });
            }
        }
    }

    if matches!(filter, SearchFilter::All | SearchFilter::Windows) {
        for win in windows {
            if let Some(m) = fuzzy::score_fields(q, &win.title, &win.app_class, &[]) {
                let boost = if filter == SearchFilter::Windows {
                    20.0
                } else {
                    6.0
                };
                out.push(RankedItem {
                    item: SearchItem::Window(win.clone()),
                    score: m.score as f64 + boost,
                    indices: m.indices,
                });
            }
        }
    }

    if filter == SearchFilter::All {
        let cb_subtitle = if clipboard_count == 1 {
            "1 saved item  ·  Alt+V to jump anytime".to_string()
        } else {
            format!("{clipboard_count} saved items  ·  Alt+V to jump anytime")
        };
        let mode_entries = [
            (
                "Clipboard History",
                cb_subtitle,
                &["clipboard", "paste", "history", "cb"][..],
                PaletteMode::Clipboard,
                if q.is_empty() { 11.0 } else { 8.5 },
            ),
            (
                "Settings",
                "Configure theme, accent, behavior & reload index".to_string(),
                &["settings", "preferences", "config", "theme"][..],
                PaletteMode::Settings,
                if q.is_empty() { 2.0 } else { 8.0 },
            ),
        ];
        for (title, subtitle, keywords, target, boost) in mode_entries {
            if let Some(m) = fuzzy::score_fields(q, title, &subtitle, keywords) {
                out.push(RankedItem {
                    item: SearchItem::OpenMode {
                        title: title.to_string(),
                        subtitle,
                        target,
                    },
                    score: m.score as f64 + boost,
                    indices: m.indices,
                });
            }
        }

        for cmd in system_commands {
            let kw: Vec<&str> = cmd.keywords.iter().map(String::as_str).collect();
            if let Some(m) = fuzzy::score_fields(q, &cmd.name, &cmd.subtitle, &kw) {
                let frec = frecency.score(&cmd.id);
                let boost = if q.is_empty() { 4.0 } else { 10.0 };
                out.push(RankedItem {
                    item: SearchItem::System(cmd.clone()),
                    score: m.score as f64
                        + frecency_bonus(frec, q.is_empty(), !m.indices.is_empty(), 16.0)
                        + boost,
                    indices: m.indices,
                });
            }
        }

        for snip in snippets {
            if let Some(m) = fuzzy::score_fields(q, &snip.name, &snip.trigger, &[&snip.content]) {
                let frec = frecency.score(&format!("snip:{}", snip.trigger));
                let boost = if q.is_empty() { 1.0 } else { 9.0 };
                out.push(RankedItem {
                    item: SearchItem::Snippet(snip.clone()),
                    score: m.score as f64
                        + frecency_bonus(frec, q.is_empty(), !m.indices.is_empty(), 14.0)
                        + boost,
                    indices: m.indices,
                });
            }
        }
    }

    if matches!(filter, SearchFilter::All | SearchFilter::Scripts) {
        for script in scripts {
            if let Some(m) = fuzzy::score_fields(q, &script.title, &script.description, &[]) {
                let frec = frecency.score(&script.id);
                let boost = if filter == SearchFilter::Scripts {
                    18.0
                } else {
                    8.0
                };
                out.push(RankedItem {
                    item: SearchItem::Script(script.clone()),
                    score: m.score as f64
                        + frecency_bonus(frec, q.is_empty(), !m.indices.is_empty(), 16.0)
                        + boost,
                    indices: m.indices,
                });
            }
        }
    }

    // Avoid flooding empty All view with thousands of files; show files when querying or filtered.
    let include_files =
        filter == SearchFilter::Files || (filter == SearchFilter::All && q.len() >= 2);
    if include_files {
        for file in files {
            if let Some(m) = fuzzy::score_fields(q, &file.name, &file.parent_display, &[]) {
                let frec = frecency.score(&format!("file:{}", file.path.display()));
                let boost = if filter == SearchFilter::Files {
                    16.0
                } else {
                    -4.0
                };
                out.push(RankedItem {
                    item: SearchItem::File(file.clone()),
                    score: m.score as f64
                        + frecency_bonus(frec, q.is_empty(), !m.indices.is_empty(), 12.0)
                        + boost,
                    indices: m.indices,
                });
            }
        }
    }

    out.sort_by(|a, b| {
        b.score.total_cmp(&a.score).then_with(|| {
            a.item
                .title()
                .to_lowercase()
                .cmp(&b.item.title().to_lowercase())
        })
    });
    out.truncate(max_results);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use fletch_core::windows::WindowBackend;
    use std::path::PathBuf;

    fn sample_app(id: &str, name: &str) -> AppEntry {
        AppEntry {
            id: id.to_string(),
            name: name.to_string(),
            comment: "Test app".to_string(),
            exec: name.to_lowercase(),
            icon: None,
            icon_path: None,
            keywords: Vec::new(),
            terminal: false,
            desktop_path: PathBuf::from(format!("/usr/share/applications/{id}")),
        }
    }

    #[test]
    fn prefix_filters_switch_scope() {
        assert_eq!(
            parse_prefixed_query("w code", SearchFilter::All),
            (SearchFilter::Windows, "code", false)
        );
        assert_eq!(
            parse_prefixed_query("f notes", SearchFilter::All),
            (SearchFilter::Files, "notes", false)
        );
        assert_eq!(
            parse_prefixed_query("s greet", SearchFilter::All),
            (SearchFilter::Scripts, "greet", false)
        );
        assert_eq!(
            parse_prefixed_query("cb hello", SearchFilter::All),
            (SearchFilter::All, "hello", true)
        );
    }

    #[test]
    fn frecency_boosts_preferred_app_and_respects_cap() {
        let apps = vec![
            sample_app("alpha.desktop", "Alpha"),
            sample_app("beta.desktop", "Beta"),
            sample_app("gamma.desktop", "Gamma"),
        ];
        let windows = vec![WindowEntry {
            id: "1".to_string(),
            title: "Alpha Window".to_string(),
            app_class: "alpha".to_string(),
            workspace: Some("1".to_string()),
            backend: WindowBackend::Hyprland,
        }];
        let mut frec = FrecencyStore::default();
        for _ in 0..5 {
            frec.record("app:beta.desktop");
        }

        let results = rank_results(
            "",
            SearchFilter::All,
            &apps,
            &windows,
            &[],
            &[],
            &[],
            &[],
            &frec,
            4,
            2,
        );
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].item.title(), "Beta");

        let only_wins = rank_results(
            "w alpha",
            SearchFilter::All,
            &apps,
            &windows,
            &[],
            &[],
            &[],
            &[],
            &frec,
            4,
            10,
        );
        assert_eq!(only_wins.len(), 1);
        assert_eq!(only_wins[0].item.badge(), "Window");
    }

    #[test]
    fn title_match_beats_heavily_used_description_match() {
        let mut stremio = sample_app("com.stremio.Stremio.desktop", "Stremio");
        stremio.comment = "Freedom To Stream".to_string();
        let topgrade = ScriptCommand {
            id: "script:topgrade.sh".to_string(),
            title: "Topgrade".to_string(),
            description: "Upgrade system packages using ~/.config/topgrade.toml".to_string(),
            mode: ScriptMode::Interactive,
            path: PathBuf::from("/home/user/.config/fletch/scripts/topgrade.sh"),
            needs_arg: false,
            timeout_secs: 600,
        };
        let mut frec = FrecencyStore::default();
        for _ in 0..50 {
            frec.record("script:topgrade.sh");
        }

        let for_strem = rank_results(
            "strem",
            SearchFilter::All,
            &[stremio.clone()],
            &[],
            &[],
            std::slice::from_ref(&topgrade),
            &[],
            &[],
            &frec,
            0,
            10,
        );
        assert_eq!(for_strem[0].item.title(), "Stremio");

        let for_top = rank_results(
            "top",
            SearchFilter::All,
            &[stremio],
            &[],
            &[],
            &[topgrade],
            &[],
            &[],
            &frec,
            0,
            10,
        );
        assert_eq!(for_top[0].item.title(), "Topgrade");
    }
}
