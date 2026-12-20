pub mod model;
mod view;

use crate::icons::{self, IconCache};
use crate::theme::{self, Palette};
use crate::tray::TrayEvent;
use fletch_core::apps::{self, AppEntry};
use fletch_core::bangs::{self, BangMatch};
use fletch_core::calc::{self, InstantResult};
use fletch_core::clipboard::{self, ClipboardHistory, ClipboardItem, ClipboardKind};
use fletch_core::config::{Config, ThemeMode};
use fletch_core::files::{self, FileEntry};
use fletch_core::frecency::FrecencyStore;
use fletch_core::ipc::{self, IpcCommand};
use fletch_core::scripts::{self, ScriptCommand, ScriptEvent, ScriptMode, TerminalBuffer};
use fletch_core::system::{self, MediaInfo, SystemActionKind, SystemCommand};
use fletch_core::windows::{self, WindowEntry};
use iced::futures::channel::mpsc as futures_mpsc;
use iced::futures::{SinkExt, Stream};
use iced::keyboard::{self, Key, key::Named};
use iced::time::{self, Duration};
use iced::widget::{
    Id, operation,
    scrollable::{AbsoluteOffset, RelativeOffset},
};
use iced::{Element, Subscription, Task, Theme, stream, window};
use model::{PaletteMode, RankedItem, SearchFilter, SearchItem, rank_results};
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
const SEARCH_LIST_PAD_Y: f32 = 4.0;
const CLIP_LIST_PAD_Y: f32 = 2.0;
const BLUR_GRACE_MS: u128 = 350;
const TOAST_TTL_SECS: u64 = 3;
const MAX_CACHED_ICONS: usize = 128;
const MAX_SCRIPT_LOG_LINES: usize = 500;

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
}

#[derive(Debug, Clone)]
pub enum ExternalEvent {
    Ipc(IpcCommand),
    Tray(TrayEvent),
    Script(u64, ScriptEvent),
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
    CopyText(String, String),
    SetThemeMode(ThemeMode),
    SetAccentHex(String),
    ToggleCloseOnBlur,
    ToggleStartInTray,
    ReloadIndex,
    AppsLoaded(Vec<AppEntry>),
    WindowsLoaded(Vec<WindowEntry>),
    FilesLoaded(Vec<FileEntry>),
    ScriptsLoaded(Vec<ScriptCommand>),
    MediaLoaded(Option<MediaInfo>),
    IconsLoaded(Vec<icons::LoadedIcon>),
    ClipboardPollTick,
    ClipboardPolled {
        text: Option<String>,
        image: Option<(Vec<u8>, u32, u32)>,
    },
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
    pub(super) frecency: FrecencyStore,
    pub(super) clipboard: ClipboardHistory,
    pub(super) apps: Vec<AppEntry>,
    pub(super) windows: Vec<WindowEntry>,
    pub(super) files: Vec<FileEntry>,
    pub(super) scripts: Vec<ScriptCommand>,
    pub(super) system_commands: Vec<SystemCommand>,
    pub(super) media_info: Option<MediaInfo>,
    pub(super) icon_cache: IconCache,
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
    pub(super) system_dark: bool,
    pub(super) search_input_id: Id,
    pub(super) script_arg_input_id: Id,
    pub(super) add_script_title_id: Id,
    pub(super) results_scroll_id: Id,
    pub(super) script_log_scroll_id: Id,
    pub(super) script_stdin_id: Id,
    pub(super) script_run: Option<ScriptRunState>,
    script_run_seq: u64,
    ext_tx: mpsc::UnboundedSender<ExternalEvent>,
    pub(super) selection_y: f32,
    selection_target_y: f32,
    scroll_y: f32,
    scroll_target_y: f32,
    programmatic_scroll: Option<(f32, f32)>,
    results_viewport_h: Option<f32>,
    last_frame: Option<Instant>,
    last_polled_clip_id: Option<String>,
}

impl App {
    pub fn boot(start_hidden: bool, initial_mode: PaletteMode) -> (Self, Task<Message>) {
        let config = Config::load();
        let frecency = FrecencyStore::load();
        let clipboard = ClipboardHistory::load();
        let system_commands = system::builtin_system_commands(None);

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
        #[cfg(target_os = "linux")]
        tokio::spawn(async move {
            let _ = ipc::serve(ipc::socket_path(), ipc_tx_server).await;
        });
        #[cfg(target_os = "windows")]
        tokio::spawn(async move {
            let _ = ipc::serve(ipc::port_file_path(), ipc_tx_server).await;
        });

        // Wire Windows global hotkey (no-op on Linux where compositors bind `fletch --toggle`).
        crate::hotkey::start(ipc_tx);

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
            frecency,
            clipboard,
            apps: Vec::new(),
            windows: Vec::new(),
            files: Vec::new(),
            scripts: Vec::new(),
            system_commands,
            media_info: None,
            icon_cache: IconCache::default(),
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
            system_dark: true,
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
        };

        let mut tasks = vec![
            Task::perform(
                async {
                    tokio::task::spawn_blocking(apps::discover_apps)
                        .await
                        .unwrap_or_default()
                },
                Message::AppsLoaded,
            ),
            Task::perform(
                async {
                    tokio::task::spawn_blocking(scripts::discover_scripts)
                        .await
                        .unwrap_or_default()
                },
                Message::ScriptsLoaded,
            ),
            app.spawn_file_index(),
            Task::perform(
                async {
                    tokio::task::spawn_blocking(windows::list_windows)
                        .await
                        .unwrap_or_default()
                },
                Message::WindowsLoaded,
            ),
            Task::perform(system::query_active_media(), Message::MediaLoaded),
        ];

        if !start_hidden {
            tasks.push(app.show_window(Some(initial_mode)));
        }

        (app, Task::batch(tasks))
    }

    pub fn title(&self, _id: window::Id) -> String {
        "Fletch".to_string()
    }

    pub fn theme(&self, _id: window::Id) -> Theme {
        theme::resolve_theme(self.config.theme, self.system_dark, &self.config.accent_hex).0
    }

    pub(super) fn palette(&self) -> Palette {
        theme::resolve_theme(self.config.theme, self.system_dark, &self.config.accent_hex).1
    }

    fn is_scroll_animating(&self) -> bool {
        (self.scroll_y - self.scroll_target_y).abs() > 0.25
    }

    fn track_programmatic_scroll(&mut self, from_y: f32, to_y: f32) {
        let lo = from_y.min(to_y).max(0.0);
        let hi = from_y.max(to_y).max(0.0);
        self.programmatic_scroll = Some(match self.programmatic_scroll {
            Some((prev_lo, prev_hi)) => (prev_lo.min(lo), prev_hi.max(hi)),
            None => (lo, hi),
        });
    }

    fn is_animating(&self) -> bool {
        self.window_id.is_some()
            && matches!(self.mode, PaletteMode::Search | PaletteMode::Clipboard)
            && ((self.selection_y - self.selection_target_y).abs() > 0.25
                || self.is_scroll_animating())
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            external_subscription(),
            time::every(Duration::from_millis(1_200)).map(|_| Message::ClipboardPollTick),
            time::every(Duration::from_millis(500)).map(|_| Message::ToastTick),
            window::close_requests().map(Message::CloseRequested),
            window::close_events().map(Message::WindowClosed),
            iced::system::theme_changes().map(Message::SystemThemeChanged),
            iced::event::listen_with(|event, _status, _id| match event {
                iced::Event::Keyboard(ev @ keyboard::Event::KeyPressed { .. }) => {
                    Some(Message::KeyPressed(ev))
                }
                _ => None,
            }),
            window::events().filter_map(|(id, ev)| match ev {
                window::Event::Unfocused => Some(Message::WindowUnfocused(id)),
                _ => None,
            }),
        ];
        if self.is_animating() {
            subs.push(window::frames().map(Message::AnimationFrame));
        }
        Subscription::batch(subs)
    }

    pub(super) fn has_instant_card(&self) -> bool {
        self.instant_result.is_some() || self.bang_match.is_some() || self.direct_url.is_some()
    }

    pub(super) fn filtered_clipboard(&self) -> Vec<&ClipboardItem> {
        let q = self.query.trim().to_lowercase();
        self.clipboard
            .items
            .iter()
            .filter(|item| {
                if q.is_empty() {
                    return true;
                }
                item.content.to_lowercase().contains(&q) || item.preview.to_lowercase().contains(&q)
            })
            .collect()
    }

    fn total_selectable(&self) -> usize {
        match self.mode {
            PaletteMode::Search => self.cached_results.len() + usize::from(self.has_instant_card()),
            PaletteMode::Clipboard => self.filtered_clipboard().len(),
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
        if self.selected_index > max_idx {
            self.selected_index = max_idx;
        }
    }

    fn sync_selection_target(&mut self, snap: bool) -> Task<Message> {
        let (list_idx, item_count, row_h, pitch, pad_y, viewport_h) = match self.mode {
            PaletteMode::Search => {
                let has_instant = self.has_instant_card();
                if has_instant && self.selected_index == 0 {
                    self.selection_target_y = 0.0;
                    self.scroll_target_y = 0.0;
                    if snap {
                        self.track_programmatic_scroll(self.scroll_y, 0.0);
                        self.selection_y = 0.0;
                        self.scroll_y = 0.0;
                        self.last_frame = None;
                        return operation::scroll_to(
                            self.results_scroll_id.clone(),
                            AbsoluteOffset {
                                x: Some(0.0),
                                y: Some(0.0),
                            },
                        );
                    } else if self.scroll_y > 0.25 {
                        self.track_programmatic_scroll(self.scroll_y, 0.0);
                    }
                    return Task::none();
                }
                let idx = self.selected_index.saturating_sub(usize::from(has_instant));
                let scripts_bar_h = if self.filter == SearchFilter::Scripts {
                    34.0
                } else {
                    0.0
                };
                let instant_h = if has_instant { 74.0 } else { 0.0 };
                let drawer_h = match &self.script_run {
                    Some(r) if r.interactive && r.running => 234.0,
                    Some(_) => 190.0,
                    None => 0.0,
                };
                let fallback_vh = (364.0_f32 - scripts_bar_h - instant_h - drawer_h).max(90.0);
                let vh = self.results_viewport_h.unwrap_or(fallback_vh);
                (
                    idx,
                    self.cached_results.len(),
                    ROW_HEIGHT,
                    ROW_PITCH,
                    SEARCH_LIST_PAD_Y,
                    vh,
                )
            }
            PaletteMode::Clipboard => {
                let vh = self.results_viewport_h.unwrap_or(356.0);
                (
                    self.selected_index,
                    self.filtered_clipboard().len(),
                    CLIP_ROW_HEIGHT,
                    CLIP_ROW_PITCH,
                    CLIP_LIST_PAD_Y,
                    vh,
                )
            }
            _ => return Task::none(),
        };

        self.selection_target_y = list_idx as f32 * pitch;
        self.scroll_target_y = compute_scroll_target(
            self.scroll_target_y,
            list_idx,
            item_count,
            row_h,
            pitch,
            pad_y,
            viewport_h,
        );

        if snap {
            self.track_programmatic_scroll(self.scroll_y, self.scroll_target_y);
            self.selection_y = self.selection_target_y;
            self.scroll_y = self.scroll_target_y;
            self.last_frame = None;
            operation::scroll_to(
                self.results_scroll_id.clone(),
                AbsoluteOffset {
                    x: Some(0.0),
                    y: Some(self.scroll_y),
                },
            )
        } else {
            if self.is_scroll_animating() {
                self.track_programmatic_scroll(self.scroll_y, self.scroll_target_y);
            }
            Task::none()
        }
    }

    fn spawn_file_index(&mut self) -> Task<Message> {
        self.loading_files = true;
        let roots = self.config.file_search_roots.clone();
        let max_files = self.config.max_indexed_files;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || files::index_files(&roots, max_files))
                    .await
                    .unwrap_or_default()
            },
            Message::FilesLoaded,
        )
    }

    fn ensure_visible_icons(&mut self) -> Task<Message> {
        let mut to_load = Vec::new();
        for ranked in &self.cached_results {
            if let SearchItem::App(app) = &ranked.item
                && let Some(path) = &app.icon_path
                && self.icon_cache.needs_load(path)
                && !to_load.contains(path)
            {
                to_load.push(path.clone());
            }
        }
        if to_load.is_empty() {
            return Task::none();
        }
        self.icon_cache.mark_pending(&to_load);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    to_load
                        .into_iter()
                        .map(|path| {
                            let data = icons::load_icon_rgba(&path, 56);
                            (path, data)
                        })
                        .collect()
                })
                .await
                .unwrap_or_default()
            },
            Message::IconsLoaded,
        )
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
            self.results_viewport_h = None;
            self.programmatic_scroll = None;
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

        let refresh_tasks = Task::batch([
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
        ]);

        let focus_id = match self.mode {
            PaletteMode::ScriptArg { .. } => self.script_arg_input_id.clone(),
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

    fn hide_window(&mut self) -> Task<Message> {
        self.opened_at = None;
        self.programmatic_scroll = None;
        self.icon_cache.trim_if_large(MAX_CACHED_ICONS);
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

    fn record_use(&mut self, id: &str) {
        self.frecency.record(id);
        let snap = self.frecency.clone();
        tokio::spawn(async move {
            let _ = tokio::task::spawn_blocking(move || snap.save()).await;
        });
    }

    fn save_config(&self) {
        let snap = self.config.clone();
        tokio::spawn(async move {
            let _ = tokio::task::spawn_blocking(move || snap.save()).await;
        });
    }

    fn save_clipboard(&self) {
        let snap = self.clipboard.clone();
        tokio::spawn(async move {
            let _ = tokio::task::spawn_blocking(move || snap.save()).await;
        });
    }

    fn activate_instant(&mut self) -> Task<Message> {
        if let Some(res) = &self.instant_result {
            let value = res.copy_value.clone();
            let display = res.display.clone();
            return self.copy_and_toast(value, format!("Copied {display}"), true);
        }
        if let Some(bang) = &self.bang_match {
            let url = bang.url.clone();
            let name = bang.name.clone();
            let hide = self.hide_window();
            let open = Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || bangs::open_url(&url))
                        .await
                        .map_err(|e| e.to_string())?
                        .map(|()| Some(format!("Opened {name}")))
                        .map_err(|e| e.to_string())
                },
                Message::ActionCompleted,
            );
            return Task::batch([open, hide]);
        }
        if let Some(url) = &self.direct_url {
            let url = url.clone();
            let hide = self.hide_window();
            let open = Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || bangs::open_url(&url))
                        .await
                        .map_err(|e| e.to_string())?
                        .map(|()| None)
                        .map_err(|e| e.to_string())
                },
                Message::ActionCompleted,
            );
            return Task::batch([open, hide]);
        }
        Task::none()
    }

    fn copy_and_toast(&mut self, value: String, toast_msg: String, hide: bool) -> Task<Message> {
        let task = Task::perform(
            async move {
                tokio::task::spawn_blocking(move || clipboard::write_os_text(&value))
                    .await
                    .map_err(|e| e.to_string())?
                    .map(|()| Some(toast_msg))
                    .map_err(|e| e.to_string())
            },
            Message::ActionCompleted,
        );
        if hide {
            Task::batch([task, self.hide_window()])
        } else {
            task
        }
    }

    fn activate_result(&mut self, idx: usize) -> Task<Message> {
        let Some(ranked) = self.cached_results.get(idx).cloned() else {
            return Task::none();
        };
        if let Some(frec_id) = ranked.item.frecency_id() {
            self.record_use(&frec_id);
        }

        match ranked.item {
            SearchItem::App(app) => {
                let hide = self.hide_window();
                let launch = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || apps::launch_app(&app))
                            .await
                            .map_err(|e| e.to_string())?
                            .map(|()| None)
                            .map_err(|e| e.to_string())
                    },
                    Message::ActionCompleted,
                );
                Task::batch([launch, hide])
            }
            SearchItem::Window(win) => {
                let hide = self.hide_window();
                let focus = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || windows::focus_window(&win))
                            .await
                            .map_err(|e| e.to_string())?
                            .map(|()| None)
                            .map_err(|e| e.to_string())
                    },
                    Message::ActionCompleted,
                );
                Task::batch([focus, hide])
            }
            SearchItem::System(cmd) => {
                let action = cmd.action;
                let hide = !matches!(
                    action,
                    SystemActionKind::MediaPlayPause
                        | SystemActionKind::MediaNext
                        | SystemActionKind::MediaPrevious
                );
                let label = cmd.name;
                let run = Task::perform(
                    async move {
                        match action {
                            SystemActionKind::MediaPlayPause
                            | SystemActionKind::MediaNext
                            | SystemActionKind::MediaPrevious => {
                                if system::control_media(action).await.is_ok() {
                                    Ok(Some(label))
                                } else {
                                    tokio::task::spawn_blocking(move || {
                                        system::execute_system_action(action)
                                    })
                                    .await
                                    .map_err(|e| e.to_string())?
                                    .map(|()| Some(label))
                                    .map_err(|e| e.to_string())
                                }
                            }
                            _ => tokio::task::spawn_blocking(move || {
                                system::execute_system_action(action)
                            })
                            .await
                            .map_err(|e| e.to_string())?
                            .map(|()| None)
                            .map_err(|e| e.to_string()),
                        }
                    },
                    Message::ActionCompleted,
                );
                if hide {
                    Task::batch([run, self.hide_window()])
                } else {
                    Task::batch([
                        run,
                        Task::perform(system::query_active_media(), Message::MediaLoaded),
                    ])
                }
            }
            SearchItem::Script(script) => {
                if script.needs_arg {
                    self.mode = PaletteMode::ScriptArg {
                        script,
                        input: String::new(),
                    };
                    return operation::focus(self.script_arg_input_id.clone());
                }
                self.run_script(script, None)
            }
            SearchItem::Snippet(snippet) => {
                let template = snippet.content;
                let name = snippet.name;
                let hide = self.hide_window();
                let task = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            let clip = clipboard::read_os_text().unwrap_or_default();
                            let expanded = scripts::expand_snippet(&template, &clip);
                            clipboard::write_os_text(&expanded)
                        })
                        .await
                        .map_err(|e| e.to_string())?
                        .map(|()| Some(format!("Copied snippet \"{name}\"")))
                        .map_err(|e| e.to_string())
                    },
                    Message::ActionCompleted,
                );
                Task::batch([task, hide])
            }
            SearchItem::File(file) => {
                let path = file.path;
                let hide = self.hide_window();
                let open = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || files::open_path(&path))
                            .await
                            .map_err(|e| e.to_string())?
                            .map(|()| None)
                            .map_err(|e| e.to_string())
                    },
                    Message::ActionCompleted,
                );
                Task::batch([open, hide])
            }
            SearchItem::OpenMode { target, .. } => {
                self.mode = target;
                self.query.clear();
                self.selected_index = 0;
                self.results_viewport_h = None;
                self.programmatic_scroll = None;
                let snap = self.sync_selection_target(true);
                Task::batch([snap, operation::focus(self.search_input_id.clone())])
            }
        }
    }

    fn run_script(&mut self, script: ScriptCommand, arg: Option<String>) -> Task<Message> {
        if script.mode == ScriptMode::Silent {
            let script_clone = script.clone();
            let title = script.title.clone();
            self.set_toast(format!("Running {title}…"), false);
            return Task::perform(
                async move {
                    scripts::run_script(&script_clone, arg.as_deref())
                        .await
                        .map_err(|e| e.to_string())
                },
                move |result| Message::SilentScriptFinished {
                    title: title.clone(),
                    result,
                },
            );
        }

        // Cancel any previous running script before starting a new one.
        if let Some(prev) = self.script_run.take()
            && let Some(cancel) = prev.cancel
        {
            let _ = cancel.send(());
        }

        let interactive = script.mode == ScriptMode::Interactive;
        match scripts::spawn_script_stream(&script, arg.as_deref()) {
            Ok(mut stream) => {
                self.script_run_seq = self.script_run_seq.wrapping_add(1);
                let run_id = self.script_run_seq;
                let tx = self.ext_tx.clone();
                tokio::spawn(async move {
                    while let Some(ev) = stream.events.recv().await {
                        if tx.send(ExternalEvent::Script(run_id, ev)).is_err() {
                            break;
                        }
                    }
                });
                self.script_run = Some(ScriptRunState {
                    run_id,
                    title: script.title,
                    terminal: TerminalBuffer::new(MAX_SCRIPT_LOG_LINES),
                    running: true,
                    interactive,
                    input: String::new(),
                    mask_input: false,
                    stdin: stream.stdin,
                    success: None,
                    error: None,
                    cancel: Some(stream.cancel),
                });
                self.mode = PaletteMode::Search;
                self.results_viewport_h = None;
                self.programmatic_scroll = None;
                let snap = self.sync_selection_target(true);
                if interactive {
                    Task::batch([snap, operation::focus(self.script_stdin_id.clone())])
                } else {
                    snap
                }
            }
            Err(err) => {
                self.set_toast(format!("Script error: {err}"), true);
                Task::none()
            }
        }
    }

    fn handle_key(&mut self, event: keyboard::Event) -> Task<Message> {
        let keyboard::Event::KeyPressed { key, modifiers, .. } = event else {
            return Task::none();
        };

        if modifiers.control() && matches!(&key, Key::Character(c) if c.as_str() == ",") {
            self.mode = PaletteMode::Settings;
            self.query.clear();
            return Task::none();
        }

        // Toggle Clipboard History via Alt+V, Alt+C, or Ctrl+Shift+V.
        if let Key::Character(ref c) = key {
            let lower = c.to_ascii_lowercase();
            let toggle_clip = (modifiers.alt() && matches!(lower.as_str(), "v" | "c"))
                || (modifiers.control() && modifiers.shift() && lower == "v");
            if toggle_clip {
                self.mode = if self.mode == PaletteMode::Clipboard {
                    PaletteMode::Search
                } else {
                    PaletteMode::Clipboard
                };
                self.query.clear();
                self.selected_index = 0;
                if self.mode == PaletteMode::Search {
                    self.recompute_search();
                }
                return operation::focus(self.search_input_id.clone());
            }

            // Quick-paste items 1..9 in Clipboard mode via Alt+1..Alt+9.
            if self.mode == PaletteMode::Clipboard
                && modifiers.alt()
                && lower.len() == 1
                && let Some(digit) = lower.chars().next().and_then(|ch| ch.to_digit(10))
                && (1..=9).contains(&digit)
            {
                let idx = (digit - 1) as usize;
                if let Some(id) = self
                    .filtered_clipboard()
                    .get(idx)
                    .map(|item| item.id.clone())
                {
                    return self.update(Message::ClipboardSelect(id));
                }
            }
        }

        match key {
            Key::Named(Named::Escape) => return self.update(Message::Back),
            Key::Named(Named::Tab) if self.mode == PaletteMode::Search => {
                self.filter = self.filter.next();
                self.selected_index = 0;
                self.results_viewport_h = None;
                self.programmatic_scroll = None;
                self.recompute_search();
                let snap = self.sync_selection_target(true);
                return Task::batch([self.ensure_visible_icons(), snap]);
            }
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
                    .filtered_clipboard()
                    .get(self.selected_index)
                    .map(|i| i.id.clone())
                {
                    return self.update(Message::ClipboardDelete(id));
                }
            }
            Key::Character(ref c)
                if self.mode == PaletteMode::Search
                    && modifiers.control()
                    && matches!(c.as_str(), "e" | "E") =>
            {
                let offset = usize::from(self.has_instant_card());
                if self.selected_index >= offset
                    && let Some(ranked) = self.cached_results.get(self.selected_index - offset)
                    && let SearchItem::Script(script) = &ranked.item
                {
                    let script = script.clone();
                    return self.update(Message::OpenEditScript(script));
                }
            }
            Key::Named(Named::Delete)
                if self.mode == PaletteMode::Search && modifiers.control() =>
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
            }
            Key::Named(Named::Enter) => {
                if self.mode == PaletteMode::Search
                    && self
                        .script_run
                        .as_ref()
                        .is_some_and(|r| r.running && r.interactive)
                {
                    return Task::none();
                }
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
        self.sync_selection_target(false)
    }

    fn handle_enter(&mut self, ctrl: bool) -> Task<Message> {
        match self.mode.clone() {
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
                let Some(item) = self
                    .filtered_clipboard()
                    .get(self.selected_index)
                    .cloned()
                    .cloned()
                else {
                    return Task::none();
                };
                if ctrl {
                    self.update(Message::ClipboardTogglePin(item.id))
                } else {
                    self.update(Message::ClipboardSelect(item.id))
                }
            }
            PaletteMode::ScriptArg { .. } => self.update(Message::ScriptArgSubmit),
            _ => Task::none(),
        }
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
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
                IpcCommand::Quit => iced::exit(),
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
                TrayEvent::Quit => iced::exit(),
            },
            Message::External(ExternalEvent::Script(run_id, ev)) => {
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
                    }
                    ScriptEvent::Finished { success, error } => {
                        let was_interactive = run.interactive;
                        run.running = false;
                        run.stdin = None;
                        run.mask_input = false;
                        run.success = Some(success);
                        run.error = error;
                        run.cancel = None;
                        if was_interactive {
                            self.results_viewport_h = None;
                            self.programmatic_scroll = None;
                        }
                    }
                }
                operation::snap_to(self.script_log_scroll_id.clone(), RelativeOffset::END)
            }
            Message::WindowOpened(id) => {
                self.window_id = Some(id);
                self.opened_at = Some(Instant::now());
                let focus_id = match self.mode {
                    PaletteMode::ScriptArg { .. } => self.script_arg_input_id.clone(),
                    _ => self.search_input_id.clone(),
                };
                Task::batch([window::gain_focus(id), operation::focus(focus_id)])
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
                Task::none()
            }
            Message::KeyPressed(ev) => self.handle_key(ev),
            Message::QueryChanged(new_query) => {
                if self.mode == PaletteMode::Search && new_query.starts_with("cb ") {
                    self.mode = PaletteMode::Clipboard;
                    self.query = new_query.trim_start_matches("cb ").to_string();
                    self.selected_index = 0;
                    self.results_viewport_h = None;
                    self.programmatic_scroll = None;
                    return self.sync_selection_target(true);
                }
                self.query = new_query;
                self.selected_index = 0;
                if self.mode == PaletteMode::Search {
                    self.results_viewport_h = None;
                    self.programmatic_scroll = None;
                    self.recompute_search();
                    let snap = self.sync_selection_target(true);
                    return Task::batch([self.ensure_visible_icons(), snap]);
                }
                self.sync_selection_target(true)
            }
            Message::FilterSelected(filter) => {
                self.mode = PaletteMode::Search;
                self.filter = filter;
                self.selected_index = 0;
                self.results_viewport_h = None;
                self.programmatic_scroll = None;
                self.recompute_search();
                let snap = self.sync_selection_target(true);
                Task::batch([
                    self.ensure_visible_icons(),
                    snap,
                    operation::focus(self.search_input_id.clone()),
                ])
            }
            Message::ModeSelected(mode) => {
                self.mode = mode;
                self.query.clear();
                self.selected_index = 0;
                self.results_viewport_h = None;
                self.programmatic_scroll = None;
                if self.mode == PaletteMode::Search {
                    self.recompute_search();
                }
                let snap = self.sync_selection_target(true);
                Task::batch([snap, operation::focus(self.search_input_id.clone())])
            }
            Message::ActivateInstant => self.activate_instant(),
            Message::ActivateResult(idx) => self.activate_result(idx),
            Message::RevealFile(path) => {
                let hide = self.hide_window();
                let reveal = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || files::reveal_in_folder(&path))
                            .await
                            .map_err(|e| e.to_string())?
                            .map(|()| None)
                            .map_err(|e| e.to_string())
                    },
                    Message::ActionCompleted,
                );
                Task::batch([reveal, hide])
            }
            Message::ClipboardFocus(idx) => {
                let max_idx = self.filtered_clipboard().len().saturating_sub(1);
                self.selected_index = idx.min(max_idx);
                self.selection_target_y = self.selected_index as f32 * CLIP_ROW_PITCH;
                Task::none()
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
            Message::ClipboardSelect(id) => {
                let Some(item) = self.clipboard.items.iter().find(|i| i.id == id).cloned() else {
                    return Task::none();
                };
                self.last_polled_clip_id = Some(id);
                let hide = self.hide_window();
                let task = Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || match item.kind {
                            ClipboardKind::Text => clipboard::write_os_text(&item.content),
                            ClipboardKind::Image => {
                                if let Some(path) = item.image_path {
                                    clipboard::write_os_image_path(&path)
                                } else {
                                    Ok(())
                                }
                            }
                        })
                        .await
                        .map_err(|e| e.to_string())?
                        .map(|()| Some("Copied from history".to_string()))
                        .map_err(|e| e.to_string())
                    },
                    Message::ActionCompleted,
                );
                Task::batch([task, hide])
            }
            Message::ClipboardTogglePin(id) => {
                if self.clipboard.toggle_pin(&id) {
                    self.save_clipboard();
                    if let Some(new_idx) = self.filtered_clipboard().iter().position(|i| i.id == id)
                    {
                        self.selected_index = new_idx;
                        return self.sync_selection_target(false);
                    }
                }
                Task::none()
            }
            Message::ClipboardDelete(id) => {
                if self.clipboard.remove(&id) {
                    self.save_clipboard();
                    let max_idx = self.filtered_clipboard().len().saturating_sub(1);
                    if self.selected_index > max_idx {
                        self.selected_index = max_idx;
                    }
                    return self.sync_selection_target(true);
                }
                Task::none()
            }
            Message::ClipboardClearUnpinned => {
                self.clipboard.clear_unpinned();
                self.selected_index = 0;
                self.save_clipboard();
                self.set_toast("Cleared unpinned clipboard items", false);
                self.sync_selection_target(true)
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
            Message::OpenScriptFile(path) => Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || files::open_path(&path))
                        .await
                        .map_err(|e| e.to_string())?
                        .map(|()| None)
                        .map_err(|e| e.to_string())
                },
                Message::ActionCompleted,
            ),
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
                    self.results_viewport_h = None;
                    self.programmatic_scroll = None;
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
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            std::fs::create_dir_all(&dir)?;
                            files::open_path(&dir)
                        })
                        .await
                        .map_err(|e| e.to_string())?
                        .map(|()| None)
                        .map_err(|e| e.to_string())
                    },
                    Message::ActionCompleted,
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
            Message::CopyText(value, label) => self.copy_and_toast(value, label, false),
            Message::SetThemeMode(mode) => {
                self.config.theme = mode;
                self.save_config();
                Task::none()
            }
            Message::SetAccentHex(hex) => {
                self.config.accent_hex = hex;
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
                self.set_toast("Reloading apps, files & scripts…", false);
                Task::batch([
                    Task::perform(
                        async {
                            tokio::task::spawn_blocking(apps::discover_apps)
                                .await
                                .unwrap_or_default()
                        },
                        Message::AppsLoaded,
                    ),
                    Task::perform(
                        async {
                            tokio::task::spawn_blocking(scripts::discover_scripts)
                                .await
                                .unwrap_or_default()
                        },
                        Message::ScriptsLoaded,
                    ),
                    self.spawn_file_index(),
                    Task::perform(
                        async {
                            tokio::task::spawn_blocking(windows::list_windows)
                                .await
                                .unwrap_or_default()
                        },
                        Message::WindowsLoaded,
                    ),
                    Task::perform(system::query_active_media(), Message::MediaLoaded),
                ])
            }
            Message::AppsLoaded(apps) => {
                self.apps = apps;
                self.recompute_search();
                self.ensure_visible_icons()
            }
            Message::WindowsLoaded(windows) => {
                self.windows = windows;
                self.recompute_search();
                Task::none()
            }
            Message::FilesLoaded(files) => {
                self.files = files;
                self.loading_files = false;
                self.recompute_search();
                Task::none()
            }
            Message::ScriptsLoaded(scripts) => {
                self.scripts = scripts;
                self.recompute_search();
                Task::none()
            }
            Message::MediaLoaded(media) => {
                self.media_info = media;
                self.system_commands = system::builtin_system_commands(self.media_info.as_ref());
                self.recompute_search();
                Task::none()
            }
            Message::IconsLoaded(loaded) => {
                self.icon_cache.insert_loaded(loaded);
                Task::none()
            }
            Message::ClipboardPollTick => {
                if self.clipboard_poll_busy {
                    return Task::none();
                }
                self.clipboard_poll_busy = true;
                Task::perform(
                    async {
                        tokio::task::spawn_blocking(|| {
                            let text = clipboard::read_os_text();
                            let image = if text.is_none() {
                                clipboard::read_os_image()
                            } else {
                                None
                            };
                            (text, image)
                        })
                        .await
                        .unwrap_or((None, None))
                    },
                    |(text, image)| Message::ClipboardPolled { text, image },
                )
            }
            Message::ClipboardPolled { text, image } => {
                self.clipboard_poll_busy = false;
                let polled_id = if let Some(ref t) = text {
                    (!t.trim().is_empty()).then(|| clipboard::text_id(t))
                } else {
                    image.as_ref().map(|(rgba, _, _)| clipboard::image_id(rgba))
                };
                if polled_id == self.last_polled_clip_id {
                    return Task::none();
                }
                self.last_polled_clip_id = polled_id;
                let max_items = self.config.max_clipboard_items;
                let mut changed = false;
                if let Some(t) = text {
                    changed = self.clipboard.push_text(t, max_items);
                } else if let Some((rgba, w, h)) = image {
                    let dir = clipboard::clipboard_images_dir();
                    if let Ok(added) = self.clipboard.push_image_rgba(&rgba, w, h, &dir, max_items)
                    {
                        changed = added;
                    }
                }
                if changed {
                    self.save_clipboard();
                }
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
                self.results_viewport_h = None;
                self.programmatic_scroll = None;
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
                    return operation::focus(self.script_stdin_id.clone());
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
                if self.mode != PaletteMode::Search {
                    self.mode = PaletteMode::Search;
                    self.query.clear();
                    self.selected_index = 0;
                    self.results_viewport_h = None;
                    self.programmatic_scroll = None;
                    self.recompute_search();
                    let snap = self.sync_selection_target(true);
                    Task::batch([snap, operation::focus(self.search_input_id.clone())])
                } else if self.script_run.as_ref().is_some_and(|r| !r.running) {
                    self.script_run = None;
                    self.results_viewport_h = None;
                    self.programmatic_scroll = None;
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

fn reconcile_results_scrolled(
    scroll_y: &mut f32,
    scroll_target_y: &mut f32,
    results_viewport_h: &mut Option<f32>,
    programmatic_scroll: &mut Option<(f32, f32)>,
    offset_y: f32,
    viewport_h: f32,
) -> bool {
    let clamped = offset_y.max(0.0);
    let viewport_changed =
        viewport_h > 0.0 && results_viewport_h.is_none_or(|prev| (prev - viewport_h).abs() > 0.5);
    if viewport_h > 0.0 {
        *results_viewport_h = Some(viewport_h);
    }

    let is_echo =
        programmatic_scroll.is_some_and(|(lo, hi)| clamped >= lo - 2.0 && clamped <= hi + 2.0);
    if is_echo {
        if (*scroll_y - *scroll_target_y).abs() <= 0.25 {
            *scroll_y = clamped;
            *scroll_target_y = clamped;
            *programmatic_scroll = None;
            return false;
        }
        return viewport_changed;
    }

    *programmatic_scroll = None;
    *scroll_y = clamped;
    *scroll_target_y = clamped;
    false
}

fn compute_scroll_target(
    current_scroll: f32,
    list_idx: usize,
    item_count: usize,
    row_h: f32,
    pitch: f32,
    pad_y: f32,
    viewport_h: f32,
) -> f32 {
    if item_count == 0 {
        return 0.0;
    }
    let content_h = item_count as f32 * pitch - ROW_GAP + 2.0 * pad_y;
    let max_scroll = (content_h - viewport_h).max(0.0);
    let target_y = list_idx as f32 * pitch;
    let row_top = target_y;
    let row_bottom = target_y + row_h + 2.0 * pad_y;

    let mut next = current_scroll.clamp(0.0, max_scroll);
    if row_top < next {
        next = row_top;
    } else if row_bottom > next + viewport_h {
        next = (row_bottom - viewport_h).max(0.0);
    }
    next.clamp(0.0, max_scroll)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programmatic_scroll_ignores_echoes_until_settled_and_allows_manual_scroll() {
        let mut scroll_y = 0.0_f32;
        let mut scroll_target_y = 116.0_f32;
        let mut viewport_h = Some(364.0_f32);
        let mut programmatic_scroll = Some((0.0_f32, 116.0_f32));

        // Simulate intermediate on_scroll echoes emitted by operation::scroll_to.
        for echo in [11.0_f32, 25.0, 60.0] {
            let resync = reconcile_results_scrolled(
                &mut scroll_y,
                &mut scroll_target_y,
                &mut viewport_h,
                &mut programmatic_scroll,
                echo,
                364.0,
            );
            assert!(!resync);
            assert_eq!(scroll_target_y, 116.0);
            assert_eq!(scroll_y, 0.0);
            assert!(programmatic_scroll.is_some());
        }

        // Animation finishes at target; final echo settles and clears range.
        scroll_y = 116.0;
        let resync = reconcile_results_scrolled(
            &mut scroll_y,
            &mut scroll_target_y,
            &mut viewport_h,
            &mut programmatic_scroll,
            116.0,
            364.0,
        );
        assert!(!resync);
        assert_eq!(scroll_y, 116.0);
        assert_eq!(scroll_target_y, 116.0);
        assert!(programmatic_scroll.is_none());

        // Subsequent manual wheel scroll updates both scroll_y and scroll_target_y.
        let resync = reconcile_results_scrolled(
            &mut scroll_y,
            &mut scroll_target_y,
            &mut viewport_h,
            &mut programmatic_scroll,
            200.0,
            364.0,
        );
        assert!(!resync);
        assert_eq!(scroll_y, 200.0);
        assert_eq!(scroll_target_y, 200.0);
        assert!(programmatic_scroll.is_none());

        // Viewport change mid-scroll requests resync of target.
        scroll_y = 0.0;
        scroll_target_y = 116.0;
        programmatic_scroll = Some((0.0, 116.0));
        let resync = reconcile_results_scrolled(
            &mut scroll_y,
            &mut scroll_target_y,
            &mut viewport_h,
            &mut programmatic_scroll,
            20.0,
            350.0,
        );
        assert!(resync);
        assert_eq!(viewport_h, Some(350.0));
    }

    #[test]
    fn arrow_scroll_keeps_every_selected_row_inside_viewport() {
        let cases = [
            (ROW_HEIGHT, ROW_PITCH, SEARCH_LIST_PAD_Y, 364.0_f32),
            (CLIP_ROW_HEIGHT, CLIP_ROW_PITCH, CLIP_LIST_PAD_Y, 356.0_f32),
        ];
        for (row_h, pitch, pad_y, viewport_h) in cases {
            let mut scroll = 0.0;
            for idx in 0..12 {
                scroll = compute_scroll_target(scroll, idx, 12, row_h, pitch, pad_y, viewport_h);
                let top = pad_y + idx as f32 * pitch;
                let bottom = top + row_h;
                assert!(
                    top >= scroll - 0.01,
                    "idx {idx} clipped above: {top} < {scroll}"
                );
                assert!(
                    bottom <= scroll + viewport_h + 0.01,
                    "idx {idx} clipped below: {bottom} > {}",
                    scroll + viewport_h
                );
            }
            for idx in (0..12).rev() {
                scroll = compute_scroll_target(scroll, idx, 12, row_h, pitch, pad_y, viewport_h);
                let top = pad_y + idx as f32 * pitch;
                let bottom = top + row_h;
                assert!(
                    top >= scroll - 0.01,
                    "rev idx {idx} clipped above: {top} < {scroll}"
                );
                assert!(
                    bottom <= scroll + viewport_h + 0.01,
                    "rev idx {idx} clipped below: {bottom} > {}",
                    scroll + viewport_h
                );
            }
        }
    }
}
