use super::model::{Confirm, PaletteMode, SearchItem, confirmed};
use super::{App, ExternalEvent, MAX_CACHED_CLIP_THUMBS, Message, ScriptRunState};
use crate::icons;
use crate::keybinds::ParsedKeybinds;
use fletch_core::apps;
use fletch_core::bangs;
use fletch_core::clipboard::{self, ClipboardKind};
use fletch_core::files;
use fletch_core::scripts::{self, ScriptCommand, ScriptEvent, ScriptMode};
use fletch_core::system::{self, SystemActionKind};
use fletch_core::windows;
use iced::Task;
use iced::widget::operation;
use iced::widget::scrollable::RelativeOffset;
use std::fmt::Display;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;

const CLIP_THUMB_W: u32 = 64;
const CLIP_THUMB_H: u32 = 48;
const CLIP_PREVIEW_W: u32 = 340;
const CLIP_PREVIEW_H: u32 = 360;
const SCRIPT_OUTPUT_COALESCE: Duration = Duration::from_millis(25);
const SCRIPT_OUTPUT_MAX_COALESCE_BYTES: usize = 32 * 1024;

fn save_lock(slot: &'static OnceLock<Arc<AsyncMutex<()>>>) -> Arc<AsyncMutex<()>> {
    slot.get_or_init(|| Arc::new(AsyncMutex::new(()))).clone()
}

fn frecency_save_lock() -> Arc<AsyncMutex<()>> {
    static LOCK: OnceLock<Arc<AsyncMutex<()>>> = OnceLock::new();
    save_lock(&LOCK)
}

fn clipboard_save_lock() -> Arc<AsyncMutex<()>> {
    static LOCK: OnceLock<Arc<AsyncMutex<()>>> = OnceLock::new();
    save_lock(&LOCK)
}

pub(super) fn reload_scripts() -> Task<Message> {
    Task::perform(
        async {
            tokio::task::spawn_blocking(scripts::discover_scripts)
                .await
                .unwrap_or_default()
        },
        Message::ScriptsLoaded,
    )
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

pub(super) fn named_action<F, E>(failed: String, f: F, success_msg: Option<String>) -> Task<Message>
where
    F: FnOnce() -> Result<(), E> + Send + 'static,
    E: Display + Send + 'static,
{
    blocking_action(
        move || f().map_err(|err| format!("{failed}: {err}")),
        success_msg,
    )
}

pub(super) fn dropline_result(
    finished: std::io::Result<std::process::Output>,
) -> Result<(), String> {
    let output = finished.map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "Dropline CLI not found on PATH".to_owned()
        } else {
            format!("Dropline failed: {e}")
        }
    })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr.trim().lines().last().unwrap_or("it stopped early");
    let reason = reason.strip_prefix("error: ").unwrap_or(reason);
    Err(format!("Dropline failed: {reason}"))
}

pub(super) fn config_error_text(err: &std::io::Error) -> String {
    format!("config.json problem, settings are not saved: {err}")
}

impl App {
    pub(super) fn reload_all_tasks(&mut self) -> Vec<Task<Message>> {
        self.apps_refresh_busy = true;
        self.loading_files = true;
        vec![
            Task::perform(
                async {
                    tokio::task::spawn_blocking(apps::discover_apps_with_fingerprint)
                        .await
                        .unwrap_or_default()
                },
                |(fp, apps)| Message::AppsLoaded(fp, apps),
            ),
            reload_scripts(),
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

    pub(super) fn files_limit_reached(&self) -> bool {
        self.files.len() >= self.config.max_indexed_files
    }

    pub(super) fn spawn_file_index(&mut self) -> Task<Message> {
        self.files_refresh_busy = true;
        let roots = self.config.file_search_roots.clone();
        let max_files = self.config.max_indexed_files;
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    files::index_files_cached(&files::file_index_cache_path(), &roots, max_files)
                })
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
        let path = self.frecency_path.clone();
        let lock = frecency_save_lock();
        tokio::spawn(async move {
            let _guard = lock.lock().await;
            let _ = tokio::task::spawn_blocking(move || snap.save_to(&path)).await;
        });
    }

    pub(super) fn sync_config(&mut self) -> Result<(), String> {
        let config = match self.config_file.sync(&self.config) {
            Ok(config) => config,
            Err(err) => {
                let text = config_error_text(&err);
                self.config_error = Some(text.clone());
                return Err(text);
            }
        };
        self.config_error = None;
        if config == self.config {
            return Ok(());
        }
        let hotkeys_changed = config.hotkey != self.config.hotkey
            || config.clipboard_hotkey != self.config.clipboard_hotkey;
        self.config = config;
        self.parsed_keybinds = ParsedKeybinds::from_config(&self.config);
        self.refresh_theme();
        if hotkeys_changed {
            crate::hotkey::reload(
                &self.config.hotkey,
                &self.config.clipboard_hotkey,
                self.ipc_tx.clone(),
            );
        }
        Ok(())
    }

    pub(super) fn save_config(&mut self) -> bool {
        match self.sync_config() {
            Ok(()) => true,
            Err(text) => {
                self.set_toast(text, true);
                false
            }
        }
    }

    pub(super) fn save_clipboard(&self) {
        let snap = self.clipboard.clone();
        let path = self.clipboard_path.clone();
        let lock = clipboard_save_lock();
        tokio::spawn(async move {
            let _guard = lock.lock().await;
            let _ = tokio::task::spawn_blocking(move || snap.save_to(&path)).await;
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
            let open = named_action(
                format!("Couldn't open {name}"),
                move || bangs::open_url(&url),
                Some(format!("Opened {name}")),
            );
            return Task::batch([open, hide]);
        }
        if let Some(url) = &self.direct_url {
            let url = url.clone();
            let hide = self.hide_window();
            let failed = format!("Couldn't open {url}");
            let open = named_action(failed, move || bangs::open_url(&url), None);
            return Task::batch([open, hide]);
        }
        Task::none()
    }

    pub(super) fn activate_result(&mut self, idx: usize) -> Task<Message> {
        let Some(ranked) = self.cached_results.get(idx).cloned() else {
            return Task::none();
        };
        if let SearchItem::System(cmd) = &ranked.item
            && matches!(
                cmd.action,
                SystemActionKind::Reboot | SystemActionKind::Shutdown | SystemActionKind::Logout
            )
            && !confirmed(
                &mut self.pending_confirm,
                Confirm::System(cmd.action),
                Instant::now(),
            )
        {
            let text = format!("Press Enter again to {}", cmd.name.to_lowercase());
            self.set_toast(text, true);
            self.selected_index = idx + usize::from(self.has_instant_card());
            return self.sync_selection_target(false);
        }
        self.pending_confirm = None;
        if let Some(frec_id) = ranked.item.frecency_id() {
            self.record_use(&frec_id);
        }

        match ranked.item {
            SearchItem::App(app) => {
                let hide = self.hide_window();
                let failed = format!("Couldn't open {}", app.name);
                let launch = named_action(failed, move || apps::launch_app(&app), None);
                Task::batch([launch, hide])
            }
            SearchItem::Window(win) => {
                let hide = self.hide_window();
                let failed = format!("Couldn't switch to {}", win.title);
                let focus = named_action(failed, move || windows::focus_window(&win), None);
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
                let failed = format!("{label} failed");
                let run = named_action(failed, move || system::execute_system_action(action), None);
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
                let failed = format!("Couldn't open {}", file.name);
                let open = named_action(failed, move || files::open_path(&path), None);
                Task::batch([open, hide])
            }
            SearchItem::Emoji { glyph, .. } => {
                let text = glyph.clone();
                let hide = self.hide_window();
                let task = blocking_action(
                    move || clipboard::write_os_text(&text),
                    Some(format!("Copied {glyph}")),
                );
                Task::batch([task, hide])
            }
            SearchItem::OpenMode { target, .. } => self.switch_mode(target),
        }
    }

    pub(super) fn on_send_via_dropline(&mut self) -> Task<Message> {
        let args: Option<(Option<String>, Vec<String>, String)> = match self.mode {
            PaletteMode::Search => {
                let idx = self
                    .selected_index
                    .checked_sub(usize::from(self.has_instant_card()));
                idx.and_then(|i| self.cached_results.get(i))
                    .and_then(|r| match &r.item {
                        SearchItem::File(f) => Some((
                            None,
                            vec!["send".to_owned(), f.path.to_string_lossy().into_owned()],
                            format!("Sent {} via Dropline", f.name),
                        )),
                        _ => None,
                    })
            }
            PaletteMode::Clipboard => self
                .cached_clipboard_indices
                .get(self.selected_index)
                .and_then(|&i| self.clipboard.items.get(i))
                .and_then(|item| match item.kind {
                    ClipboardKind::Text => Some((
                        Some(item.content.clone()),
                        vec!["clip".to_owned()],
                        "Sent clipboard via Dropline".to_owned(),
                    )),
                    ClipboardKind::Image => item.image_path.as_ref().map(|p| {
                        (
                            None,
                            vec!["send".to_owned(), p.to_string_lossy().into_owned()],
                            "Sent image via Dropline".to_owned(),
                        )
                    }),
                }),
            _ => None,
        };
        let Some((text, args, ok_msg)) = args else {
            return Task::none();
        };
        self.set_toast("Sending via Dropline…", false);
        blocking_action(
            move || {
                if let Some(text) = text {
                    clipboard::write_os_text(&text).map_err(|e| e.to_string())?;
                }
                let finished = std::process::Command::new("dropline")
                    .args(&args)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .output();
                dropline_result(finished)
            },
            Some(ok_msg),
        )
    }

    pub(super) fn run_script(
        &mut self,
        script: ScriptCommand,
        arg: Option<String>,
    ) -> Task<Message> {
        if script.mode == ScriptMode::TerminalWindow {
            self.mode = PaletteMode::Search;
            let hide = self.hide_window();
            let failed = format!("Couldn't open a terminal for {}", script.title);
            let open = named_action(
                failed,
                move || scripts::open_script_in_terminal(&script, arg.as_deref()),
                None,
            );
            return Task::batch([open, hide]);
        }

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

        if let Some(run) = self.script_run.as_ref().filter(|r| r.running) {
            let text = format!("{} is still running. Stop it first.", run.title);
            self.set_toast(text, true);
            return Task::none();
        }

        let interactive = script.mode == ScriptMode::Interactive;
        match scripts::spawn_script_stream(&script, arg.as_deref()) {
            Ok(mut stream) => {
                self.script_run_seq = self.script_run_seq.wrapping_add(1);
                let run_id = self.script_run_seq;
                let tx = self.ext_tx.clone();
                tokio::spawn(async move {
                    let mut pending = String::new();
                    let mut last_flush: Option<Instant> = None;
                    let flush_sleep = tokio::time::sleep(SCRIPT_OUTPUT_COALESCE);
                    tokio::pin!(flush_sleep);
                    let mut timer_active = false;

                    loop {
                        tokio::select! {
                            maybe_ev = stream.events.recv() => {
                                match maybe_ev {
                                    Some(ScriptEvent::Output(chunk)) => {
                                        let ready_now = last_flush
                                            .is_none_or(|t| t.elapsed() >= SCRIPT_OUTPUT_COALESCE);
                                        if pending.is_empty() && ready_now {
                                            last_flush = Some(Instant::now());
                                            if tx
                                                .send(ExternalEvent::Script(
                                                    run_id,
                                                    ScriptEvent::Output(chunk),
                                                ))
                                                .is_err()
                                            {
                                                break;
                                            }
                                            continue;
                                        }

                                        pending.push_str(&chunk);
                                        if pending.len() >= SCRIPT_OUTPUT_MAX_COALESCE_BYTES {
                                            let batch = std::mem::take(&mut pending);
                                            timer_active = false;
                                            last_flush = Some(Instant::now());
                                            if tx
                                                .send(ExternalEvent::Script(
                                                    run_id,
                                                    ScriptEvent::Output(batch),
                                                ))
                                                .is_err()
                                            {
                                                break;
                                            }
                                        } else if !timer_active {
                                            let wait = last_flush
                                                .and_then(|t| {
                                                    SCRIPT_OUTPUT_COALESCE.checked_sub(t.elapsed())
                                                })
                                                .unwrap_or(SCRIPT_OUTPUT_COALESCE);
                                            flush_sleep
                                                .as_mut()
                                                .reset(tokio::time::Instant::now() + wait);
                                            timer_active = true;
                                        }
                                    }
                                    Some(other) => {
                                        let is_last = matches!(other, ScriptEvent::Finished { .. });
                                        if !pending.is_empty() {
                                            let batch = std::mem::take(&mut pending);
                                            if tx
                                                .send(ExternalEvent::Script(
                                                    run_id,
                                                    ScriptEvent::Output(batch),
                                                ))
                                                .is_err()
                                            {
                                                break;
                                            }
                                        }
                                        timer_active = false;
                                        let _ = tx.send(ExternalEvent::Script(run_id, other));
                                        if is_last {
                                            break;
                                        }
                                    }
                                    None => {
                                        if !pending.is_empty() {
                                            let batch = std::mem::take(&mut pending);
                                            let _ = tx.send(ExternalEvent::Script(
                                                run_id,
                                                ScriptEvent::Output(batch),
                                            ));
                                        }
                                        break;
                                    }
                                }
                            }
                            () = &mut flush_sleep, if timer_active => {
                                timer_active = false;
                                if !pending.is_empty() {
                                    let batch = std::mem::take(&mut pending);
                                    last_flush = Some(Instant::now());
                                    if tx
                                        .send(ExternalEvent::Script(
                                            run_id,
                                            ScriptEvent::Output(batch),
                                        ))
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                });
                self.script_run = Some(ScriptRunState::started(
                    run_id,
                    script.title,
                    interactive,
                    stream.stdin,
                    stream.cancel,
                ));
                self.mode = PaletteMode::Search;
                self.reset_scroll_state();
                let snap = self.sync_selection_target(true);
                let log_snap =
                    operation::snap_to(self.script_log_scroll_id.clone(), RelativeOffset::END);
                if interactive {
                    Task::batch([
                        snap,
                        log_snap,
                        operation::focus(self.script_stdin_id.clone()),
                    ])
                } else {
                    Task::batch([snap, log_snap])
                }
            }
            Err(err) => {
                self.set_toast(format!("Script error: {err}"), true);
                Task::none()
            }
        }
    }

    /// True when the palette is idle and the binary on disk has been replaced,
    /// so restarting the daemon is safe and invisible to the user.
    pub(super) fn can_auto_restart(&self) -> bool {
        !self.exiting
            && !self.script_run.as_ref().is_some_and(|r| r.running)
            && !self.mode.has_draft()
            && crate::reexec::binary_updated()
    }

    pub(super) fn restart_daemon(&mut self, arg: &'static str) -> Task<Message> {
        crate::reexec::schedule_restart(arg);
        self.quit_app()
    }

    pub(super) fn quit_app(&mut self) -> Task<Message> {
        self.exiting = true;
        crate::tray::shutdown();
        crate::hotkey::shutdown();
        if let Some(run) = self.script_run.as_mut() {
            run.reminder = None;
        }
        #[cfg(unix)]
        {
            let stop = Task::future(async {
                let _ = tokio::task::spawn_blocking(scripts::stop_running_scripts).await;
            });
            Task::batch([self.hide_window(), stop.then(|()| iced::exit())])
        }
        #[cfg(not(unix))]
        {
            if let Some(run) = self.script_run.take()
                && let Some(cancel) = run.cancel
            {
                let _ = cancel.send(());
            }
            iced::exit()
        }
    }
}
