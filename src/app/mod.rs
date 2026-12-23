mod actions;
pub mod model;
mod scroll;
mod view;

use crate::icons::{self, IconCache};
use crate::keybinds::{self, KeyChord, KeybindTarget, ParsedKeybinds, RecordOutcome};
use crate::theme::{self, Palette};
use crate::tray::TrayEvent;
use actions::blocking_action;
use fletch_core::apps::{self, AppEntry, AppsFingerprint};
use fletch_core::bangs::{self, BangMatch};
use fletch_core::calc::{self, InstantResult};
use fletch_core::clipboard::{self, ClipboardHistory, ClipboardKind, PolledClipboard};
use fletch_core::config::{Config, Keybinds, ThemeMode};
use fletch_core::files::{self, FileEntry};
use fletch_core::frecency::FrecencyStore;
use fletch_core::ipc::{self, IpcCommand};
use fletch_core::scripts::{self, ScriptCommand, ScriptEvent, ScriptMode, TerminalBuffer};
use fletch_core::system::{self, MediaInfo, SystemCommand};
use fletch_core::windows::{self, WindowEntry};
use iced::futures::channel::mpsc as futures_mpsc;
use iced::futures::{SinkExt, Stream};
use iced::keyboard::{self, Key, key::Named};
use iced::time::{self, Duration};
use iced::widget::{
    Id, image, operation,
    scrollable::{AbsoluteOffset, RelativeOffset},
};
use iced::{Element, Subscription, Task, Theme, stream, window};
use model::{PaletteMode, RankedItem, SearchFilter, SearchItem, rank_results};
use scroll::{reconcile_results_scrolled, reconcile_script_log_scrolled};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use tokio::sync::mpsc::{self, UnboundedReceiver};

pub const PALETTE_WIDTH: f32 = 760.0;
pub const PALETTE_HEIGHT: f32 = 510.0;
pub(super) const ROW_HEIGHT: f32 = 54.0;
pub(super) const ROW_GAP: f32 = 4.0;
pub(super) const ROW_PITCH: f32 = ROW_HEIGHT + ROW_GAP;
pub(super) const CLIP_ROW_HEIGHT: f32 = 52.0;
pub(super) const CLIP_ROW_PITCH: f32 = CLIP_ROW_HEIGHT + ROW_GAP;
pub(super) const SEARCH_LIST_PAD_Y: f32 = 4.0;
pub(super) const CLIP_LIST_PAD_Y: f32 = 2.0;
const BLUR_GRACE_MS: u128 = 350;
const TOAST_TTL_SECS: u64 = 3;
const LOG_LINE_SCROLL: f32 = 45.0;
const LOG_PAGE_SCROLL: f32 = 300.0;
pub(super) const MAX_CACHED_ICONS: usize = 128;
pub(super) const MAX_CACHED_CLIP_THUMBS: usize = 48;
pub(super) const MAX_SCRIPT_LOG_LINES: usize = 500;

pub struct ScriptRunState {
    pub run_id: u64,
    pub title: String,
    pub terminal: TerminalBuffer,
    pub running: bool,
    pub interactive: bool,
    pub input: String,
    pub mask_input: bool,
    pub stdin: Option<mpsc::UnboundedSender<Vec<u8>>>,
    pub success: Option<bool>,
    pub error: Option<String>,
    pub cancel: Option<tokio::sync::oneshot::Sender<()>>,
    pub follow_output: bool,
    pub has_unseen_output: bool,
    pub log_offset_y: f32,
    pub log_max_scroll: f32,
    pub log_snap_pending: bool,
    pub expanded: bool,
}

impl ScriptRunState {
    pub fn format_full_output(&self) -> String {
        let mut out = self.terminal.join_lines();
        if let Some(err) = &self.error {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push('[');
            out.push_str(err);
            out.push(']');
        }
        out
    }
}

#[derive(Debug, Clone)]
pub enum ExternalEvent {
    Ipc(IpcCommand),
    Tray(TrayEvent),
    Script(u64, ScriptEvent),
    Shutdown,
}

static EXTERNAL_RX: OnceLock<Mutex<Option<UnboundedReceiver<ExternalEvent>>>> = OnceLock::new();

fn store_external_rx(rx: UnboundedReceiver<ExternalEvent>) {
    let slot = EXTERNAL_RX.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(rx);
    }
}

fn external_subscription() -> Subscription<Message> {
    Subscription::run(build_external_stream)
}

fn build_external_stream() -> impl Stream<Item = Message> + use<> {
    stream::channel(
        32,
        move |mut tx: futures_mpsc::Sender<Message>| async move {
            let rx = EXTERNAL_RX
                .get()
                .and_then(|slot| slot.lock().ok().and_then(|mut g| g.take()));
            let Some(mut rx) = rx else {
                return;
            };
            while let Some(ev) = rx.recv().await {
                let _ = tx.send(Message::External(ev)).await;
            }
        },
    )
}

fn build_clipboard_stream() -> impl Stream<Item = Message> + use<> {
    stream::channel(4, move |mut tx: futures_mpsc::Sender<Message>| async move {
        #[cfg(target_os = "linux")]
        if let Some(mut child) = clipboard::spawn_wayland_watcher()
            && let Some(stdout) = child.stdout.take()
        {
            use tokio::io::{AsyncBufReadExt, BufReader};
            let mut changes = BufReader::new(stdout).lines();
            while let Ok(Some(_)) = changes.next_line().await {
                if tx.send(Message::ClipboardPollTick).await.is_err() {
                    return;
                }
            }
        }
        let mut interval = tokio::time::interval(Duration::from_millis(1_200));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            if tx.send(Message::ClipboardPollTick).await.is_err() {
                return;
            }
        }
    })
}

fn contains_ci(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    haystack.to_lowercase().contains(needle_lower)
}

#[derive(Debug, Clone)]
pub enum Message {
    External(ExternalEvent),
    WindowOpened(window::Id),
    WindowClosed(window::Id),
    WindowUnfocused(window::Id),
    CloseRequested(window::Id),
    SystemThemeChanged(iced::theme::Mode),
    KeyPressed(keyboard::Event),
    QueryChanged(String),
    FilterSelected(SearchFilter),
    ModeSelected(PaletteMode),
    ActivateInstant,
    ActivateResult(usize),
    ScriptRowHovered(usize),
    ScriptRowUnhovered(usize),
    RevealFile(PathBuf),
    ClipboardFocus(usize),
    ClipboardSelect(String),
    ClipboardTogglePin(String),
    ClipboardDelete(String),
    ClipboardClearUnpinned,
    ResultsScrolled {
        offset_y: f32,
        viewport_h: f32,
    },
    ScriptLogScrolled {
        offset_y: f32,
        viewport_h: f32,
        content_h: f32,
    },
    FollowScriptOutput,
    ToggleScriptLogSize,
    ScriptArgChanged(String),
    ScriptArgSubmit,
    OpenAddScript,
    OpenEditScript(ScriptCommand),
    OpenScriptFile(PathBuf),
    AddScriptTitleChanged(String),
    AddScriptDescChanged(String),
    AddScriptCommandChanged(String),
    AddScriptModeChanged(ScriptMode),
    AddScriptTimeoutChanged(u64),
    AddScriptToggleArg,
    SaveNewScript,
    ScriptSaved {
        title: String,
        updated: bool,
        result: Result<PathBuf, String>,
    },
    OpenScriptsFolder,
    DeleteScript(PathBuf, String),
    ScriptDeleted {
        title: String,
        result: Result<(), String>,
    },
    CopyScriptOutput,
    #[cfg(not(target_os = "windows"))]
    CopyCommand(String, String),
    StartRecordKeybind(KeybindTarget),
    ResetKeybinds,
    SetThemeMode(ThemeMode),
    SetAccentHex(String),
    ToggleCloseOnBlur,
    ToggleStartInTray,
    ReloadIndex,
    AppsLoaded(AppsFingerprint, Vec<AppEntry>),
    AppsRefreshed(Option<(AppsFingerprint, Vec<AppEntry>)>),
    WindowsLoaded(Vec<WindowEntry>),
    FilesLoaded(Vec<FileEntry>),
    ScriptsLoaded(Vec<ScriptCommand>),
    MediaLoaded(Option<MediaInfo>),
    IconsLoaded(Vec<icons::LoadedIcon>),
    ClipboardThumbsLoaded(Vec<icons::LoadedIcon>),
    ClipboardPreviewLoaded {
        id: String,
        data: Option<icons::RgbaImage>,
    },
    ClipboardPollTick,
    ClipboardPolled(PolledClipboard),
    StopRunningScript,
    CloseScriptRun,
    ScriptStdinChanged(String),
    ScriptStdinSubmit,
    ScriptStdinToggleMask,
    SilentScriptFinished {
        title: String,
        result: Result<fletch_core::scripts::ScriptOutput, String>,
    },
    ActionCompleted(Result<Option<String>, String>),
    AnimationFrame(Instant),
    ToastTick,
    Back,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub is_error: bool,
    pub expires_at: Instant,
}

pub struct App {
    pub(super) config: Config,
    pub(super) parsed_keybinds: ParsedKeybinds,
    pub(super) recording_keybind: Option<KeybindTarget>,
    ipc_tx: mpsc::UnboundedSender<IpcCommand>,
    pub(super) frecency: FrecencyStore,
    pub(super) clipboard: ClipboardHistory,
    pub(super) apps: Vec<AppEntry>,
    pub(super) apps_fingerprint: AppsFingerprint,
    pub(super) apps_refresh_busy: bool,
    pub(super) windows: Vec<WindowEntry>,
    pub(super) files: Vec<FileEntry>,
    pub(super) scripts: Vec<ScriptCommand>,
    pub(super) system_commands: Vec<SystemCommand>,
    pub(super) media_info: Option<MediaInfo>,
    pub(super) icon_cache: IconCache,
    pub(super) clip_thumbs: IconCache,
    pub(super) clip_preview: Option<(String, image::Handle)>,
    pub(super) clip_preview_pending: Option<String>,
    pub(super) cached_clipboard_indices: Vec<usize>,
    cached_theme: Theme,
    cached_palette: Palette,
    pub(super) query: String,
    pub(super) selected_index: usize,
    pub(super) mode: PaletteMode,
    pub(super) filter: SearchFilter,
    pub(super) cached_results: Vec<RankedItem>,
    pub(super) instant_result: Option<InstantResult>,
    pub(super) bang_match: Option<BangMatch>,
    pub(super) direct_url: Option<String>,
    pub(super) window_id: Option<window::Id>,
    pub(super) opened_at: Option<Instant>,
    pub(super) toast: Option<Toast>,
    pub(super) loading_files: bool,
    pub(super) clipboard_poll_busy: bool,
    clipboard_poll_again: bool,
    pub(super) system_dark: bool,
    pub(super) search_input_id: Id,
    pub(super) script_arg_input_id: Id,
    pub(super) add_script_title_id: Id,
    pub(super) results_scroll_id: Id,
    pub(super) script_log_scroll_id: Id,
    pub(super) script_stdin_id: Id,
    pub(super) script_run: Option<ScriptRunState>,
    pub(super) script_run_seq: u64,
    pub(super) ext_tx: mpsc::UnboundedSender<ExternalEvent>,
    pub(super) selection_y: f32,
    pub(super) selection_target_y: f32,
    pub(super) scroll_y: f32,
    pub(super) scroll_target_y: f32,
    pub(super) programmatic_scroll: Option<(f32, f32)>,
    pub(super) results_viewport_h: Option<f32>,
    pub(super) last_frame: Option<Instant>,
    pub(super) last_polled_clip_id: Option<String>,
    pub(super) hovered_script_row: Option<usize>,
}

impl App {
    pub fn boot(start_hidden: bool, initial_mode: PaletteMode) -> (Self, Task<Message>) {
        let config = Config::load();
        let parsed_keybinds = ParsedKeybinds::from_config(&config);
        let frecency = FrecencyStore::load();
        let clipboard = ClipboardHistory::load();
        let system_commands = system::builtin_system_commands(None);
        let system_dark = true;
        let (cached_theme, cached_palette) =
            theme::resolve_theme(config.theme, system_dark, &config.accent_hex);

        let (ext_tx, ext_rx) = mpsc::unbounded_channel::<ExternalEvent>();
        store_external_rx(ext_rx);

        // Wire IPC server (Unix socket on Linux, loopback TCP on Windows).
        let (ipc_tx, mut ipc_rx) = mpsc::unbounded_channel::<IpcCommand>();
        let ext_for_ipc = ext_tx.clone();
        tokio::spawn(async move {
            while let Some(cmd) = ipc_rx.recv().await {
                let _ = ext_for_ipc.send(ExternalEvent::Ipc(cmd));
            }
        });
        let ipc_tx_server = ipc_tx.clone();
        let ext_for_server_err = ext_tx.clone();
        #[cfg(target_os = "linux")]
        tokio::spawn(async move {
            if let Err(err) = ipc::serve(ipc::socket_path(), ipc_tx_server).await
                && err.kind() == std::io::ErrorKind::AddrInUse
            {
                let _ = ext_for_server_err.send(ExternalEvent::Shutdown);
            }
        });
        #[cfg(target_os = "windows")]
        tokio::spawn(async move {
            if let Err(err) = ipc::serve(ipc::port_file_path(), ipc_tx_server).await
                && err.kind() == std::io::ErrorKind::AddrInUse
            {
                let _ = ext_for_server_err.send(ExternalEvent::Shutdown);
            }
        });

        // Wire Windows global hotkeys (no-op on Linux where compositors bind `fletch --toggle`).
        crate::hotkey::start(&config.hotkey, &config.clipboard_hotkey, ipc_tx.clone());

        // Wire system tray icon.
        let ext_tx_for_app = ext_tx.clone();
        if config.show_tray_icon {
            let (tray_tx, mut tray_rx) = mpsc::unbounded_channel::<TrayEvent>();
            crate::tray::start(tray_tx);
            let ext_for_tray = ext_tx;
            tokio::spawn(async move {
                while let Some(ev) = tray_rx.recv().await {
                    let _ = ext_for_tray.send(ExternalEvent::Tray(ev));
                }
            });
        }

        let mut app = Self {
            config,
            parsed_keybinds,
            recording_keybind: None,
            ipc_tx,
            frecency,
            clipboard,
            apps: Vec::new(),
            apps_fingerprint: AppsFingerprint::default(),
            apps_refresh_busy: false,
            windows: Vec::new(),
            files: Vec::new(),
            scripts: Vec::new(),
            system_commands,
            media_info: None,
            icon_cache: IconCache::default(),
            clip_thumbs: IconCache::default(),
            clip_preview: None,
            clip_preview_pending: None,
            cached_clipboard_indices: Vec::new(),
            cached_theme,
            cached_palette,
            query: String::new(),
            selected_index: 0,
            mode: PaletteMode::Search,
            filter: SearchFilter::All,
            cached_results: Vec::new(),
            instant_result: None,
            bang_match: None,
            direct_url: None,
            window_id: None,
            opened_at: None,
            toast: None,
            loading_files: true,
            clipboard_poll_busy: false,
            clipboard_poll_again: false,
            system_dark,
            search_input_id: Id::new("fletch-search-input"),
            script_arg_input_id: Id::new("fletch-script-arg-input"),
            add_script_title_id: Id::new("fletch-add-script-title"),
            results_scroll_id: Id::new("fletch-results-scroll"),
            script_log_scroll_id: Id::new("fletch-script-log-scroll"),
            script_stdin_id: Id::new("fletch-script-stdin"),
            script_run: None,
            script_run_seq: 0,
            ext_tx: ext_tx_for_app,
            selection_y: 0.0,
            selection_target_y: 0.0,
            scroll_y: 0.0,
            scroll_target_y: 0.0,
            programmatic_scroll: None,
            results_viewport_h: None,
            last_frame: None,
            last_polled_clip_id: None,
            hovered_script_row: None,
        };
        app.recompute_clipboard_filter();

        let mut tasks = app.reload_all_tasks();
        if !start_hidden {
            tasks.push(app.show_window(Some(initial_mode)));
        }

        (app, Task::batch(tasks))
    }

    pub fn title(&self, _id: window::Id) -> String {
        "Fletch".to_string()
    }

    pub fn theme(&self, _id: window::Id) -> Theme {
        self.cached_theme.clone()
    }

    pub(super) fn palette(&self) -> Palette {
        self.cached_palette
    }

    fn refresh_theme(&mut self) {
        let (theme, palette) =
            theme::resolve_theme(self.config.theme, self.system_dark, &self.config.accent_hex);
        self.cached_theme = theme;
        self.cached_palette = palette;
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            external_subscription(),
            Subscription::run(build_clipboard_stream),
            window::close_requests().map(Message::CloseRequested),
            window::close_events().map(Message::WindowClosed),
            iced::system::theme_changes().map(Message::SystemThemeChanged),
            iced::event::listen_with(|event, status, _id| {
                if status != iced::event::Status::Ignored {
                    return None;
                }
                match event {
                    iced::Event::Keyboard(ev @ keyboard::Event::KeyPressed { .. }) => {
                        Some(Message::KeyPressed(ev))
                    }
                    _ => None,
                }
            }),
            window::events().filter_map(|(id, ev)| match ev {
                window::Event::Unfocused => Some(Message::WindowUnfocused(id)),
                _ => None,
            }),
        ];
        if self.toast.is_some() {
            subs.push(time::every(Duration::from_millis(500)).map(|_| Message::ToastTick));
        }
        if self.is_animating() {
            subs.push(window::frames().map(Message::AnimationFrame));
        }
        Subscription::batch(subs)
    }

    pub(super) fn has_instant_card(&self) -> bool {
        self.instant_result.is_some() || self.bang_match.is_some() || self.direct_url.is_some()
    }

    pub(super) fn recompute_clipboard_filter(&mut self) {
        let q = self.query.trim().to_lowercase();
        self.cached_clipboard_indices.clear();
        for (idx, item) in self.clipboard.items.iter().enumerate() {
            if q.is_empty() || contains_ci(&item.content, &q) || contains_ci(&item.preview, &q) {
                self.cached_clipboard_indices.push(idx);
            }
        }
        let max_idx = self.cached_clipboard_indices.len().saturating_sub(1);
        if self.mode == PaletteMode::Clipboard && self.selected_index > max_idx {
            self.selected_index = max_idx;
        }
    }

    fn total_selectable(&self) -> usize {
        match self.mode {
            PaletteMode::Search => self.cached_results.len() + usize::from(self.has_instant_card()),
            PaletteMode::Clipboard => self.cached_clipboard_indices.len(),
            _ => 0,
        }
    }

    fn recompute_search(&mut self) {
        let trimmed = self.query.trim();
        self.instant_result = calc::evaluate(trimmed);
        self.bang_match = bangs::match_bang(trimmed, &self.config.custom_bangs);
        self.direct_url = if self.bang_match.is_none() && self.instant_result.is_none() {
            bangs::match_direct_url(trimmed)
        } else {
            None
        };
        self.cached_results = rank_results(
            &self.query,
            self.filter,
            &self.apps,
            &self.windows,
            &self.system_commands,
            &self.scripts,
            &self.config.snippets,
            &self.files,
            &self.frecency,
            self.clipboard.items.len(),
            self.config.max_results,
        );
        let max_idx = self.total_selectable().saturating_sub(1);
        if self.mode == PaletteMode::Search && self.selected_index > max_idx {
            self.selected_index = max_idx;
        }
    }

    pub(super) fn switch_mode(&mut self, target: PaletteMode) -> Task<Message> {
        self.mode = target;
        self.recording_keybind = None;
        self.hovered_script_row = None;
        self.query.clear();
        self.selected_index = 0;
        self.reset_scroll_state();

        let media_task = match self.mode {
            PaletteMode::Search => {
                self.recompute_search();
                self.ensure_visible_icons()
            }
            PaletteMode::Clipboard => {
                self.recompute_clipboard_filter();
                Task::batch([
                    self.ensure_clipboard_thumbnails(),
                    self.ensure_clipboard_preview(),
                ])
            }
            _ => Task::none(),
        };

        let snap = self.sync_selection_target(true);
        let focus = match self.mode {
            PaletteMode::ScriptArg { .. } => operation::focus(self.script_arg_input_id.clone()),
            PaletteMode::AddScript { .. } => operation::focus(self.add_script_title_id.clone()),
            PaletteMode::Search | PaletteMode::Clipboard => {
                operation::focus(self.search_input_id.clone())
            }
            PaletteMode::Settings => Task::none(),
        };
        Task::batch([media_task, snap, focus])
    }

    fn window_settings() -> window::Settings {
        window::Settings {
            size: iced::Size::new(PALETTE_WIDTH, PALETTE_HEIGHT),
            resizable: false,
            decorations: false,
            position: window::Position::Centered,
            level: window::Level::AlwaysOnTop,
            exit_on_close_request: false,
            icon: icons::app_window_icon(),
            #[cfg(target_os = "linux")]
            platform_specific: window::settings::PlatformSpecific {
                application_id: "io.github.novakr12.Fletch".to_string(),
                ..Default::default()
            },
            ..window::Settings::default()
        }
    }

    fn show_window(&mut self, target_mode: Option<PaletteMode>) -> Task<Message> {
        if let Some(mode) = target_mode {
            self.mode = mode;
            self.reset_scroll_state();
            if matches!(self.mode, PaletteMode::Search | PaletteMode::Clipboard) {
                self.query.clear();
                self.selected_index = 0;
                if matches!(self.mode, PaletteMode::Search) {
                    self.filter = SearchFilter::All;
                }
            }
        }
        self.opened_at = Some(Instant::now());
        self.recompute_search();
        self.recompute_clipboard_filter();

        let apps_task = if !self.apps_refresh_busy {
            self.apps_refresh_busy = true;
            let last_fp = self.apps_fingerprint.clone();
            Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || apps::discover_apps_if_changed(&last_fp))
                        .await
                        .ok()
                        .flatten()
                },
                Message::AppsRefreshed,
            )
        } else {
            Task::none()
        };

        let refresh_tasks = Task::batch([
            apps_task,
            Task::perform(
                async {
                    tokio::task::spawn_blocking(windows::list_windows)
                        .await
                        .unwrap_or_default()
                },
                Message::WindowsLoaded,
            ),
            Task::perform(system::query_active_media(), Message::MediaLoaded),
            self.ensure_visible_icons(),
            self.ensure_clipboard_thumbnails(),
            self.ensure_clipboard_preview(),
        ]);

        let focus_id = match self.mode {
            PaletteMode::ScriptArg { .. } => self.script_arg_input_id.clone(),
            PaletteMode::AddScript { .. } => self.add_script_title_id.clone(),
            _ => self.search_input_id.clone(),
        };

        let win_task = if let Some(id) = self.window_id {
            Task::batch([window::gain_focus(id), operation::focus(focus_id)])
        } else {
            let (id, opened) = window::open(Self::window_settings());
            self.window_id = Some(id);
            opened.map(Message::WindowOpened)
        };

        let snap_task = self.sync_selection_target(true);
        Task::batch([win_task, refresh_tasks, snap_task])
    }

    pub(super) fn hide_window(&mut self) -> Task<Message> {
        self.opened_at = None;
        self.recording_keybind = None;
        self.hovered_script_row = None;
        self.reset_scroll_state();
        if self.script_run.as_ref().is_some_and(|r| !r.running) {
            self.script_run = None;
        }
        self.clip_preview = None;
        self.clip_preview_pending = None;
        self.icon_cache.trim_if_large(MAX_CACHED_ICONS);
        self.clip_thumbs.trim_if_large(MAX_CACHED_CLIP_THUMBS);
        if let Some(id) = self.window_id.take() {
            window::close(id)
        } else {
            Task::none()
        }
    }

    fn set_toast(&mut self, text: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            is_error,
            expires_at: Instant::now() + std::time::Duration::from_secs(TOAST_TTL_SECS),
        });
    }

    pub(super) fn interactive_script_running(&self) -> bool {
        self.mode == PaletteMode::Search
            && self
                .script_run
                .as_ref()
                .is_some_and(|r| r.running && r.interactive)
    }

    pub(super) fn script_log_expanded(&self) -> bool {
        self.mode == PaletteMode::Search && self.script_run.as_ref().is_some_and(|r| r.expanded)
    }

    fn set_script_log_expanded(&mut self, expanded: bool) -> Task<Message> {
        let Some(run) = self.script_run.as_mut().filter(|r| r.expanded != expanded) else {
            return Task::none();
        };
        run.expanded = expanded;
        let log_id = self.script_log_scroll_id.clone();
        let restore_log = if run.follow_output {
            run.log_snap_pending = true;
            operation::snap_to(log_id, RelativeOffset::END)
        } else {
            operation::scroll_to(
                log_id,
                AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(run.log_offset_y),
                },
            )
        };
        self.reset_scroll_state();
        Task::batch([self.sync_selection_target(true), restore_log])
    }

    fn apply_recorded_keybind(&mut self, target: KeybindTarget, chord: KeyChord) {
        let formatted = chord.format();
        let peers: &[KeybindTarget] = if target.is_global() {
            &KeybindTarget::GLOBAL
        } else {
            &KeybindTarget::IN_APP
        };
        for &peer in peers {
            if peer == target {
                continue;
            }
            let same = if target.is_global() {
                KeyChord::parse(peer.get(&self.config)) == Some(chord)
            } else {
                self.parsed_keybinds.chord_for(peer) == Some(chord)
            };
            if same {
                self.set_toast(
                    format!("{formatted} is already bound to {}", peer.label()),
                    true,
                );
                return;
            }
        }

        target.set(&mut self.config, formatted.clone());
        self.recording_keybind = None;
        self.parsed_keybinds = ParsedKeybinds::from_config(&self.config);
        self.save_config();
        if target.is_global() {
            crate::hotkey::reload(
                &self.config.hotkey,
                &self.config.clipboard_hotkey,
                self.ipc_tx.clone(),
            );
        }
        self.set_toast(format!("Updated {} to {formatted}", target.label()), false);
    }

    fn handle_key(&mut self, event: keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Task::none();
        };

        if let Some(target) = self.recording_keybind {
            match keybinds::record_from_event(&key, modifiers, target.is_global()) {
                RecordOutcome::Cancel => {
                    self.recording_keybind = None;
                }
                RecordOutcome::IgnoreModifier => {}
                RecordOutcome::Invalid(msg) => {
                    self.set_toast(msg, true);
                }
                RecordOutcome::Recorded(chord) => {
                    self.apply_recorded_keybind(target, chord);
                }
            }
            return Task::none();
        }

        if matches!(key, Key::Named(Named::Escape)) {
            return self.update(Message::Back);
        }

        // Do not hijack typing/shortcuts inside AddScript or ScriptArg forms.
        if matches!(
            self.mode,
            PaletteMode::AddScript { .. } | PaletteMode::ScriptArg { .. }
        ) {
            return Task::none();
        }

        // While an interactive script PTY prompt is open, avoid hijacking shortcuts.
        if self.interactive_script_running() {
            return Task::none();
        }

        if self.parsed_keybinds.open_settings.matches(&key, modifiers) {
            return self.switch_mode(PaletteMode::Settings);
        }

        if self
            .parsed_keybinds
            .toggle_clipboard
            .matches(&key, modifiers)
        {
            let target = if self.mode == PaletteMode::Clipboard {
                PaletteMode::Search
            } else {
                PaletteMode::Clipboard
            };
            return self.switch_mode(target);
        }

        if self.mode == PaletteMode::Search
            && self.parsed_keybinds.next_filter.matches(&key, modifiers)
        {
            let shrink = self.set_script_log_expanded(false);
            self.filter = self.filter.next();
            self.selected_index = 0;
            self.hovered_script_row = None;
            self.reset_scroll_state();
            self.recompute_search();
            let snap = self.sync_selection_target(true);
            return Task::batch([shrink, self.ensure_visible_icons(), snap]);
        }

        if self.script_log_expanded() {
            let delta = match key {
                Key::Named(Named::ArrowUp) => -LOG_LINE_SCROLL,
                Key::Named(Named::ArrowDown) => LOG_LINE_SCROLL,
                Key::Named(Named::PageUp) => -LOG_PAGE_SCROLL,
                Key::Named(Named::PageDown) => LOG_PAGE_SCROLL,
                _ => return Task::none(),
            };
            return operation::scroll_by(
                self.script_log_scroll_id.clone(),
                AbsoluteOffset { x: 0.0, y: delta },
            );
        }

        if self.mode == PaletteMode::Search
            && self.parsed_keybinds.edit_script.matches(&key, modifiers)
        {
            let offset = usize::from(self.has_instant_card());
            if self.selected_index >= offset
                && let Some(ranked) = self.cached_results.get(self.selected_index - offset)
                && let SearchItem::Script(script) = &ranked.item
            {
                let script = script.clone();
                return self.update(Message::OpenEditScript(script));
            }
            return Task::none();
        }

        if self.mode == PaletteMode::Search
            && self.parsed_keybinds.delete_script.matches(&key, modifiers)
        {
            let offset = usize::from(self.has_instant_card());
            if self.selected_index >= offset
                && let Some(ranked) = self.cached_results.get(self.selected_index - offset)
                && let SearchItem::Script(script) = &ranked.item
            {
                return self.update(Message::DeleteScript(
                    script.path.clone(),
                    script.title.clone(),
                ));
            }
            return Task::none();
        }

        // Quick-paste items 1..9 in Clipboard mode via Alt+1..Alt+9.
        if self.mode == PaletteMode::Clipboard
            && modifiers.alt()
            && let Key::Character(ref c) = key
            && c.len() == 1
            && let Some(digit) = c.chars().next().and_then(|ch| ch.to_digit(10))
            && (1..=9).contains(&digit)
        {
            let idx = (digit - 1) as usize;
            if let Some(id) = self
                .cached_clipboard_indices
                .get(idx)
                .and_then(|&i| self.clipboard.items.get(i))
                .map(|item| item.id.clone())
            {
                return self.update(Message::ClipboardSelect(id));
            }
        }

        match key {
            Key::Named(Named::ArrowDown) => {
                return self.move_selection(1);
            }
            Key::Named(Named::ArrowUp) => {
                return self.move_selection(-1);
            }
            Key::Character(ref c)
                if modifiers.control() && matches!(c.as_str(), "j" | "J" | "n" | "N") =>
            {
                return self.move_selection(1);
            }
            Key::Character(ref c)
                if modifiers.control() && matches!(c.as_str(), "k" | "K" | "p" | "P") =>
            {
                return self.move_selection(-1);
            }
            Key::Named(Named::Delete)
                if self.mode == PaletteMode::Clipboard
                    && (self.query.is_empty() || modifiers.control()) =>
            {
                if let Some(id) = self
                    .cached_clipboard_indices
                    .get(self.selected_index)
                    .and_then(|&i| self.clipboard.items.get(i))
                    .map(|i| i.id.clone())
                {
                    return self.update(Message::ClipboardDelete(id));
                }
            }
            Key::Named(Named::Enter) => {
                return self.handle_enter(modifiers.control());
            }
            _ => {}
        }

        Task::none()
    }

    fn move_selection(&mut self, delta: isize) -> Task<Message> {
        let total = self.total_selectable();
        if total == 0 {
            self.selected_index = 0;
            return Task::none();
        }
        let next = if delta > 0 {
            (self.selected_index + 1).min(total - 1)
        } else {
            self.selected_index.saturating_sub(1)
        };
        self.selected_index = next;
        let sync = self.sync_selection_target(false);
        if self.mode == PaletteMode::Clipboard {
            Task::batch([sync, self.ensure_clipboard_preview()])
        } else {
            sync
        }
    }

    fn handle_enter(&mut self, ctrl: bool) -> Task<Message> {
        match self.mode {
            PaletteMode::Search => {
                let offset = usize::from(self.has_instant_card());
                if self.has_instant_card() && self.selected_index == 0 {
                    return self.activate_instant();
                }
                let result_idx = self.selected_index.saturating_sub(offset);
                if ctrl
                    && let Some(ranked) = self.cached_results.get(result_idx)
                    && let SearchItem::File(file) = &ranked.item
                {
                    let path = file.path.clone();
                    return self.update(Message::RevealFile(path));
                }
                self.activate_result(result_idx)
            }
            PaletteMode::Clipboard => {
                let Some(id) = self
                    .cached_clipboard_indices
                    .get(self.selected_index)
                    .and_then(|&i| self.clipboard.items.get(i))
                    .map(|item| item.id.clone())
                else {
                    return Task::none();
                };
                if ctrl {
                    self.update(Message::ClipboardTogglePin(id))
                } else {
                    self.update(Message::ClipboardSelect(id))
                }
            }
            PaletteMode::ScriptArg { .. } => self.update(Message::ScriptArgSubmit),
            _ => Task::none(),
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::External(ExternalEvent::Shutdown) => self.quit_app(),
            Message::External(ExternalEvent::Ipc(cmd)) => match cmd {
                IpcCommand::Toggle => {
                    if self.window_id.is_some() {
                        self.hide_window()
                    } else {
                        self.show_window(Some(PaletteMode::Search))
                    }
                }
                IpcCommand::Show => self.show_window(Some(PaletteMode::Search)),
                IpcCommand::Hide => self.hide_window(),
                IpcCommand::Clipboard => {
                    if self.window_id.is_some() && self.mode == PaletteMode::Clipboard {
                        self.hide_window()
                    } else {
                        self.show_window(Some(PaletteMode::Clipboard))
                    }
                }
                IpcCommand::Reload => self.update(Message::ReloadIndex),
                IpcCommand::Quit => self.quit_app(),
                IpcCommand::Ping => Task::none(),
            },
            Message::External(ExternalEvent::Tray(ev)) => match ev {
                TrayEvent::Toggle => {
                    if self.window_id.is_some() {
                        self.hide_window()
                    } else {
                        self.show_window(Some(PaletteMode::Search))
                    }
                }
                TrayEvent::OpenClipboard => self.show_window(Some(PaletteMode::Clipboard)),
                TrayEvent::OpenSettings => self.show_window(Some(PaletteMode::Settings)),
                TrayEvent::ReloadIndex => self.update(Message::ReloadIndex),
                TrayEvent::Quit => self.quit_app(),
            },
            Message::External(ExternalEvent::Script(run_id, ev)) => {
                let mut was_interactive_finish = false;
                {
                    let Some(run) = self.script_run.as_mut().filter(|r| r.run_id == run_id) else {
                        return Task::none();
                    };
                    match ev {
                        ScriptEvent::Output(chunk) => {
                            run.terminal.push_str(&chunk);
                            if run.interactive
                                && run
                                    .terminal
                                    .current_line()
                                    .is_some_and(scripts::looks_like_password_prompt)
                            {
                                run.mask_input = true;
                            }
                            if !run.follow_output {
                                run.has_unseen_output = true;
                            }
                        }
                        ScriptEvent::Finished { success, error } => {
                            was_interactive_finish = run.interactive;
                            let had_error = error.is_some();
                            run.running = false;
                            run.stdin = None;
                            run.mask_input = false;
                            run.success = Some(success);
                            run.error = error;
                            run.cancel = None;
                            if !run.follow_output && had_error {
                                run.has_unseen_output = true;
                            }
                        }
                    }
                }
                if was_interactive_finish {
                    self.reset_scroll_state();
                }
                Task::none()
            }
            Message::WindowOpened(id) => {
                if self.window_id != Some(id) {
                    return Task::none();
                }
                self.opened_at = Some(Instant::now());
                let focus_id = match self.mode {
                    PaletteMode::ScriptArg { .. } => self.script_arg_input_id.clone(),
                    PaletteMode::AddScript { .. } => self.add_script_title_id.clone(),
                    _ => self.search_input_id.clone(),
                };
                let mut tasks = vec![window::gain_focus(id), operation::focus(focus_id)];
                if let Some(run) = self.script_run.as_mut()
                    && run.follow_output
                {
                    run.log_snap_pending = true;
                    tasks.push(operation::snap_to(
                        self.script_log_scroll_id.clone(),
                        RelativeOffset::END,
                    ));
                }
                Task::batch(tasks)
            }
            Message::WindowClosed(id) => {
                if self.window_id == Some(id) {
                    self.window_id = None;
                    self.opened_at = None;
                }
                Task::none()
            }
            Message::WindowUnfocused(id) => {
                if self.config.close_on_blur
                    && self.window_id == Some(id)
                    && self
                        .opened_at
                        .is_some_and(|t| t.elapsed().as_millis() > BLUR_GRACE_MS)
                {
                    return self.hide_window();
                }
                Task::none()
            }
            Message::CloseRequested(id) => {
                if self.window_id == Some(id) {
                    self.hide_window()
                } else {
                    window::close(id)
                }
            }
            Message::SystemThemeChanged(mode) => {
                self.system_dark = matches!(mode, iced::theme::Mode::Dark);
                self.refresh_theme();
                Task::none()
            }
            Message::KeyPressed(ev) => self.handle_key(ev),
            Message::QueryChanged(new_query) => {
                self.hovered_script_row = None;
                if self.mode == PaletteMode::Search
                    && let Some(rest) = new_query.strip_prefix("cb ")
                {
                    self.mode = PaletteMode::Clipboard;
                    self.query = rest.to_string();
                    self.selected_index = 0;
                    self.reset_scroll_state();
                    self.recompute_clipboard_filter();
                    return Task::batch([
                        self.sync_selection_target(true),
                        self.ensure_clipboard_thumbnails(),
                        self.ensure_clipboard_preview(),
                    ]);
                }
                self.query = new_query;
                self.selected_index = 0;
                if self.mode == PaletteMode::Search {
                    let shrink = self.set_script_log_expanded(false);
                    self.reset_scroll_state();
                    self.recompute_search();
                    let snap = self.sync_selection_target(true);
                    return Task::batch([shrink, self.ensure_visible_icons(), snap]);
                }
                self.recompute_clipboard_filter();
                Task::batch([
                    self.sync_selection_target(true),
                    self.ensure_clipboard_thumbnails(),
                    self.ensure_clipboard_preview(),
                ])
            }
            Message::FilterSelected(filter) => {
                self.mode = PaletteMode::Search;
                let shrink = self.set_script_log_expanded(false);
                self.filter = filter;
                self.selected_index = 0;
                self.hovered_script_row = None;
                self.reset_scroll_state();
                self.recompute_search();
                let snap = self.sync_selection_target(true);
                Task::batch([
                    shrink,
                    self.ensure_visible_icons(),
                    snap,
                    operation::focus(self.search_input_id.clone()),
                ])
            }
            Message::ModeSelected(mode) => self.switch_mode(mode),
            Message::ActivateInstant => self.activate_instant(),
            Message::ActivateResult(idx) => self.activate_result(idx),
            Message::ScriptRowHovered(idx) => {
                self.hovered_script_row = Some(idx);
                Task::none()
            }
            Message::ScriptRowUnhovered(idx) => {
                if self.hovered_script_row == Some(idx) {
                    self.hovered_script_row = None;
                }
                Task::none()
            }
            Message::RevealFile(path) => {
                let hide = self.hide_window();
                let reveal = blocking_action(move || files::reveal_in_folder(&path), None);
                Task::batch([reveal, hide])
            }
            Message::ClipboardFocus(idx) => {
                let max_idx = self.cached_clipboard_indices.len().saturating_sub(1);
                self.selected_index = idx.min(max_idx);
                self.selection_target_y = self.selected_index as f32 * CLIP_ROW_PITCH;
                self.ensure_clipboard_preview()
            }
            Message::ResultsScrolled {
                offset_y,
                viewport_h,
            } => {
                if reconcile_results_scrolled(
                    &mut self.scroll_y,
                    &mut self.scroll_target_y,
                    &mut self.results_viewport_h,
                    &mut self.programmatic_scroll,
                    offset_y,
                    viewport_h,
                ) {
                    let _ = self.sync_selection_target(false);
                }
                Task::none()
            }
            Message::ScriptLogScrolled {
                offset_y,
                viewport_h,
                content_h,
            } => {
                let should_snap = self.script_run.as_mut().is_some_and(|run| {
                    reconcile_script_log_scrolled(
                        &mut run.follow_output,
                        &mut run.has_unseen_output,
                        &mut run.log_offset_y,
                        &mut run.log_max_scroll,
                        &mut run.log_snap_pending,
                        offset_y,
                        viewport_h,
                        content_h,
                    )
                });
                if should_snap {
                    operation::snap_to(self.script_log_scroll_id.clone(), RelativeOffset::END)
                } else {
                    Task::none()
                }
            }
            Message::FollowScriptOutput => {
                if let Some(run) = self.script_run.as_mut() {
                    run.follow_output = true;
                    run.has_unseen_output = false;
                    run.log_snap_pending = true;
                    return operation::snap_to(
                        self.script_log_scroll_id.clone(),
                        RelativeOffset::END,
                    );
                }
                Task::none()
            }
            Message::ToggleScriptLogSize => {
                let expanded = self.script_log_expanded();
                let resize = self.set_script_log_expanded(!expanded);
                if self.interactive_script_running() {
                    Task::batch([resize, operation::focus(self.script_stdin_id.clone())])
                } else {
                    resize
                }
            }
            Message::ClipboardSelect(id) => {
                let Some(item) = self.clipboard.items.iter().find(|i| i.id == id).cloned() else {
                    return Task::none();
                };
                self.last_polled_clip_id = Some(id);
                let hide = self.hide_window();
                let task = blocking_action(
                    move || match item.kind {
                        ClipboardKind::Text => clipboard::write_os_text(&item.content),
                        ClipboardKind::Image => {
                            if let Some(path) = item.image_path {
                                clipboard::write_os_image_path(&path)
                            } else {
                                Ok(())
                            }
                        }
                    },
                    Some("Copied from history".to_string()),
                );
                Task::batch([task, hide])
            }
            Message::ClipboardTogglePin(id) => {
                if self.clipboard.toggle_pin(&id) {
                    self.save_clipboard();
                    self.recompute_clipboard_filter();
                    if let Some(new_idx) = self
                        .cached_clipboard_indices
                        .iter()
                        .position(|&i| self.clipboard.items.get(i).is_some_and(|it| it.id == id))
                    {
                        self.selected_index = new_idx;
                        return Task::batch([
                            self.sync_selection_target(false),
                            self.ensure_clipboard_preview(),
                        ]);
                    }
                }
                Task::none()
            }
            Message::ClipboardDelete(id) => {
                if self.clipboard.remove(&id) {
                    self.save_clipboard();
                    if self
                        .clip_preview
                        .as_ref()
                        .is_some_and(|(cached_id, _)| cached_id == &id)
                    {
                        self.clip_preview = None;
                    }
                    self.recompute_clipboard_filter();
                    return Task::batch([
                        self.sync_selection_target(true),
                        self.ensure_clipboard_thumbnails(),
                        self.ensure_clipboard_preview(),
                    ]);
                }
                Task::none()
            }
            Message::ClipboardClearUnpinned => {
                self.clipboard.clear_unpinned();
                self.selected_index = 0;
                self.clip_preview = None;
                self.clip_preview_pending = None;
                self.save_clipboard();
                self.recompute_clipboard_filter();
                self.set_toast("Cleared unpinned clipboard items", false);
                Task::batch([
                    self.sync_selection_target(true),
                    self.ensure_clipboard_thumbnails(),
                    self.ensure_clipboard_preview(),
                ])
            }
            Message::ScriptArgChanged(val) => {
                if let PaletteMode::ScriptArg { input, .. } = &mut self.mode {
                    *input = val;
                }
                Task::none()
            }
            Message::ScriptArgSubmit => {
                if let PaletteMode::ScriptArg { script, input } = self.mode.clone() {
                    return self.run_script(script, Some(input));
                }
                Task::none()
            }
            Message::OpenAddScript => {
                self.mode = PaletteMode::AddScript {
                    editing_path: None,
                    title: String::new(),
                    description: String::new(),
                    command: String::new(),
                    is_multiline: false,
                    mode: ScriptMode::Full,
                    timeout_secs: 30,
                    needs_arg: false,
                };
                operation::focus(self.add_script_title_id.clone())
            }
            Message::OpenEditScript(script) => {
                let body = match scripts::read_script_body(&script.path) {
                    Ok(body) => body,
                    Err(err) => {
                        self.set_toast(format!("Cannot read script: {err}"), true);
                        return Task::none();
                    }
                };
                let is_multiline = body.contains('\n');
                self.mode = PaletteMode::AddScript {
                    editing_path: Some(script.path),
                    title: script.title,
                    description: script.description,
                    command: body,
                    is_multiline,
                    mode: script.mode,
                    timeout_secs: script.timeout_secs,
                    needs_arg: script.needs_arg,
                };
                operation::focus(self.add_script_title_id.clone())
            }
            Message::OpenScriptFile(path) => blocking_action(move || files::open_path(&path), None),
            Message::AddScriptTitleChanged(val) => {
                if let PaletteMode::AddScript { title, .. } = &mut self.mode {
                    *title = val;
                }
                Task::none()
            }
            Message::AddScriptDescChanged(val) => {
                if let PaletteMode::AddScript { description, .. } = &mut self.mode {
                    *description = val;
                }
                Task::none()
            }
            Message::AddScriptCommandChanged(val) => {
                if let PaletteMode::AddScript { command, .. } = &mut self.mode {
                    *command = val;
                }
                Task::none()
            }
            Message::AddScriptModeChanged(new_mode) => {
                if let PaletteMode::AddScript { mode, .. } = &mut self.mode {
                    *mode = new_mode;
                }
                Task::none()
            }
            Message::AddScriptTimeoutChanged(secs) => {
                if let PaletteMode::AddScript { timeout_secs, .. } = &mut self.mode {
                    *timeout_secs = secs;
                }
                Task::none()
            }
            Message::AddScriptToggleArg => {
                if let PaletteMode::AddScript { needs_arg, .. } = &mut self.mode {
                    *needs_arg = !*needs_arg;
                }
                Task::none()
            }
            Message::SaveNewScript => {
                let PaletteMode::AddScript {
                    editing_path,
                    title,
                    description,
                    command,
                    is_multiline,
                    mode,
                    timeout_secs,
                    needs_arg,
                } = self.mode.clone()
                else {
                    return Task::none();
                };
                if title.trim().is_empty() || (!is_multiline && command.trim().is_empty()) {
                    self.set_toast("Title and command (or script path) are required", true);
                    return Task::none();
                }
                let toast_title = title.trim().to_string();
                let updated = editing_path.is_some();
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || match editing_path {
                            Some(path) => scripts::update_script(
                                &path,
                                &title,
                                &description,
                                (!is_multiline).then_some(command.as_str()),
                                mode,
                                needs_arg,
                                timeout_secs,
                            ),
                            None => scripts::create_script(
                                &title,
                                &description,
                                &command,
                                mode,
                                needs_arg,
                                timeout_secs,
                            ),
                        })
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())
                    },
                    move |result| Message::ScriptSaved {
                        title: toast_title.clone(),
                        updated,
                        result,
                    },
                )
            }
            Message::ScriptSaved {
                title,
                updated,
                result,
            } => match result {
                Ok(_path) => {
                    self.mode = PaletteMode::Search;
                    self.filter = SearchFilter::Scripts;
                    self.query.clear();
                    self.selected_index = 0;
                    self.reset_scroll_state();
                    self.recompute_search();
                    let verb = if updated { "Updated" } else { "Added" };
                    self.set_toast(format!("{verb} script \"{title}\""), false);
                    let reload = Task::perform(
                        async {
                            tokio::task::spawn_blocking(scripts::discover_scripts)
                                .await
                                .unwrap_or_default()
                        },
                        Message::ScriptsLoaded,
                    );
                    Task::batch([
                        reload,
                        self.sync_selection_target(true),
                        operation::focus(self.search_input_id.clone()),
                    ])
                }
                Err(err) => {
                    self.set_toast(format!("Failed to save script: {err}"), true);
                    Task::none()
                }
            },
            Message::OpenScriptsFolder => {
                let dir = fletch_core::config::scripts_dir();
                blocking_action(
                    move || {
                        std::fs::create_dir_all(&dir)?;
                        files::open_path(&dir)
                    },
                    None,
                )
            }
            Message::DeleteScript(path, title) => Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || scripts::delete_script(&path))
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())
                },
                move |result| Message::ScriptDeleted {
                    title: title.clone(),
                    result,
                },
            ),
            Message::ScriptDeleted { title, result } => match result {
                Ok(()) => {
                    self.set_toast(format!("Removed script \"{title}\""), false);
                    let reload = Task::perform(
                        async {
                            tokio::task::spawn_blocking(scripts::discover_scripts)
                                .await
                                .unwrap_or_default()
                        },
                        Message::ScriptsLoaded,
                    );
                    Task::batch([reload, self.sync_selection_target(true)])
                }
                Err(err) => {
                    self.set_toast(format!("Failed to delete script: {err}"), true);
                    Task::none()
                }
            },
            Message::CopyScriptOutput => {
                let Some(run) = &self.script_run else {
                    return Task::none();
                };
                let output = run.format_full_output();
                let label = format!("Copied {} output", run.title);
                self.copy_and_toast(output, label, false)
            }
            #[cfg(not(target_os = "windows"))]
            Message::CopyCommand(cmd, label) => self.copy_and_toast(cmd, label, false),
            Message::StartRecordKeybind(target) => {
                if self.recording_keybind == Some(target) {
                    self.recording_keybind = None;
                } else {
                    self.recording_keybind = Some(target);
                }
                Task::none()
            }
            Message::ResetKeybinds => {
                let defaults = Config::default();
                self.config.hotkey = defaults.hotkey;
                self.config.clipboard_hotkey = defaults.clipboard_hotkey;
                self.config.keybinds = Keybinds::default();
                self.recording_keybind = None;
                self.parsed_keybinds = ParsedKeybinds::from_config(&self.config);
                self.save_config();
                crate::hotkey::reload(
                    &self.config.hotkey,
                    &self.config.clipboard_hotkey,
                    self.ipc_tx.clone(),
                );
                self.set_toast("Reset keybinds to defaults", false);
                Task::none()
            }
            Message::SetThemeMode(mode) => {
                self.config.theme = mode;
                self.refresh_theme();
                self.save_config();
                Task::none()
            }
            Message::SetAccentHex(hex) => {
                self.config.accent_hex = hex;
                self.refresh_theme();
                self.save_config();
                Task::none()
            }
            Message::ToggleCloseOnBlur => {
                self.config.close_on_blur = !self.config.close_on_blur;
                self.save_config();
                Task::none()
            }
            Message::ToggleStartInTray => {
                self.config.start_in_tray = !self.config.start_in_tray;
                self.save_config();
                Task::none()
            }
            Message::ReloadIndex => {
                self.icon_cache.clear_failed();
                self.clip_thumbs.clear_failed();
                self.set_toast("Reloading apps, files & scripts…", false);
                Task::batch(self.reload_all_tasks())
            }
            Message::AppsLoaded(fp, apps) => {
                self.apps_refresh_busy = false;
                self.apps_fingerprint = fp;
                self.apps = apps;
                self.icon_cache.clear_failed();
                self.recompute_search();
                Task::batch([
                    self.ensure_visible_icons(),
                    self.sync_selection_target(true),
                ])
            }
            Message::AppsRefreshed(Some((fp, apps))) => {
                self.apps_refresh_busy = false;
                self.apps_fingerprint = fp;
                self.apps = apps;
                self.icon_cache.clear_failed();
                self.recompute_search();
                Task::batch([
                    self.ensure_visible_icons(),
                    self.sync_selection_target(true),
                ])
            }
            Message::AppsRefreshed(None) => {
                self.apps_refresh_busy = false;
                Task::none()
            }
            Message::WindowsLoaded(windows) => {
                self.windows = windows;
                self.recompute_search();
                self.sync_selection_target(true)
            }
            Message::FilesLoaded(files) => {
                self.files = files;
                self.loading_files = false;
                self.recompute_search();
                self.sync_selection_target(true)
            }
            Message::ScriptsLoaded(scripts) => {
                self.scripts = scripts;
                self.hovered_script_row = None;
                self.recompute_search();
                self.sync_selection_target(true)
            }
            Message::MediaLoaded(media) => {
                self.media_info = media;
                self.system_commands = system::builtin_system_commands(self.media_info.as_ref());
                self.recompute_search();
                self.sync_selection_target(true)
            }
            Message::IconsLoaded(loaded) => {
                self.icon_cache.insert_loaded(loaded, MAX_CACHED_ICONS);
                Task::none()
            }
            Message::ClipboardThumbsLoaded(loaded) => {
                self.clip_thumbs
                    .insert_loaded(loaded, MAX_CACHED_CLIP_THUMBS);
                Task::none()
            }
            Message::ClipboardPreviewLoaded { id, data } => {
                if self.clip_preview_pending.as_deref() == Some(id.as_str()) {
                    self.clip_preview_pending = None;
                    self.clip_preview =
                        data.map(|(rgba, w, h)| (id, image::Handle::from_rgba(w, h, rgba)));
                }
                Task::none()
            }
            Message::ClipboardPollTick => {
                if self.clipboard_poll_busy {
                    self.clipboard_poll_again = true;
                    return Task::none();
                }
                self.clipboard_poll_busy = true;
                let last_id = self.last_polled_clip_id.clone();
                let images_dir = clipboard::clipboard_images_dir();
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            clipboard::poll_os_clipboard(last_id.as_deref(), true, &images_dir)
                        })
                        .await
                        .unwrap_or(PolledClipboard::Unchanged)
                    },
                    Message::ClipboardPolled,
                )
            }
            Message::ClipboardPolled(polled) => {
                self.clipboard_poll_busy = false;
                let max_items = self.config.max_clipboard_items;
                let changed = match polled {
                    PolledClipboard::Unchanged => false,
                    PolledClipboard::Text(t) => {
                        let id = clipboard::text_id(&t);
                        if self.last_polled_clip_id.as_deref() == Some(id.as_str()) {
                            false
                        } else {
                            self.last_polled_clip_id = Some(id);
                            self.clipboard.push_text(t, max_items)
                        }
                    }
                    PolledClipboard::ImageDuplicate(id) => {
                        if self.last_polled_clip_id.as_deref() == Some(id.as_str()) {
                            false
                        } else {
                            self.last_polled_clip_id = Some(id.clone());
                            self.clipboard.bump_id(&id).unwrap_or(false)
                        }
                    }
                    PolledClipboard::ImageNew(item) => {
                        self.last_polled_clip_id = Some(item.id.clone());
                        self.clipboard.push_prepared_item(item, max_items)
                    }
                };
                let mut tasks = Vec::new();
                if changed {
                    self.save_clipboard();
                    self.recompute_clipboard_filter();
                    if self.mode == PaletteMode::Clipboard {
                        tasks.extend([
                            self.sync_selection_target(false),
                            self.ensure_clipboard_thumbnails(),
                            self.ensure_clipboard_preview(),
                        ]);
                    }
                }
                if std::mem::take(&mut self.clipboard_poll_again) {
                    tasks.push(self.update(Message::ClipboardPollTick));
                }
                Task::batch(tasks)
            }
            Message::StopRunningScript => {
                if let Some(run) = self.script_run.as_mut()
                    && let Some(cancel) = run.cancel.take()
                {
                    let _ = cancel.send(());
                }
                Task::none()
            }
            Message::CloseScriptRun => {
                if let Some(run) = self.script_run.take()
                    && let Some(cancel) = run.cancel
                {
                    let _ = cancel.send(());
                }
                self.reset_scroll_state();
                self.sync_selection_target(true)
            }
            Message::ScriptStdinChanged(val) => {
                if let Some(run) = self.script_run.as_mut() {
                    run.input = val;
                }
                Task::none()
            }
            Message::ScriptStdinSubmit => {
                if let Some(run) = self.script_run.as_mut()
                    && let Some(tx) = &run.stdin
                {
                    let mut payload = std::mem::take(&mut run.input).into_bytes();
                    payload.push(b'\n');
                    let _ = tx.send(payload);
                    run.mask_input = false;
                    run.follow_output = true;
                    run.has_unseen_output = false;
                    run.log_snap_pending = true;
                    return Task::batch([
                        operation::snap_to(self.script_log_scroll_id.clone(), RelativeOffset::END),
                        operation::focus(self.script_stdin_id.clone()),
                    ]);
                }
                Task::none()
            }
            Message::ScriptStdinToggleMask => {
                if let Some(run) = self.script_run.as_mut() {
                    run.mask_input = !run.mask_input;
                }
                Task::none()
            }
            Message::SilentScriptFinished { title, result } => {
                match result {
                    Ok(output) if output.success => {
                        self.set_toast(format!("{title} finished"), false);
                    }
                    Ok(output) => {
                        self.set_toast(format!("{title} failed: {}", output.stderr.trim()), true);
                    }
                    Err(err) => {
                        self.set_toast(format!("Script error: {err}"), true);
                    }
                }
                Task::none()
            }
            Message::ActionCompleted(res) => {
                match res {
                    Ok(Some(msg)) => self.set_toast(msg, false),
                    Ok(None) => {}
                    Err(err) => self.set_toast(err, true),
                }
                Task::none()
            }
            Message::AnimationFrame(now) => {
                let dt = self
                    .last_frame
                    .map(|prev| (now - prev).as_secs_f32())
                    .unwrap_or(1.0 / 120.0)
                    .clamp(0.001, 0.05);
                self.last_frame = Some(now);
                let t = 1.0 - (-dt * 26.0_f32).exp();

                let sel_diff = self.selection_target_y - self.selection_y;
                if sel_diff.abs() <= 0.25 {
                    self.selection_y = self.selection_target_y;
                } else {
                    self.selection_y += sel_diff * t;
                }

                let prev_scroll = self.scroll_y;
                let scroll_diff = self.scroll_target_y - self.scroll_y;
                if scroll_diff.abs() <= 0.25 {
                    self.scroll_y = self.scroll_target_y;
                } else {
                    self.scroll_y += scroll_diff * t;
                }

                if !self.is_animating() {
                    self.last_frame = None;
                }

                if (self.scroll_y - prev_scroll).abs() > 0.01 {
                    self.track_programmatic_scroll(prev_scroll, self.scroll_y);
                    operation::scroll_to(
                        self.results_scroll_id.clone(),
                        AbsoluteOffset {
                            x: Some(0.0),
                            y: Some(self.scroll_y),
                        },
                    )
                } else {
                    Task::none()
                }
            }
            Message::ToastTick => {
                if self
                    .toast
                    .as_ref()
                    .is_some_and(|t| Instant::now() >= t.expires_at)
                {
                    self.toast = None;
                }
                Task::none()
            }
            Message::Back => {
                if self.recording_keybind.is_some() {
                    self.recording_keybind = None;
                    Task::none()
                } else if self.mode != PaletteMode::Search {
                    self.switch_mode(PaletteMode::Search)
                } else if self.script_run.as_ref().is_some_and(|r| !r.running) {
                    self.script_run = None;
                    self.reset_scroll_state();
                    self.sync_selection_target(true)
                } else {
                    self.hide_window()
                }
            }
        }
    }

    pub fn view(&self, _id: window::Id) -> Element<'_, Message> {
        view::render(self)
    }
}
