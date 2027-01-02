use super::*;
use iced::window;

impl App {
    pub(super) fn switch_mode(&mut self, target: PaletteMode) -> Task<Message> {
        self.mode = target;
        self.pending_confirm = None;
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
            // Keep the background daemon and clipboard watcher alive when the palette closes.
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

    pub(super) fn open_window(&mut self) -> Task<Message> {
        let (id, opened) = window::open(Self::window_settings());
        self.window_id = Some(id);
        opened.map(Message::WindowOpened)
    }

    pub(super) fn show_window(&mut self, target_mode: Option<PaletteMode>) -> Task<Message> {
        // If the binary was updated while hidden, re-exec now so the user opens the new build.
        if self.window_id.is_none()
            && self.can_auto_restart()
            && matches!(
                target_mode,
                None | Some(PaletteMode::Search | PaletteMode::Clipboard)
            )
        {
            let arg = if matches!(target_mode, Some(PaletteMode::Clipboard)) {
                "--clipboard"
            } else {
                "--show"
            };
            return self.restart_daemon(arg);
        }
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
        self.blur_hidden_at = None;
        self.pending_confirm = None;
        self.recording_keybind = None;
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
        if self.can_auto_restart() {
            return self.restart_daemon("--daemon");
        }
        if let Some(id) = self.window_id.take() {
            window::close(id)
        } else {
            Task::none()
        }
    }

    pub(super) fn set_script_log_expanded(&mut self, expanded: bool) -> Task<Message> {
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

    pub(super) fn show_results(&mut self) -> Task<Message> {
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
}
