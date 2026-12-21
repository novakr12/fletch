use super::model::{PaletteMode, SearchItem};
use super::{
    App, ExternalEvent, MAX_CACHED_CLIP_THUMBS, MAX_SCRIPT_LOG_LINES, Message, ScriptRunState,
};
use crate::icons;
use fletch_core::apps;
use fletch_core::bangs;
use fletch_core::clipboard::{self, ClipboardKind};
use fletch_core::files;
use fletch_core::scripts::{self, ScriptCommand, ScriptMode, TerminalBuffer};
use fletch_core::system::{self, SystemActionKind};
use fletch_core::windows;
use iced::Task;
use iced::widget::operation;
use std::fmt::Display;
use std::sync::{Arc, OnceLock};
use tokio::sync::Mutex as AsyncMutex;

const CLIP_THUMB_W: u32 = 64;
const CLIP_THUMB_H: u32 = 48;
const CLIP_PREVIEW_W: u32 = 340;
const CLIP_PREVIEW_H: u32 = 360;

fn save_lock(slot: &'static OnceLock<Arc<AsyncMutex<()>>>) -> Arc<AsyncMutex<()>> {
    slot.get_or_init(|| Arc::new(AsyncMutex::new(()))).clone()
}

fn frecency_save_lock() -> Arc<AsyncMutex<()>> {
    static LOCK: OnceLock<Arc<AsyncMutex<()>>> = OnceLock::new();
    save_lock(&LOCK)
}

fn config_save_lock() -> Arc<AsyncMutex<()>> {
    static LOCK: OnceLock<Arc<AsyncMutex<()>>> = OnceLock::new();
    save_lock(&LOCK)
}

fn clipboard_save_lock() -> Arc<AsyncMutex<()>> {
    static LOCK: OnceLock<Arc<AsyncMutex<()>>> = OnceLock::new();
    save_lock(&LOCK)
}

pub(super) fn blocking_action<F, E>(f: F, success_msg: Option<String>) -> Task<Message>
where
    F: FnOnce() -> Result<(), E> + Send + 'static,
    E: Display + Send + 'static,
{
    Task::perform(
        async move {
            tokio::task::spawn_blocking(f)
                .await
                .map_err(|e| e.to_string())?
                .map(|()| success_msg)
                .map_err(|e| e.to_string())
        },
        Message::ActionCompleted,
    )
}

impl App {
    pub(super) fn reload_all_tasks(&mut self) -> Vec<Task<Message>> {
        self.apps_refresh_busy = true;
        vec![
            Task::perform(
                async {
                    tokio::task::spawn_blocking(apps::discover_apps_with_fingerprint)
                        .await
                        .unwrap_or_default()
                },
                |(fp, apps)| Message::AppsLoaded(fp, apps),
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
        ]
    }

    pub(super) fn spawn_file_index(&mut self) -> Task<Message> {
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

    pub(super) fn ensure_visible_icons(&mut self) -> Task<Message> {
        let mut to_load = Vec::new();
        for ranked in &self.cached_results {
            if let SearchItem::App(app) = &ranked.item
                && let Some(path) = &app.icon_path
            {
                if self.icon_cache.needs_load(path) {
                    if !to_load.contains(path) {
                        to_load.push(path.clone());
                    }
                } else {
                    self.icon_cache.touch(path);
                }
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

    pub(super) fn ensure_clipboard_thumbnails(&mut self) -> Task<Message> {
        if self.mode != PaletteMode::Clipboard {
            return Task::none();
        }
        let mut to_load = Vec::new();
        for &idx in self
            .cached_clipboard_indices
            .iter()
            .take(MAX_CACHED_CLIP_THUMBS)
        {
            if let Some(item) = self.clipboard.items.get(idx)
                && item.kind == ClipboardKind::Image
                && let Some(path) = &item.image_path
            {
                if self.clip_thumbs.needs_load(path) {
                    if !to_load.contains(path) {
                        to_load.push(path.clone());
                    }
                } else {
                    self.clip_thumbs.touch(path);
                }
            }
        }
        if to_load.is_empty() {
            return Task::none();
        }
        self.clip_thumbs.mark_pending(&to_load);
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    to_load
                        .into_iter()
                        .map(|path| {
                            let data =
                                icons::load_clipboard_image_rgba(&path, CLIP_THUMB_W, CLIP_THUMB_H);
                            (path, data)
                        })
                        .collect()
                })
                .await
                .unwrap_or_default()
            },
            Message::ClipboardThumbsLoaded,
        )
    }

    pub(super) fn ensure_clipboard_preview(&mut self) -> Task<Message> {
        if self.mode != PaletteMode::Clipboard {
            return Task::none();
        }
        let selected = self
            .cached_clipboard_indices
            .get(self.selected_index)
            .and_then(|&i| self.clipboard.items.get(i));
        let Some(item) = selected else {
            self.clip_preview = None;
            self.clip_preview_pending = None;
            return Task::none();
        };
        if item.kind != ClipboardKind::Image {
            self.clip_preview = None;
            self.clip_preview_pending = None;
            return Task::none();
        }
        let Some(path) = item.image_path.clone() else {
            self.clip_preview = None;
            self.clip_preview_pending = None;
            return Task::none();
        };
        if self
            .clip_preview
            .as_ref()
            .is_some_and(|(cached_id, _)| cached_id == &item.id)
            || self.clip_preview_pending.as_deref() == Some(item.id.as_str())
        {
            return Task::none();
        }
        let id = item.id.clone();
        self.clip_preview_pending = Some(id.clone());
        Task::perform(
            async move {
                let data = tokio::task::spawn_blocking(move || {
                    icons::load_clipboard_image_rgba(&path, CLIP_PREVIEW_W, CLIP_PREVIEW_H)
                })
                .await
                .ok()
                .flatten();
                (id, data)
            },
            |(id, data)| Message::ClipboardPreviewLoaded { id, data },
        )
    }

    pub(super) fn record_use(&mut self, id: &str) {
        self.frecency.record(id);
        let snap = self.frecency.clone();
        let lock = frecency_save_lock();
        tokio::spawn(async move {
            let _guard = lock.lock().await;
            let _ = tokio::task::spawn_blocking(move || snap.save()).await;
        });
    }

    pub(super) fn save_config(&self) {
        let snap = self.config.clone();
        let lock = config_save_lock();
        tokio::spawn(async move {
            let _guard = lock.lock().await;
            let _ = tokio::task::spawn_blocking(move || snap.save()).await;
        });
    }

    pub(super) fn save_clipboard(&self) {
        let snap = self.clipboard.clone();
        let lock = clipboard_save_lock();
        tokio::spawn(async move {
            let _guard = lock.lock().await;
            let _ = tokio::task::spawn_blocking(move || snap.save()).await;
        });
    }

    pub(super) fn copy_and_toast(
        &mut self,
        value: String,
        toast_msg: String,
        hide: bool,
    ) -> Task<Message> {
        let task = blocking_action(move || clipboard::write_os_text(&value), Some(toast_msg));
        if hide {
            Task::batch([task, self.hide_window()])
        } else {
            task
        }
    }

    pub(super) fn activate_instant(&mut self) -> Task<Message> {
        if let Some(res) = &self.instant_result {
            let value = res.copy_value.clone();
            let display = res.display.clone();
            return self.copy_and_toast(value, format!("Copied {display}"), true);
        }
        if let Some(bang) = &self.bang_match {
            let url = bang.url.clone();
            let name = bang.name.clone();
            let hide = self.hide_window();
            let open = blocking_action(
                move || bangs::open_url(&url),
                Some(format!("Opened {name}")),
            );
            return Task::batch([open, hide]);
        }
        if let Some(url) = &self.direct_url {
            let url = url.clone();
            let hide = self.hide_window();
            let open = blocking_action(move || bangs::open_url(&url), None);
            return Task::batch([open, hide]);
        }
        Task::none()
    }

    pub(super) fn activate_result(&mut self, idx: usize) -> Task<Message> {
        let Some(ranked) = self.cached_results.get(idx).cloned() else {
            return Task::none();
        };
        if let Some(frec_id) = ranked.item.frecency_id() {
            self.record_use(&frec_id);
        }

        match ranked.item {
            SearchItem::App(app) => {
                let hide = self.hide_window();
                let launch = blocking_action(move || apps::launch_app(&app), None);
                Task::batch([launch, hide])
            }
            SearchItem::Window(win) => {
                let hide = self.hide_window();
                let focus = blocking_action(move || windows::focus_window(&win), None);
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
                if !hide {
                    let media_task = Task::perform(
                        async move {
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
                        },
                        Message::ActionCompleted,
                    );
                    let refresh = Task::perform(system::query_active_media(), Message::MediaLoaded);
                    return media_task.chain(refresh);
                }
                let run = blocking_action(move || system::execute_system_action(action), None);
                Task::batch([run, self.hide_window()])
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
                let task = blocking_action(
                    move || {
                        let clip = clipboard::read_os_text().unwrap_or_default();
                        let expanded = scripts::expand_snippet(&template, &clip);
                        clipboard::write_os_text(&expanded)
                    },
                    Some(format!("Copied snippet \"{name}\"")),
                );
                Task::batch([task, hide])
            }
            SearchItem::File(file) => {
                let path = file.path;
                let hide = self.hide_window();
                let open = blocking_action(move || files::open_path(&path), None);
                Task::batch([open, hide])
            }
            SearchItem::OpenMode { target, .. } => self.switch_mode(target),
        }
    }

    pub(super) fn run_script(
        &mut self,
        script: ScriptCommand,
        arg: Option<String>,
    ) -> Task<Message> {
        if script.mode == ScriptMode::Silent {
            let script_clone = script.clone();
            let title = script.title.clone();
            self.set_toast(format!("Running {title}…"), false);
            let switch_task = if self.mode != PaletteMode::Search {
                self.switch_mode(PaletteMode::Search)
            } else {
                Task::none()
            };
            let run_task = Task::perform(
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
            return Task::batch([switch_task, run_task]);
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
                    rendered_output: String::new(),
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
                self.reset_scroll_state();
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

    pub(super) fn quit_app(&mut self) -> Task<Message> {
        if let Some(run) = self.script_run.take()
            && let Some(cancel) = run.cancel
        {
            let _ = cancel.send(());
        }
        crate::tray::shutdown();
        crate::hotkey::shutdown();
        iced::exit()
    }
}
