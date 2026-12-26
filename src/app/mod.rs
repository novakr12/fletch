mod actions;
mod handlers;
pub mod model;
mod scroll;
mod view;

use crate::icons::{self, IconCache};
use crate::keybinds::{self, KeyChord, KeybindTarget, ParsedKeybinds, RecordOutcome};
use crate::theme::{self, Palette};
use crate::tray::TrayEvent;
use actions::{blocking_action, named_action};
use fletch_core::apps::{self, AppEntry, AppsFingerprint};
use fletch_core::bangs::{self, BangMatch};
use fletch_core::calc::{self, InstantResult};
use fletch_core::clipboard::{self, ClipboardHistory, PolledClipboard};
use fletch_core::config::{self, Config, ConfigFile, ThemeMode};
use fletch_core::files::{self, FileEntry};
use fletch_core::frecency::{self, FrecencyStore};
use fletch_core::ipc::{self, IpcCommand};
use fletch_core::scripts::{self, ScriptCommand, ScriptEvent, TerminalBuffer};
use fletch_core::system::{self, MediaInfo, SystemCommand};
use fletch_core::updates::{self, UpdateCheck};
use fletch_core::windows::{self, WindowEntry};
use iced::futures::channel::mpsc as futures_mpsc;
use iced::futures::{SinkExt, Stream};
use iced::keyboard::{self, Key, Modifiers, key::Named};
use iced::time::{self, Duration};
use iced::widget::{
    Id, image, operation,
    scrollable::{AbsoluteOffset, RelativeOffset},
};
use iced::{Element, Subscription, Task, Theme, stream, window};
use model::{
    DraftEdit, PaletteMode, RankedItem, ScriptDraft, SearchFilter, SearchItem, delete_confirmed,
    is_file_name_query, rank_results,
};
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
const QUESTION_PAUSE: Duration = Duration::from_secs(2);
#[cfg(target_os = "linux")]
const WATCH_START_LIMIT: Duration = Duration::from_secs(2);
#[cfg(target_os = "linux")]
const WATCH_RESTART_PAUSE: Duration = Duration::from_secs(2);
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
    pub input_hidden: bool,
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
    pub activity: u64,
    pub reminder: Option<tokio::sync::oneshot::Sender<()>>,
}

impl ScriptRunState {
    fn started(
        run_id: u64,
        title: String,
        interactive: bool,
        stdin: Option<mpsc::UnboundedSender<Vec<u8>>>,
        cancel: tokio::sync::oneshot::Sender<()>,
    ) -> Self {
        Self {
            run_id,
            title,
            terminal: TerminalBuffer::new(MAX_SCRIPT_LOG_LINES),
            running: true,
            interactive,
            input: String::new(),
            mask_input: false,
            input_hidden: false,
            stdin,
            success: None,
            error: None,
            cancel: Some(cancel),
            follow_output: true,
            has_unseen_output: false,
            log_offset_y: 0.0,
            log_max_scroll: 0.0,
            log_snap_pending: true,
            expanded: true,
            activity: 0,
            reminder: None,
        }
    }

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

fn unhandled_key(
    event: iced::Event,
    status: iced::event::Status,
    _id: window::Id,
) -> Option<Message> {
    if status != iced::event::Status::Ignored {
        return None;
    }
    match event {
        iced::Event::Keyboard(ev @ keyboard::Event::KeyPressed { .. }) => {
            Some(Message::KeyPressed(ev))
        }
        _ => None,
    }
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
        {
            use tokio::io::{AsyncBufReadExt, BufReader};
            let mut has_worked = false;
            while let Some(mut child) = clipboard::spawn_wayland_watcher()
                && let Some(stdout) = child.stdout.take()
            {
                let started = Instant::now();
                let mut changes = BufReader::new(stdout).lines();
                while let Ok(Some(_)) = changes.next_line().await {
                    has_worked = true;
                    if tx.send(Message::ClipboardPollTick).await.is_err() {
                        return;
                    }
                }
                if !has_worked && started.elapsed() < WATCH_START_LIMIT {
                    let _ = tx.send(Message::ClipboardWatchUnsupported).await;
                    return;
                }
                tokio::time::sleep(WATCH_RESTART_PAUSE).await;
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
    OpenWindow,
    WindowOpened(window::Id),
    WindowClosed(window::Id),
    WindowUnfocused(window::Id),
    WindowFocused(window::Id),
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
    DraftEdited(DraftEdit),
    SaveNewScript,
    ScriptSaved {
        title: String,
        updated: bool,
        result: Result<PathBuf, String>,
    },
    OpenScriptsFolder,
    AskDeleteScript(PathBuf, String),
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
    CheckForUpdates,
    UpdateChecked(UpdateCheck),
    OpenDownloads,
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
    #[cfg(target_os = "linux")]
    ClipboardWatchUnsupported,
    StopRunningScript,
    CloseScriptRun,
    ScriptStdinChanged(String),
    ScriptStdinSubmit,
    ScriptStdinToggleMask,
    ScriptQuiet(u64, u64),
    #[cfg(target_os = "linux")]
    ReminderClicked(u64),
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
    pub expires_at: Option<Instant>,
}

impl Toast {
    fn new(text: String, is_error: bool, waits_for_window: bool) -> Self {
        let mut toast = Self {
            text,
            is_error,
            expires_at: None,
        };
        if !waits_for_window {
            toast.start_timer();
        }
        toast
    }

    fn start_timer(&mut self) {
        self.expires_at
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(TOAST_TTL_SECS));
    }

    fn has_expired(&self, now: Instant) -> bool {
        self.expires_at.is_some_and(|at| now >= at)
    }
}

pub struct App {
    pub(super) config: Config,
    config_file: ConfigFile,
    config_error: Option<String>,
    pub(super) parsed_keybinds: ParsedKeybinds,
    pub(super) recording_keybind: Option<KeybindTarget>,
    ipc_tx: mpsc::UnboundedSender<IpcCommand>,
    pub(super) frecency: FrecencyStore,
    frecency_path: PathBuf,
    pub(super) clipboard: ClipboardHistory,
    clipboard_path: PathBuf,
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
    window_focused: bool,
    open_pending: bool,
    pub(super) opened_at: Option<Instant>,
    pub(super) toast: Option<Toast>,
    pub(super) loading_files: bool,
    files_refresh_busy: bool,
    pub(super) clipboard_poll_busy: bool,
    clipboard_poll_again: bool,
    pub(super) clipboard_live: bool,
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
    pending_delete: Option<(PathBuf, Instant)>,
    pub(super) update_check: UpdateCheck,
}

impl App {
    pub fn boot(start_hidden: bool, initial_mode: PaletteMode) -> (Self, Task<Message>) {
        let (ext_tx, ext_rx) = mpsc::unbounded_channel::<ExternalEvent>();
        store_external_rx(ext_rx);
        let (ipc_tx, mut ipc_rx) = mpsc::unbounded_channel::<IpcCommand>();
        let mut app = Self::new(
            ConfigFile::new(config::config_path()),
            FrecencyStore::load(),
            frecency::frecency_path(),
            ClipboardHistory::load(),
            clipboard::clipboard_history_path(),
            ipc_tx.clone(),
            ext_tx.clone(),
        );

        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let ext_for_signal = ext_tx.clone();
            tokio::spawn(async move {
                if let Ok(mut terminate) = signal(SignalKind::terminate()) {
                    terminate.recv().await;
                    let _ = ext_for_signal.send(ExternalEvent::Shutdown);
                }
            });
        }

        // Wire IPC server (Unix socket on Linux, loopback TCP on Windows).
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
        crate::hotkey::start(
            &app.config.hotkey,
            &app.config.clipboard_hotkey,
            ipc_tx.clone(),
        );

        // Wire system tray icon.
        if app.config.show_tray_icon {
            let (tray_tx, mut tray_rx) = mpsc::unbounded_channel::<TrayEvent>();
            crate::tray::start(tray_tx);
            let ext_for_tray = ext_tx;
            tokio::spawn(async move {
                while let Some(ev) = tray_rx.recv().await {
                    let _ = ext_for_tray.send(ExternalEvent::Tray(ev));
                }
            });
        }

        let mut tasks = app.reload_all_tasks();
        if !start_hidden {
            tasks.push(app.show_window(Some(initial_mode)));
        }

        (app, Task::batch(tasks))
    }

    fn new(
        mut config_file: ConfigFile,
        frecency: FrecencyStore,
        frecency_path: PathBuf,
        clipboard: ClipboardHistory,
        clipboard_path: PathBuf,
        ipc_tx: mpsc::UnboundedSender<IpcCommand>,
        ext_tx: mpsc::UnboundedSender<ExternalEvent>,
    ) -> Self {
        let (config, config_error) = match config_file.sync(&Config::default()) {
            Ok(config) => (config, None),
            Err(err) => (Config::default(), Some(actions::config_error_text(&err))),
        };
        let parsed_keybinds = ParsedKeybinds::from_config(&config);
        let system_commands = system::builtin_system_commands(None);
        let system_dark = true;
        let (cached_theme, cached_palette) =
            theme::resolve_theme(config.theme, system_dark, &config.accent_hex);

        let mut app = Self {
            config,
            config_file,
            config_error,
            parsed_keybinds,
            recording_keybind: None,
            ipc_tx,
            frecency,
            frecency_path,
            clipboard,
            clipboard_path,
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
            window_focused: false,
            open_pending: false,
            opened_at: None,
            toast: None,
            loading_files: true,
            files_refresh_busy: false,
            clipboard_poll_busy: false,
            clipboard_poll_again: false,
            clipboard_live: true,
            system_dark,
            search_input_id: Id::new("fletch-search-input"),
            script_arg_input_id: Id::new("fletch-script-arg-input"),
            add_script_title_id: Id::new("fletch-add-script-title"),
            results_scroll_id: Id::new("fletch-results-scroll"),
            script_log_scroll_id: Id::new("fletch-script-log-scroll"),
            script_stdin_id: Id::new("fletch-script-stdin"),
            script_run: None,
            script_run_seq: 0,
            ext_tx,
            selection_y: 0.0,
            selection_target_y: 0.0,
            scroll_y: 0.0,
            scroll_target_y: 0.0,
            programmatic_scroll: None,
            results_viewport_h: None,
            last_frame: None,
            last_polled_clip_id: None,
            hovered_script_row: None,
            pending_delete: None,
            update_check: UpdateCheck::default(),
        };
        app.recompute_clipboard_filter();
        if let Some(text) = app.config_error.clone() {
            app.set_toast(text, true);
        }
        app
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
            iced::event::listen_with(unhandled_key),
            window::events().filter_map(|(id, ev)| match ev {
                window::Event::Unfocused => Some(Message::WindowUnfocused(id)),
                window::Event::Focused => Some(Message::WindowFocused(id)),
                _ => None,
            }),
        ];
        if self.toast.as_ref().is_some_and(|t| t.expires_at.is_some()) {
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
        if is_file_name_query(&self.query, self.filter, &self.cached_results) {
            self.direct_url = None;
        }
        let max_idx = self.total_selectable().saturating_sub(1);
        if self.mode == PaletteMode::Search && self.selected_index > max_idx {
            self.selected_index = max_idx;
        }
    }

    fn refresh_results(&mut self) -> Task<Message> {
        let selected = (self.mode == PaletteMode::Search && self.selected_index > 0)
            .then(|| self.selected_index - usize::from(self.has_instant_card()))
            .and_then(|index| self.cached_results.get(index))
            .map(|ranked| ranked.item.clone());
        self.recompute_search();
        if let Some(index) =
            selected.and_then(|item| self.cached_results.iter().position(|r| r.item == item))
        {
            self.selected_index = index + usize::from(self.has_instant_card());
        }
        self.sync_selection_target(true)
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
        let focus = self.focus_main_input();
        Task::batch([media_task, snap, focus])
    }

    pub(super) fn focus_main_input(&self) -> Task<Message> {
        let id = match self.mode {
            PaletteMode::ScriptArg { .. } => &self.script_arg_input_id,
            PaletteMode::AddScript(_) => &self.add_script_title_id,
            _ if self.script_log_expanded() && self.interactive_script_running() => {
                &self.script_stdin_id
            }
            _ => &self.search_input_id,
        };
        operation::focus(id.clone())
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

    fn open_window(&mut self) -> Task<Message> {
        let (id, opened) = window::open(Self::window_settings());
        self.window_id = Some(id);
        opened.map(Message::WindowOpened)
    }

    fn show_window(&mut self, target_mode: Option<PaletteMode>) -> Task<Message> {
        let known_error = self.config_error.clone();
        if let Err(text) = self.sync_config()
            && known_error.as_ref() != Some(&text)
        {
            self.set_toast(text, true);
        }
        if let Some(mode) = self.mode.next_mode(target_mode) {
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

        let files_task = if !self.files_refresh_busy {
            self.spawn_file_index()
        } else {
            Task::none()
        };

        let refresh_tasks = Task::batch([
            apps_task,
            files_task,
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

        let win_task = if let Some(id) = self.window_id {
            Task::batch([window::gain_focus(id), self.focus_main_input()])
        } else if self.clipboard_live {
            self.open_window()
        } else if self.open_pending {
            Task::none()
        } else {
            self.open_pending = true;
            let read = if self.clipboard_poll_busy {
                Task::none()
            } else {
                self.on_clipboard_poll_tick()
            };
            read.chain(Task::done(Message::OpenWindow))
        };

        let snap_task = self.sync_selection_target(true);
        Task::batch([win_task, refresh_tasks, snap_task])
    }

    pub(super) fn hide_window(&mut self) -> Task<Message> {
        self.opened_at = None;
        self.open_pending = false;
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
        let waits_for_window = is_error && self.window_id.is_none();
        self.toast = Some(Toast::new(text.into(), is_error, waits_for_window));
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

    fn show_results(&mut self) -> Task<Message> {
        if self.mode != PaletteMode::Search {
            return Task::none();
        }
        let focus = if self.interactive_script_running() {
            operation::focus(self.search_input_id.clone())
        } else {
            Task::none()
        };
        Task::batch([self.set_script_log_expanded(false), focus])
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
        let saved = self.save_config();
        if target.is_global() {
            crate::hotkey::reload(
                &self.config.hotkey,
                &self.config.clipboard_hotkey,
                self.ipc_tx.clone(),
            );
        }
        if saved {
            self.set_toast(format!("Updated {} to {formatted}", target.label()), false);
        }
    }

    fn selected_script(&self) -> Option<&ScriptCommand> {
        let index = self
            .selected_index
            .checked_sub(usize::from(self.has_instant_card()))?;
        match &self.cached_results.get(index)?.item {
            SearchItem::Script(script) => Some(script),
            _ => None,
        }
    }

    pub(super) fn is_shortcut(&self, key: &Key, modifiers: Modifiers) -> bool {
        if matches!(key, Key::Named(Named::Escape)) {
            return true;
        }
        let keys = &self.parsed_keybinds;
        let anywhere = keys.open_settings.matches(key, modifiers)
            || keys.toggle_clipboard.matches(key, modifiers);
        match self.mode {
            PaletteMode::Search => {
                anywhere
                    || keys.next_filter.matches(key, modifiers)
                    || (self.selected_script().is_some()
                        && (keys.edit_script.matches(key, modifiers)
                            || keys.delete_script.matches(key, modifiers)))
            }
            PaletteMode::Clipboard => {
                anywhere
                    || keybinds::quick_copy_index(key, modifiers).is_some()
                    || (matches!(key, Key::Named(Named::Delete))
                        && (self.query.is_empty() || modifiers.control()))
            }
            _ => false,
        }
    }

    fn handle_key(&mut self, event: keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        } = event
        else {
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
            PaletteMode::AddScript(_) | PaletteMode::ScriptArg { .. }
        ) {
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
            let shrink = self.show_results();
            self.filter = self.filter.next();
            self.selected_index = 0;
            self.hovered_script_row = None;
            self.reset_scroll_state();
            self.recompute_search();
            let snap = self.sync_selection_target(true);
            return Task::batch([shrink, self.ensure_visible_icons(), snap]);
        }

        let step = keybinds::selection_step(&key, modifiers);

        if self.script_log_expanded() && step.is_none() {
            let delta = match key {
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
            return match self.selected_script().cloned() {
                Some(script) => self.update(Message::OpenEditScript(script)),
                None => Task::none(),
            };
        }

        if self.mode == PaletteMode::Search
            && self.parsed_keybinds.delete_script.matches(&key, modifiers)
        {
            if let Some(script) = self.selected_script() {
                let (path, title) = (script.path.clone(), script.title.clone());
                if !repeat && delete_confirmed(&mut self.pending_delete, &path, Instant::now()) {
                    return self.update(Message::DeleteScript(path, title));
                }
                let keys = &self.parsed_keybinds.delete_script_label;
                let text = format!("Press {keys} again to delete \"{title}\"");
                self.set_toast(text, true);
            }
            return Task::none();
        }

        if self.mode == PaletteMode::Clipboard
            && let Some(index) = keybinds::quick_copy_index(&key, modifiers)
            && let Some(id) = self
                .cached_clipboard_indices
                .get(index)
                .and_then(|&i| self.clipboard.items.get(i))
                .map(|item| item.id.clone())
        {
            return self.update(Message::ClipboardSelect(id));
        }

        if let Some(step) = step {
            return self.move_selection(step);
        }

        match key {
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
        let show = self.show_results();
        let total = self.total_selectable();
        if total == 0 {
            self.selected_index = 0;
            return show;
        }
        let next = if delta > 0 {
            (self.selected_index + 1).min(total - 1)
        } else {
            self.selected_index.saturating_sub(1)
        };
        self.selected_index = next;
        let sync = self.sync_selection_target(false);
        if self.mode == PaletteMode::Clipboard {
            Task::batch([show, sync, self.ensure_clipboard_preview()])
        } else {
            Task::batch([show, sync])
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
            Message::External(ExternalEvent::Ipc(cmd)) => self.on_ipc(cmd),
            Message::External(ExternalEvent::Tray(ev)) => self.on_tray(ev),
            Message::External(ExternalEvent::Script(run_id, ev)) => {
                self.on_script_event(run_id, ev)
            }
            Message::OpenWindow => {
                if std::mem::take(&mut self.open_pending) && self.window_id.is_none() {
                    self.open_window()
                } else {
                    Task::none()
                }
            }
            Message::WindowOpened(id) => self.on_window_opened(id),
            Message::WindowClosed(id) => {
                if self.window_id == Some(id) {
                    self.window_id = None;
                    self.opened_at = None;
                }
                Task::none()
            }
            Message::WindowUnfocused(id) => self.on_window_unfocused(id),
            Message::WindowFocused(id) => self.on_window_focused(id),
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
            Message::QueryChanged(new_query) => self.on_query_changed(new_query),
            Message::FilterSelected(filter) => self.on_filter_selected(filter),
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
                let failed = format!("Couldn't reveal {}", path.display());
                let reveal = named_action(failed, move || files::reveal_in_folder(&path), None);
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
            } => self.on_script_log_scrolled(offset_y, viewport_h, content_h),
            Message::FollowScriptOutput => self.on_follow_script_output(),
            Message::ToggleScriptLogSize => self.on_toggle_script_log_size(),
            Message::ClipboardSelect(id) => self.on_clipboard_select(id),
            Message::ClipboardTogglePin(id) => self.on_clipboard_toggle_pin(id),
            Message::ClipboardDelete(id) => self.on_clipboard_delete(id),
            Message::ClipboardClearUnpinned => self.on_clipboard_clear_unpinned(),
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
                self.mode = PaletteMode::AddScript(ScriptDraft::default());
                operation::focus(self.add_script_title_id.clone())
            }
            Message::OpenEditScript(script) => self.on_open_edit_script(script),
            Message::OpenScriptFile(path) => blocking_action(move || files::open_path(&path), None),
            Message::DraftEdited(edit) => {
                if let PaletteMode::AddScript(draft) = &mut self.mode {
                    draft.apply(edit);
                }
                Task::none()
            }
            Message::SaveNewScript => self.on_save_new_script(),
            Message::ScriptSaved {
                title,
                updated,
                result,
            } => self.on_script_saved(title, updated, result),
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
            Message::AskDeleteScript(path, title) => {
                if delete_confirmed(&mut self.pending_delete, &path, Instant::now()) {
                    return self.update(Message::DeleteScript(path, title));
                }
                self.set_toast(format!("Click Del again to delete \"{title}\""), true);
                Task::none()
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
            Message::ScriptDeleted { title, result } => self.on_script_deleted(title, result),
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
            Message::ResetKeybinds => self.on_reset_keybinds(),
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
                match self.sync_config() {
                    Ok(()) => self.set_toast("Reloading apps, files & scripts…", false),
                    Err(text) => self.set_toast(text, true),
                }
                Task::batch(self.reload_all_tasks())
            }
            Message::CheckForUpdates => {
                self.update_check = UpdateCheck::Checking;
                Task::perform(
                    updates::check(env!("CARGO_PKG_VERSION")),
                    Message::UpdateChecked,
                )
            }
            Message::UpdateChecked(result) => {
                self.update_check = result;
                Task::none()
            }
            Message::OpenDownloads => blocking_action(|| bangs::open_url(updates::DOWNLOADS), None),
            Message::AppsLoaded(fp, apps) | Message::AppsRefreshed(Some((fp, apps))) => {
                self.on_apps_loaded(fp, apps)
            }
            Message::AppsRefreshed(None) => {
                self.apps_refresh_busy = false;
                Task::none()
            }
            Message::WindowsLoaded(windows) => {
                self.windows = windows;
                self.refresh_results()
            }
            Message::FilesLoaded(files) => {
                self.loading_files = false;
                self.files_refresh_busy = false;
                if self.files == files {
                    return Task::none();
                }
                self.files = files;
                self.refresh_results()
            }
            Message::ScriptsLoaded(scripts) => {
                self.scripts = scripts;
                self.hovered_script_row = None;
                self.refresh_results()
            }
            Message::MediaLoaded(media) => {
                self.media_info = media;
                self.system_commands = system::builtin_system_commands(self.media_info.as_ref());
                self.refresh_results()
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
            Message::ClipboardPollTick => self.on_clipboard_poll_tick(),
            Message::ClipboardPolled(polled) => self.on_clipboard_polled(polled),
            #[cfg(target_os = "linux")]
            Message::ClipboardWatchUnsupported => {
                self.clipboard_live = false;
                Task::none()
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
            Message::ScriptStdinSubmit => self.on_script_stdin_submit(),
            Message::ScriptStdinToggleMask => {
                if let Some(run) = self.script_run.as_mut() {
                    run.mask_input = !run.mask_input;
                }
                Task::none()
            }
            Message::ScriptQuiet(run_id, activity) => self.on_script_quiet(run_id, activity),
            #[cfg(target_os = "linux")]
            Message::ReminderClicked(run_id) => self.on_reminder_clicked(run_id),
            Message::SilentScriptFinished { title, result } => {
                self.on_silent_script_finished(title, result)
            }
            Message::ActionCompleted(res) => {
                match res {
                    Ok(Some(msg)) => self.set_toast(msg, false),
                    Ok(None) => {}
                    Err(err) => self.set_toast(err, true),
                }
                Task::none()
            }
            Message::AnimationFrame(now) => self.on_animation_frame(now),
            Message::ToastTick => {
                if self
                    .toast
                    .as_ref()
                    .is_some_and(|t| t.has_expired(Instant::now()))
                {
                    self.toast = None;
                }
                Task::none()
            }
            Message::Back => self.on_back(),
        }
    }

    pub fn view(&self, _id: window::Id) -> Element<'_, Message> {
        view::render(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fletch_core::scripts::ScriptMode;
    use iced::futures::StreamExt;
    use iced_test::runtime::{self, Action};
    use std::ops::{Deref, DerefMut};
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::sync::oneshot;

    struct TestApp {
        app: App,
        dir: PathBuf,
    }

    impl Deref for TestApp {
        type Target = App;

        fn deref(&self) -> &App {
            &self.app
        }
    }

    impl DerefMut for TestApp {
        fn deref_mut(&mut self) -> &mut App {
            &mut self.app
        }
    }

    impl Drop for TestApp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn test_app() -> TestApp {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "fletch-app-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create dir");
        let mut app = app_in(&dir);
        app.window_id = Some(window::Id::unique());
        app.scripts = ["Alpha", "Beta", "Gamma"].map(|t| script(&dir, t)).into();
        app.filter = SearchFilter::Scripts;
        app.recompute_search();
        TestApp { app, dir }
    }

    fn app_in(dir: &std::path::Path) -> App {
        let clipboard_path = dir.join("clipboard.json");
        App::new(
            ConfigFile::new(dir.join("config.json")),
            FrecencyStore::default(),
            dir.join("frecency.json"),
            ClipboardHistory::load_from(&clipboard_path),
            clipboard_path,
            mpsc::unbounded_channel().0,
            mpsc::unbounded_channel().0,
        )
    }

    fn script(dir: &std::path::Path, title: &str) -> ScriptCommand {
        ScriptCommand {
            id: format!("script:{title}"),
            title: title.to_string(),
            description: String::new(),
            mode: ScriptMode::Full,
            path: dir.join(format!("{title}.sh")),
            needs_arg: false,
            timeout_secs: 0,
        }
    }

    fn start_running(app: &mut App, title: &str, interactive: bool) -> oneshot::Receiver<()> {
        let (cancel, cancelled) = oneshot::channel();
        app.script_run_seq += 1;
        app.script_run = Some(ScriptRunState::started(
            app.script_run_seq,
            title.to_string(),
            interactive,
            Some(mpsc::unbounded_channel().0),
            cancel,
        ));
        cancelled
    }

    fn press(app: &mut App, focused: Option<&Id>, key: Key, modifiers: Modifiers) -> Task<Message> {
        let text = match &key {
            Key::Character(c) if modifiers.is_empty() => Some(c.clone()),
            _ => None,
        };
        let mut event = iced_test::simulator::press_key(key, text);
        if let iced::Event::Keyboard(keyboard::Event::KeyPressed {
            modifiers: held, ..
        }) = &mut event
        {
            *held = modifiers;
        }
        let id = window::Id::unique();
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            (PALETTE_WIDTH, PALETTE_HEIGHT),
            app.view(id),
        );
        if let Some(field) = focused {
            ui.click(field.clone()).expect("field is on screen");
        }
        let status = ui.simulate([event.clone()])[0];
        let messages: Vec<_> = ui.into_messages().collect();
        let unhandled = unhandled_key(event, status, id);
        Task::batch(
            messages
                .into_iter()
                .chain(unhandled)
                .map(|message| app.update(message))
                .collect::<Vec<_>>(),
        )
    }

    fn key_event(key: Named) -> keyboard::Event {
        match iced_test::simulator::press_key(Key::Named(key), None) {
            iced::Event::Keyboard(event) => event,
            _ => unreachable!(),
        }
    }

    async fn finish(task: Task<Message>) -> Vec<Message> {
        let Some(actions) = runtime::task::into_stream(task) else {
            return Vec::new();
        };
        actions
            .filter_map(|action| async {
                match action {
                    Action::Output(message) => Some(message),
                    _ => None,
                }
            })
            .collect()
            .await
    }

    #[test]
    fn arrows_and_tab_move_through_results_while_a_script_runs() {
        for interactive in [false, true] {
            let mut app = test_app();
            let _cancelled = start_running(&mut app, "Backup", interactive);
            let focused = interactive.then(|| app.script_stdin_id.clone());
            let _ = press(
                &mut app,
                focused.as_ref(),
                Key::Named(Named::ArrowDown),
                Modifiers::empty(),
            );
            assert_eq!(app.selected_index, 1);
            assert!(!app.script_log_expanded());

            let search = app.search_input_id.clone();
            for (key, selected) in [(Named::ArrowDown, 2), (Named::ArrowUp, 1)] {
                let _ = press(&mut app, Some(&search), Key::Named(key), Modifiers::empty());
                assert_eq!(app.selected_index, selected);
            }

            let _ = app.update(Message::ToggleScriptLogSize);
            assert!(app.script_log_expanded());
            let _ = press(
                &mut app,
                focused.as_ref(),
                Key::Named(Named::Tab),
                Modifiers::empty(),
            );
            assert_eq!(app.filter, SearchFilter::All);
            assert_eq!(app.selected_index, 0);
            assert!(!app.script_log_expanded());
            assert!(app.script_run.as_ref().is_some_and(|run| run.running));
        }
    }

    #[test]
    fn one_escape_hides_the_launcher_from_the_search_field() {
        let mut app = test_app();
        let search = app.search_input_id.clone();
        let _ = press(
            &mut app,
            Some(&search),
            Key::Character("a".into()),
            Modifiers::empty(),
        );
        assert_eq!(app.query, "a");
        let _ = press(
            &mut app,
            Some(&search),
            Key::Named(Named::Escape),
            Modifiers::empty(),
        );
        assert!(app.window_id.is_none());
    }

    #[tokio::test]
    async fn starting_a_second_script_keeps_the_first_one_running() {
        let mut app = test_app();
        let mut cancelled = start_running(&mut app, "Backup", false);
        let _ = app.update(Message::ActivateResult(1));
        assert_eq!(
            cancelled.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        );
        let run = app.script_run.as_ref().expect("still there");
        assert!(run.running && run.title == "Backup");
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|t| t.is_error && t.text.starts_with("Backup is still running"))
        );
    }

    #[tokio::test]
    async fn the_delete_shortcut_needs_two_presses_on_the_same_script() {
        let mut app = test_app();
        let search = app.search_input_id.clone();
        let delete = |app: &mut App| {
            press(
                app,
                Some(&search),
                Key::Named(Named::Delete),
                Modifiers::CTRL,
            )
        };
        assert!(finish(delete(&mut app)).await.is_empty());
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|t| t.text.contains("again to delete \"Alpha\""))
        );

        app.selected_index = 1;
        assert!(finish(delete(&mut app)).await.is_empty());
        let mut held = key_event(Named::Delete);
        if let keyboard::Event::KeyPressed {
            modifiers, repeat, ..
        } = &mut held
        {
            *modifiers = Modifiers::CTRL;
            *repeat = true;
        }
        assert!(finish(app.handle_key(held)).await.is_empty());
        assert!(matches!(
            &finish(delete(&mut app)).await[..],
            [Message::ScriptDeleted { title, .. }] if title == "Beta"
        ));
    }

    #[test]
    fn results_that_load_late_keep_the_selected_item() {
        let mut app = test_app();
        let _ = app.move_selection(1);
        let selected = |app: &App| app.selected_script().map(|s| s.title.clone());
        assert_eq!(selected(&app).as_deref(), Some("Beta"));
        let mut scripts = app.scripts.clone();
        scripts.push(script(&app.dir, "Aardvark"));
        let _ = app.update(Message::ScriptsLoaded(scripts));
        assert_eq!(selected(&app).as_deref(), Some("Beta"));
    }

    #[tokio::test]
    async fn a_new_copy_keeps_the_selected_clipboard_entry() {
        let mut app = test_app();
        for text in ["one", "two", "three"] {
            let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(text.into())));
        }
        let _ = app.switch_mode(PaletteMode::Clipboard);
        let _ = app.move_selection(1);
        let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(
            "new".into(),
        )));
        let _ = app.handle_key(key_event(Named::Delete));
        let left: Vec<_> = app.clipboard.items.iter().map(|i| &*i.content).collect();
        assert_eq!(left, ["new", "three", "one"]);
    }

    #[test]
    fn a_failed_save_keeps_the_script_form() {
        let mut app = test_app();
        let form = PaletteMode::AddScript(ScriptDraft {
            title: "Sync".to_string(),
            command: "rsync a b".to_string(),
            ..ScriptDraft::default()
        });
        app.mode = form.clone();
        let _ = app.update(Message::ScriptSaved {
            title: "Sync".to_string(),
            updated: false,
            result: Err("disk full".to_string()),
        });
        assert_eq!(app.mode, form);
        let toast = app.toast.as_ref().expect("toast shown");
        assert!(toast.is_error);
        assert!(toast.text.contains("disk full"));
    }

    #[tokio::test]
    async fn an_argument_typed_while_another_script_runs_is_kept() {
        let mut app = test_app();
        let _cancelled = start_running(&mut app, "Backup", false);
        let form = PaletteMode::ScriptArg {
            script: script(&app.dir, "Alpha"),
            input: "photos".to_string(),
        };
        app.mode = form.clone();
        let _ = app.update(Message::ScriptArgSubmit);
        assert_eq!(app.mode, form);
        assert_eq!(app.script_run.as_ref().expect("running").title, "Backup");
    }

    #[test]
    fn losing_focus_hides_the_launcher_but_not_a_half_written_form() {
        let mut app = test_app();
        app.config.close_on_blur = true;
        app.opened_at = Instant::now().checked_sub(Duration::from_secs(5));
        let id = app.window_id.expect("open");
        app.mode = PaletteMode::AddScript(ScriptDraft::default());
        let _ = app.update(Message::WindowUnfocused(id));
        assert_eq!(app.window_id, Some(id));
        app.mode = PaletteMode::Search;
        let _ = app.update(Message::WindowUnfocused(id));
        assert!(app.window_id.is_none());
    }

    #[test]
    fn output_of_an_earlier_script_stays_out_of_the_new_log() {
        let mut app = test_app();
        let _first = start_running(&mut app, "Backup", false);
        let old = app.script_run_seq;
        let _second = start_running(&mut app, "Sync", false);
        let new = app.script_run_seq;
        for ev in [
            ScriptEvent::Output("old line\n".to_string()),
            ScriptEvent::Finished {
                success: false,
                error: None,
            },
        ] {
            let _ = app.update(Message::External(ExternalEvent::Script(old, ev)));
        }
        let _ = app.update(Message::External(ExternalEvent::Script(
            new,
            ScriptEvent::Output("new line\n".to_string()),
        )));
        let run = app.script_run.as_ref().expect("running");
        assert!(run.running);
        assert_eq!(run.format_full_output().trim(), "new line");
    }

    #[tokio::test]
    async fn enter_opens_the_highlighted_row_below_an_instant_result() {
        let mut app = test_app();
        let mut wanted = script(&app.dir, "10 km in mi");
        wanted.needs_arg = true;
        app.scripts = vec![wanted.clone()];
        app.filter = SearchFilter::All;
        let _ = app.update(Message::QueryChanged("10 km in mi".to_string()));
        assert!(app.instant_result.is_some());
        assert_eq!(app.cached_results.len(), 1);
        for key in [Named::ArrowDown, Named::Enter] {
            let _ = app.handle_key(key_event(key));
        }
        assert!(matches!(&app.mode, PaletteMode::ScriptArg { script, .. } if *script == wanted));
    }

    #[test]
    fn hiding_before_the_delayed_window_opens_keeps_it_hidden() {
        let mut app = test_app();
        app.window_id = None;
        app.clipboard_live = false;
        let _ = app.on_ipc(IpcCommand::Show);
        assert!(app.open_pending && app.window_id.is_none());
        let _ = app.on_ipc(IpcCommand::Hide);
        let _ = app.update(Message::OpenWindow);
        assert!(app.window_id.is_none());
        let _ = app.on_ipc(IpcCommand::Show);
        let _ = app.update(Message::OpenWindow);
        assert!(app.window_id.is_some());
    }

    #[test]
    fn a_copy_made_while_the_clipboard_is_read_is_not_missed() {
        let mut app = test_app();
        for _ in 0..2 {
            let _ = app.update(Message::ClipboardPollTick);
        }
        for reads_again in [true, false] {
            let _ = app.update(Message::ClipboardPolled(PolledClipboard::Unchanged));
            assert_eq!(app.clipboard_poll_busy, reads_again);
        }
    }

    #[test]
    fn a_taken_shortcut_is_refused_and_escape_only_ends_the_recording() {
        let mut app = test_app();
        app.recording_keybind = Some(KeybindTarget::EditScript);
        let before = app.config.clone();
        let _ = app.handle_key(key_event(Named::Tab));
        assert_eq!(app.config, before);
        let toast = app.toast.as_ref().expect("toast shown");
        assert!(toast.is_error);
        assert!(toast.text.contains("already bound"));
        assert_eq!(app.recording_keybind, Some(KeybindTarget::EditScript));
        let _ = app.handle_key(key_event(Named::Escape));
        assert!(app.recording_keybind.is_none());
        assert!(app.window_id.is_some());
    }

    #[tokio::test]
    async fn delete_edits_the_typed_filter_and_not_the_history() {
        let mut app = test_app();
        let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(
            "one".to_string(),
        )));
        let _ = app.switch_mode(PaletteMode::Clipboard);
        let search = app.search_input_id.clone();
        let _ = press(
            &mut app,
            Some(&search),
            Key::Character("o".into()),
            Modifiers::empty(),
        );
        assert_eq!(app.query, "o");
        let _ = press(
            &mut app,
            Some(&search),
            Key::Named(Named::Delete),
            Modifiers::empty(),
        );
        assert_eq!(app.clipboard.items.len(), 1);
        let _ = press(
            &mut app,
            Some(&search),
            Key::Named(Named::Delete),
            Modifiers::CTRL,
        );
        assert!(app.clipboard.items.is_empty());
    }

    #[test]
    fn a_typed_answer_goes_to_the_running_script_once() {
        let mut app = test_app();
        let _cancelled = start_running(&mut app, "Upgrade", true);
        let (tx, mut answers) = mpsc::unbounded_channel();
        app.script_run.as_mut().expect("running").stdin = Some(tx);
        let field = app.script_stdin_id.clone();
        for key in [Key::Character("y".into()), Key::Named(Named::Enter)] {
            let _ = press(&mut app, Some(&field), key, Modifiers::empty());
        }
        assert_eq!(answers.try_recv().ok().as_deref(), Some(&b"y\n"[..]));
        assert!(answers.try_recv().is_err());
        assert!(app.query.is_empty());
        assert!(
            app.script_run
                .as_ref()
                .is_some_and(|run| run.input.is_empty())
        );
    }

    #[tokio::test]
    async fn copied_text_is_still_there_after_a_restart() {
        let mut app = test_app();
        let _ = app.update(Message::ClipboardPolled(PolledClipboard::Text(
            "keep me".to_string(),
        )));
        tokio::time::timeout(Duration::from_secs(10), async {
            while !app.clipboard_path.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("history is saved");
        assert_eq!(app_in(&app.dir).clipboard.items[0].content, "keep me");
    }

    #[test]
    fn a_toast_that_waits_for_the_window_expires_only_after_it_is_shown() {
        let later = Instant::now() + Duration::from_secs(60);
        assert!(Toast::new("Copied".to_string(), false, false).has_expired(later));

        let mut waiting = Toast::new("Backup failed".to_string(), true, true);
        assert!(!waiting.has_expired(later));
        waiting.start_timer();
        assert!(!waiting.has_expired(Instant::now()));
        assert!(waiting.has_expired(later));
    }
}
