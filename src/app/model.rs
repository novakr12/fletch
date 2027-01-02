use fletch_core::apps::AppEntry;
use fletch_core::config::Snippet;
use fletch_core::files::FileEntry;
use fletch_core::frecency::FrecencyStore;
use fletch_core::fuzzy;
use fletch_core::scripts::{ScriptCommand, ScriptMode, default_timeout_secs};
use fletch_core::system::{SystemActionKind, SystemCommand};
use fletch_core::windows::WindowEntry;
use std::path::PathBuf;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteMode {
    Search,
    Clipboard,
    Settings,
    AddScript(ScriptDraft),
    ScriptArg {
        script: ScriptCommand,
        input: String,
    },
}

impl PaletteMode {
    pub fn has_draft(&self) -> bool {
        matches!(self, Self::AddScript(_) | Self::ScriptArg { .. })
    }

    pub fn next_mode(&self, target: Option<Self>) -> Option<Self> {
        target.filter(|mode| *mode != Self::Search || !self.has_draft())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptDraft {
    pub editing_path: Option<PathBuf>,
    pub title: String,
    pub description: String,
    pub command: String,
    /// Original body loaded when opening Edit, used to detect external changes.
    pub original_command: Option<String>,
    pub is_multiline: bool,
    pub mode: ScriptMode,
    pub timeout_secs: u64,
    pub needs_arg: bool,
}

impl Default for ScriptDraft {
    fn default() -> Self {
        Self {
            editing_path: None,
            title: String::new(),
            description: String::new(),
            command: String::new(),
            original_command: None,
            is_multiline: false,
            mode: ScriptMode::Full,
            timeout_secs: 30,
            needs_arg: false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum DraftEdit {
    Title(String),
    Description(String),
    Command(String),
    Mode(ScriptMode),
    Timeout(u64),
    ToggleArg,
}

impl ScriptDraft {
    pub fn apply(&mut self, edit: DraftEdit) {
        match edit {
            DraftEdit::Title(value) => self.title = value,
            DraftEdit::Description(value) => self.description = value,
            DraftEdit::Command(value) => self.command = value,
            DraftEdit::Mode(value) => {
                if self.timeout_secs == default_timeout_secs(self.mode) {
                    self.timeout_secs = default_timeout_secs(value);
                }
                self.mode = value;
            }
            DraftEdit::Timeout(value) => self.timeout_secs = value,
            DraftEdit::ToggleArg => self.needs_arg = !self.needs_arg,
        }
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClipboardFilter {
    #[default]
    All,
    Text,
    Images,
    Pinned,
}

impl ClipboardFilter {
    pub const ALL: [ClipboardFilter; 4] = [
        ClipboardFilter::All,
        ClipboardFilter::Text,
        ClipboardFilter::Images,
        ClipboardFilter::Pinned,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Text => "Text",
            Self::Images => "Images",
            Self::Pinned => "Pinned",
        }
    }

    pub fn matches(self, item: &fletch_core::clipboard::ClipboardItem) -> bool {
        match self {
            Self::All => true,
            Self::Text => item.kind == fletch_core::clipboard::ClipboardKind::Text,
            Self::Images => item.kind == fletch_core::clipboard::ClipboardKind::Image,
            Self::Pinned => item.pinned,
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
    Emoji {
        glyph: String,
        label: String,
        keywords: String,
    },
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
            Self::Emoji { .. } => "Emoji",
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
            Self::Emoji { label, .. } => label,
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
            Self::Emoji { keywords, .. } => keywords.clone(),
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
            Self::Emoji { glyph, .. } => Some(format!("emoji:{glyph}")),
            Self::Window(_) | Self::OpenMode { .. } => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct RankedItem {
    pub item: SearchItem,
    pub indices: Vec<usize>,
}

/// Detect quick prefix shortcuts (`w `, `f `, `s `).
pub fn parse_prefixed_query(raw: &str, active: SearchFilter) -> (SearchFilter, &str) {
    if let Some(rest) = raw.strip_prefix("w ") {
        (SearchFilter::Windows, rest)
    } else if let Some(rest) = raw.strip_prefix("f ") {
        (SearchFilter::Files, rest)
    } else if let Some(rest) = raw.strip_prefix("s ") {
        (SearchFilter::Scripts, rest)
    } else {
        (active, raw)
    }
}

fn cmp_ascii_or_unicode_ci(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        for (ba, bb) in a.bytes().zip(b.bytes()) {
            let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        a.len().cmp(&b.len())
    } else {
        a.chars()
            .flat_map(char::to_lowercase)
            .cmp(b.chars().flat_map(char::to_lowercase))
    }
}

enum CandidateRef<'a> {
    App(usize, &'a str),
    Window(usize, &'a str),
    OpenMode(PaletteMode, &'static str, &'static str),
    System(usize, &'a str),
    Snippet(usize, &'a str),
    Script(usize, &'a str),
    File(usize, &'a str),
}

impl CandidateRef<'_> {
    fn title(&self) -> &str {
        match self {
            Self::App(_, t)
            | Self::Window(_, t)
            | Self::OpenMode(_, t, _)
            | Self::System(_, t)
            | Self::Snippet(_, t)
            | Self::Script(_, t)
            | Self::File(_, t) => t,
        }
    }
}

struct ScoredCandidate<'a> {
    cref: CandidateRef<'a>,
    score: f64,
    indices: Vec<usize>,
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
    if let Some(rest) = raw_query.trim().strip_prefix(':') {
        return fletch_core::emoji::search_emojis(rest, max_results)
            .into_iter()
            .map(|e| RankedItem {
                item: SearchItem::Emoji {
                    glyph: e.glyph.to_owned(),
                    label: format!("{}  {}", e.glyph, e.name),
                    keywords: e.keywords.to_owned(),
                },
                indices: Vec::new(),
            })
            .collect();
    }
    let (filter, query) = parse_prefixed_query(raw_query, active_filter);
    let q = query.trim();
    let prepared = fuzzy::PreparedQuery::new(q);
    let query_empty = prepared.is_empty();
    let frec_empty = frecency.is_empty();
    let mut candidates: Vec<ScoredCandidate<'_>> = Vec::new();

    if matches!(filter, SearchFilter::All | SearchFilter::Apps) {
        let boost = if query_empty { 10.0 } else { 14.0 };
        for (idx, app) in apps.iter().enumerate() {
            let kw: Vec<&str> = app.keywords.iter().map(String::as_str).collect();
            if let Some(m) = prepared.score_fields(&app.name, &app.comment, &kw) {
                let frec = if frec_empty {
                    0.0
                } else {
                    frecency.score(&format!("app:{}", app.id))
                };
                candidates.push(ScoredCandidate {
                    cref: CandidateRef::App(idx, &app.name),
                    score: m.score as f64
                        + frecency_bonus(frec, query_empty, !m.indices.is_empty(), 16.0)
                        + boost,
                    indices: m.indices,
                });
            }
        }
    }

    if matches!(filter, SearchFilter::All | SearchFilter::Windows) {
        let boost = if filter == SearchFilter::Windows {
            20.0
        } else {
            6.0
        };
        for (idx, win) in windows.iter().enumerate() {
            if let Some(m) = prepared.score_fields(&win.title, &win.app_class, &[]) {
                candidates.push(ScoredCandidate {
                    cref: CandidateRef::Window(idx, &win.title),
                    score: m.score as f64 + boost,
                    indices: m.indices,
                });
            }
        }
    }

    let cb_subtitle = if filter == SearchFilter::All {
        if clipboard_count == 1 {
            "1 saved item  ·  Alt+V to jump anytime".to_string()
        } else {
            format!("{clipboard_count} saved items  ·  Alt+V to jump anytime")
        }
    } else {
        String::new()
    };

    if filter == SearchFilter::All {
        let mode_entries: [(&'static str, &str, &[&str], PaletteMode, f64); 2] = [
            (
                "Clipboard History",
                cb_subtitle.as_str(),
                &["clipboard", "paste", "history", "cb"],
                PaletteMode::Clipboard,
                if query_empty { 11.0 } else { 8.5 },
            ),
            (
                "Settings",
                "Configure theme, accent, behavior & reload index",
                &["settings", "preferences", "config", "theme"],
                PaletteMode::Settings,
                if query_empty { 2.0 } else { 8.0 },
            ),
        ];
        for (title, subtitle, keywords, target, boost) in mode_entries {
            if let Some(m) = prepared.score_fields(title, subtitle, keywords) {
                let owned_sub = if target == PaletteMode::Clipboard {
                    ""
                } else {
                    "Configure theme, accent, behavior & reload index"
                };
                candidates.push(ScoredCandidate {
                    cref: CandidateRef::OpenMode(target, title, owned_sub),
                    score: m.score as f64 + boost,
                    indices: m.indices,
                });
            }
        }

        let sys_boost = if query_empty { 4.0 } else { 10.0 };
        for (idx, cmd) in system_commands.iter().enumerate() {
            let kw: Vec<&str> = cmd.keywords.iter().map(String::as_str).collect();
            if let Some(m) = prepared.score_fields(&cmd.name, &cmd.subtitle, &kw) {
                let frec = if frec_empty {
                    0.0
                } else {
                    frecency.score(&cmd.id)
                };
                candidates.push(ScoredCandidate {
                    cref: CandidateRef::System(idx, &cmd.name),
                    score: m.score as f64
                        + frecency_bonus(frec, query_empty, !m.indices.is_empty(), 16.0)
                        + sys_boost,
                    indices: m.indices,
                });
            }
        }

        let snip_boost = if query_empty { 1.0 } else { 9.0 };
        for (idx, snip) in snippets.iter().enumerate() {
            if let Some(m) = prepared.score_fields(&snip.name, &snip.trigger, &[&snip.content]) {
                let frec = if frec_empty {
                    0.0
                } else {
                    frecency.score(&format!("snip:{}", snip.trigger))
                };
                candidates.push(ScoredCandidate {
                    cref: CandidateRef::Snippet(idx, &snip.name),
                    score: m.score as f64
                        + frecency_bonus(frec, query_empty, !m.indices.is_empty(), 14.0)
                        + snip_boost,
                    indices: m.indices,
                });
            }
        }
    }

    if matches!(filter, SearchFilter::All | SearchFilter::Scripts) {
        let boost = if filter == SearchFilter::Scripts {
            18.0
        } else {
            8.0
        };
        for (idx, script) in scripts.iter().enumerate() {
            if let Some(m) = prepared.score_fields(&script.title, &script.description, &[]) {
                let frec = if frec_empty {
                    0.0
                } else {
                    frecency.score(&script.id)
                };
                candidates.push(ScoredCandidate {
                    cref: CandidateRef::Script(idx, &script.title),
                    score: m.score as f64
                        + frecency_bonus(frec, query_empty, !m.indices.is_empty(), 16.0)
                        + boost,
                    indices: m.indices,
                });
            }
        }
    }

    let include_files =
        filter == SearchFilter::Files || (filter == SearchFilter::All && q.len() >= 2);
    if include_files {
        let boost = if filter == SearchFilter::Files {
            16.0
        } else {
            -4.0
        };
        for (idx, file) in files.iter().enumerate() {
            if let Some(m) = prepared.score_fields(&file.name, &file.parent_display, &[]) {
                let frec = if frec_empty {
                    0.0
                } else {
                    frecency.score(&format!("file:{}", file.path.display()))
                };
                candidates.push(ScoredCandidate {
                    cref: CandidateRef::File(idx, &file.name),
                    score: m.score as f64
                        + frecency_bonus(frec, query_empty, !m.indices.is_empty(), 12.0)
                        + boost,
                    indices: m.indices,
                });
            }
        }
    }

    let cmp = |a: &ScoredCandidate<'_>, b: &ScoredCandidate<'_>| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| cmp_ascii_or_unicode_ci(a.cref.title(), b.cref.title()))
    };
    if candidates.len() > max_results {
        candidates.select_nth_unstable_by(max_results, cmp);
        candidates.truncate(max_results);
    }
    candidates.sort_by(cmp);

    candidates
        .into_iter()
        .map(|c| {
            let item = match c.cref {
                CandidateRef::App(i, _) => SearchItem::App(apps[i].clone()),
                CandidateRef::Window(i, _) => SearchItem::Window(windows[i].clone()),
                CandidateRef::OpenMode(target, title, static_sub) => SearchItem::OpenMode {
                    title: title.to_string(),
                    subtitle: if target == PaletteMode::Clipboard {
                        cb_subtitle.clone()
                    } else {
                        static_sub.to_string()
                    },
                    target,
                },
                CandidateRef::System(i, _) => SearchItem::System(system_commands[i].clone()),
                CandidateRef::Snippet(i, _) => SearchItem::Snippet(snippets[i].clone()),
                CandidateRef::Script(i, _) => SearchItem::Script(scripts[i].clone()),
                CandidateRef::File(i, _) => SearchItem::File(files[i].clone()),
            };
            RankedItem {
                item,
                indices: c.indices,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Confirm {
    DeleteScript(PathBuf),
    System(SystemActionKind),
    ClearUnpinned,
}

pub(super) fn confirmed(
    pending: &mut Option<(Confirm, Instant)>,
    action: Confirm,
    now: Instant,
) -> bool {
    let confirmed = pending.take().is_some_and(|(asked, at)| {
        asked == action && now.duration_since(at).as_secs() < super::TOAST_TTL_SECS
    });
    if !confirmed {
        *pending = Some((action, now));
    }
    confirmed
}

pub(super) fn is_file_name_query(
    raw_query: &str,
    active_filter: SearchFilter,
    results: &[RankedItem],
) -> bool {
    let (filter, query) = parse_prefixed_query(raw_query, active_filter);
    let name = query.trim().to_lowercase();
    let has_scheme = name.starts_with("http://") || name.starts_with("https://");
    !has_scheme
        && (filter == SearchFilter::Files
            || results.iter().any(|ranked| {
                matches!(&ranked.item, SearchItem::File(file) if file.name.to_lowercase() == name)
            }))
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
            working_dir: None,
            desktop_path: PathBuf::from(format!("/usr/share/applications/{id}")),
        }
    }

    #[test]
    fn prefix_filters_switch_scope() {
        assert_eq!(
            parse_prefixed_query("w code", SearchFilter::All),
            (SearchFilter::Windows, "code")
        );
        assert_eq!(
            parse_prefixed_query("f notes", SearchFilter::All),
            (SearchFilter::Files, "notes")
        );
        assert_eq!(
            parse_prefixed_query("s greet", SearchFilter::All),
            (SearchFilter::Scripts, "greet")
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

    #[test]
    fn script_draft_edits_only_touch_their_field() {
        let mut draft = ScriptDraft::default();
        assert_eq!(draft.timeout_secs, 30);
        assert_eq!(draft.mode, ScriptMode::Full);

        draft.apply(DraftEdit::Title("Update".into()));
        draft.apply(DraftEdit::Command("topgrade".into()));
        draft.apply(DraftEdit::Mode(ScriptMode::Silent));
        draft.apply(DraftEdit::Timeout(120));
        draft.apply(DraftEdit::ToggleArg);
        assert_eq!(
            draft,
            ScriptDraft {
                title: "Update".into(),
                command: "topgrade".into(),
                mode: ScriptMode::Silent,
                timeout_secs: 120,
                needs_arg: true,
                ..ScriptDraft::default()
            }
        );

        draft.apply(DraftEdit::ToggleArg);
        assert!(!draft.needs_arg);
    }

    #[test]
    fn script_draft_timeout_follows_the_mode_until_changed() {
        let mut draft = ScriptDraft::default();
        draft.apply(DraftEdit::Mode(ScriptMode::Interactive));
        assert_eq!(draft.timeout_secs, 0);
        draft.apply(DraftEdit::Mode(ScriptMode::Silent));
        assert_eq!(draft.timeout_secs, 30);

        draft.apply(DraftEdit::Timeout(120));
        draft.apply(DraftEdit::Mode(ScriptMode::Interactive));
        assert_eq!(draft.timeout_secs, 120);

        let mut custom = ScriptDraft {
            mode: ScriptMode::Interactive,
            ..ScriptDraft::default()
        };
        custom.apply(DraftEdit::Title("x".into()));
        assert_eq!(custom.timeout_secs, 30);
    }

    #[test]
    fn opening_search_keeps_a_half_written_form() {
        let form = PaletteMode::AddScript(ScriptDraft::default());
        assert!(form.has_draft());
        assert_eq!(form.next_mode(Some(PaletteMode::Search)), None);
        assert_eq!(
            form.next_mode(Some(PaletteMode::Clipboard)),
            Some(PaletteMode::Clipboard)
        );
        assert_eq!(
            PaletteMode::Settings.next_mode(Some(PaletteMode::Search)),
            Some(PaletteMode::Search)
        );
    }

    #[test]
    fn deleting_a_script_needs_a_second_press_on_the_same_script() {
        let one = || Confirm::DeleteScript(PathBuf::from("one.sh"));
        let two = || Confirm::DeleteScript(PathBuf::from("two.sh"));
        let start = Instant::now();
        let later = start + std::time::Duration::from_secs(10);
        let mut pending = None;

        assert!(!confirmed(&mut pending, one(), start));
        assert!(!confirmed(&mut pending, two(), start));
        assert!(confirmed(&mut pending, two(), start));
        assert!(!confirmed(&mut pending, two(), start));
        assert!(!confirmed(&mut pending, two(), later));
    }

    #[test]
    fn a_matching_file_name_wins_over_a_direct_url() {
        let results = vec![RankedItem {
            item: SearchItem::File(FileEntry {
                name: "Report.pdf".into(),
                parent_display: "~".into(),
                is_dir: false,
                path: PathBuf::from("/home/user/Report.pdf"),
            }),
            indices: Vec::new(),
        }];

        assert!(is_file_name_query(
            "report.pdf",
            SearchFilter::All,
            &results
        ));
        assert!(!is_file_name_query(
            "rust-lang.org",
            SearchFilter::All,
            &results
        ));
        assert!(is_file_name_query(
            "rust-lang.org",
            SearchFilter::Files,
            &[]
        ));
        assert!(!is_file_name_query(
            "https://report.pdf",
            SearchFilter::Files,
            &results
        ));
        assert!(!is_file_name_query("report.pdf", SearchFilter::All, &[]));
    }
}
