use super::actions::reload_scripts;
use super::*;
use fletch_core::clipboard::ClipboardKind;
use fletch_core::config::Keybinds;
use fletch_core::scripts::ScriptOutput;

impl App {
    pub(super) fn on_ipc(&mut self, cmd: IpcCommand) -> Task<Message> {
        match cmd {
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
        }
    }

    pub(super) fn on_tray(&mut self, ev: TrayEvent) -> Task<Message> {
        match ev {
            TrayEvent::Toggle => {
                if self.window_id.is_some() {
                    self.blur_hidden_at = None;
                    self.hide_window()
                } else if self
                    .blur_hidden_at
                    .take()
                    .is_some_and(|t| t.elapsed().as_millis() < TRAY_BLUR_DEBOUNCE_MS)
                {
                    // Clicking the taskbar/tray blurs and hides the palette on mouse-down
                    // before mouse-up emits Toggle; ignore that immediate echo.
                    Task::none()
                } else {
                    self.show_window(Some(PaletteMode::Search))
                }
            }
            TrayEvent::OpenClipboard => self.show_window(Some(PaletteMode::Clipboard)),
            TrayEvent::OpenSettings => self.show_window(Some(PaletteMode::Settings)),
            TrayEvent::ReloadIndex => self.update(Message::ReloadIndex),
            TrayEvent::Quit => self.quit_app(),
        }
    }

    pub(super) fn on_script_event(&mut self, run_id: u64, ev: ScriptEvent) -> Task<Message> {
        let mut was_interactive_finish = false;
        let mut script_finished = false;
        let mut asking = None;
        {
            let Some(run) = self.script_run.as_mut().filter(|r| r.run_id == run_id) else {
                return Task::none();
            };
            run.activity = run.activity.wrapping_add(1);
            run.reminder = None;
            match ev {
                ScriptEvent::Output(chunk) => {
                    run.terminal.push_str(&chunk);
                    let room = scripts::MAX_OUTPUT_BYTES.saturating_sub(run.raw_output.len());
                    if room > 0 {
                        run.raw_output
                            .push_str(&chunk[..chunk.floor_char_boundary(room)]);
                    }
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
                ScriptEvent::InputHidden(hidden) => {
                    run.input_hidden = hidden;
                    run.mask_input = hidden;
                }
                ScriptEvent::Finished { success, error } => {
                    script_finished = true;
                    was_interactive_finish = run.interactive;
                    let had_error = error.is_some();
                    run.running = false;
                    run.stdin = None;
                    run.mask_input = false;
                    run.success = Some(success);
                    run.error = error;
                    run.cancel = None;
                    let raw = std::mem::take(&mut run.raw_output);
                    if success {
                        // The log is what is left after progress lines were redrawn.
                        run.structured_results =
                            scripts::parse_script_results(&scripts::strip_ansi(&raw))
                                .or_else(|| {
                                    scripts::parse_script_results(&run.terminal.join_lines())
                                })
                                .unwrap_or_default();
                    }
                    if !run.follow_output && had_error {
                        run.has_unseen_output = true;
                    }
                }
            }
            if run.running
                && run.interactive
                && (run.mask_input || run.terminal.prompt_question().is_some())
            {
                asking = Some(run.activity);
            }
        }
        if was_interactive_finish {
            self.reset_scroll_state();
            if self.mode == PaletteMode::Search {
                return operation::focus(self.search_input_id.clone());
            }
        }
        if let Some(activity) = asking {
            return Task::perform(tokio::time::sleep(QUESTION_PAUSE), move |()| {
                Message::ScriptQuiet(run_id, activity)
            });
        }
        if script_finished && self.window_id.is_none() && self.can_auto_restart() {
            return self.restart_daemon("--daemon");
        }
        Task::none()
    }

    pub(super) fn on_window_opened(&mut self, id: window::Id) -> Task<Message> {
        if self.window_id != Some(id) {
            return Task::none();
        }
        self.window_focused = true;
        self.opened_at = Some(Instant::now());
        if let Some(toast) = self.toast.as_mut() {
            toast.start_timer();
        }
        let mut tasks = vec![window::gain_focus(id), self.focus_main_input()];
        if let Some(run) = self.script_run.as_mut() {
            run.reminder = None;
            if run.follow_output {
                run.log_snap_pending = true;
                tasks.push(operation::snap_to(
                    self.script_log_scroll_id.clone(),
                    RelativeOffset::END,
                ));
            }
        }
        Task::batch(tasks)
    }

    pub(super) fn on_window_unfocused(&mut self, id: window::Id) -> Task<Message> {
        if self.window_id == Some(id) {
            self.window_focused = false;
        }
        if self.config.close_on_blur
            && !self.mode.has_draft()
            && self.window_id == Some(id)
            && self
                .opened_at
                .is_some_and(|t| t.elapsed().as_millis() > BLUR_GRACE_MS)
        {
            self.blur_hidden_at = Some(Instant::now());
            return self.hide_window();
        }
        Task::none()
    }

    pub(super) fn on_window_focused(&mut self, id: window::Id) -> Task<Message> {
        if self.window_id == Some(id) {
            self.window_focused = true;
            if let Some(run) = self.script_run.as_mut() {
                run.reminder = None;
            }
        }
        Task::none()
    }

    pub(super) fn on_script_quiet(&mut self, run_id: u64, activity: u64) -> Task<Message> {
        if self.window_id.is_some() && self.window_focused {
            return Task::none();
        }
        let Some(run) = self
            .script_run
            .as_mut()
            .filter(|r| r.run_id == run_id && r.activity == activity && r.running)
        else {
            return Task::none();
        };
        let title = format!("{} is waiting for you", run.title);
        let line = run
            .terminal
            .prompt_question()
            .or_else(|| run.terminal.current_line())
            .unwrap_or("")
            .trim();
        let body = if line.is_empty() {
            "It needs your input".to_string()
        } else {
            line.to_string()
        };
        #[cfg(target_os = "linux")]
        {
            let (tx, answered) = tokio::sync::oneshot::channel();
            run.reminder = Some(tx);
            Task::future(async move {
                fletch_core::notify::wait_for_click(&title, &body, answered).await
            })
            .then(move |clicked| {
                if clicked {
                    Task::done(Message::ReminderClicked(run_id))
                } else {
                    Task::none()
                }
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            crate::tray::show_note(&title, &body);
            Task::none()
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn on_reminder_clicked(&mut self, run_id: u64) -> Task<Message> {
        if let Some(run) = self.script_run.as_mut().filter(|r| r.run_id == run_id) {
            run.expanded = true;
        }
        self.show_window(Some(PaletteMode::Search))
    }

    pub(super) fn on_query_changed(&mut self, new_query: String) -> Task<Message> {
        self.hovered_script_row = None;
        self.pending_confirm = None;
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

    pub(super) fn on_filter_selected(&mut self, filter: SearchFilter) -> Task<Message> {
        self.mode = PaletteMode::Search;
        let shrink = self.set_script_log_expanded(false);
        self.filter = filter;
        self.pending_confirm = None;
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

    pub(super) fn on_script_log_scrolled(
        &mut self,
        offset_y: f32,
        viewport_h: f32,
        content_h: f32,
    ) -> Task<Message> {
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

    pub(super) fn on_follow_script_output(&mut self) -> Task<Message> {
        if let Some(run) = self.script_run.as_mut() {
            run.follow_output = true;
            run.has_unseen_output = false;
            run.log_snap_pending = true;
            return operation::snap_to(self.script_log_scroll_id.clone(), RelativeOffset::END);
        }
        Task::none()
    }

    pub(super) fn on_toggle_script_log_size(&mut self) -> Task<Message> {
        let expanded = self.script_log_expanded();
        let resize = self.set_script_log_expanded(!expanded);
        if self.interactive_script_running() {
            Task::batch([resize, operation::focus(self.script_stdin_id.clone())])
        } else {
            resize
        }
    }

    pub(super) fn on_clipboard_select(&mut self, id: String) -> Task<Message> {
        let Some(item) = self.clipboard.items.iter().find(|i| i.id == id).cloned() else {
            return Task::none();
        };
        self.last_polled_clip_id = Some(id.clone());
        self.clipboard.last_seen_id = Some(id);
        self.copy_action(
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
            true,
        )
    }

    pub(super) fn on_clipboard_toggle_pin(&mut self, id: String) -> Task<Message> {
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
                    self.ensure_clipboard_thumbnails(),
                    self.ensure_clipboard_preview(),
                ]);
            }
            return self.ensure_clipboard_thumbnails();
        }
        Task::none()
    }

    pub(super) fn on_clipboard_delete(&mut self, id: String) -> Task<Message> {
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

    pub(super) fn on_clipboard_clear_unpinned(&mut self) -> Task<Message> {
        let count = self.clipboard.items.iter().filter(|i| !i.pinned).count();
        if count == 0 {
            self.set_toast("Nothing to clear", false);
            return Task::none();
        }
        if !confirmed(
            &mut self.pending_confirm,
            Confirm::ClearUnpinned,
            Instant::now(),
        ) {
            let noun = if count == 1 { "item" } else { "items" };
            self.set_toast(
                format!("Click again to delete {count} unpinned {noun}"),
                true,
            );
            return Task::none();
        }
        self.clipboard.clear_unpinned();
        // A running poll may have stored an image that is not in the history yet.
        if !self.clipboard_poll_busy {
            self.clipboard.remove_orphan_images(&self.clipboard_path);
        }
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

    pub(super) fn on_open_edit_script(&mut self, script: ScriptCommand) -> Task<Message> {
        let body = match scripts::read_script_body(&script.path) {
            Ok(body) => body,
            Err(err) => {
                self.set_toast(format!("Cannot read script: {err}"), true);
                return Task::none();
            }
        };
        let is_multiline = body.contains('\n');
        self.mode = PaletteMode::AddScript(ScriptDraft {
            editing_path: Some(script.path),
            title: script.title,
            description: script.description,
            original_command: Some(body.clone()),
            command: body,
            is_multiline,
            mode: script.mode,
            timeout_secs: script.timeout_secs,
            needs_arg: script.needs_arg,
        });
        operation::focus(self.add_script_title_id.clone())
    }

    pub(super) fn on_save_new_script(&mut self) -> Task<Message> {
        let PaletteMode::AddScript(ScriptDraft {
            editing_path,
            title,
            description,
            command,
            original_command,
            is_multiline,
            mode,
            timeout_secs,
            needs_arg,
        }) = self.mode.clone()
        else {
            return Task::none();
        };
        if title.trim().is_empty() || (!is_multiline && command.trim().is_empty()) {
            self.set_toast("Title and command (or script path) are required", true);
            return Task::none();
        }
        let toast_title = title.trim().to_string();
        let updated = editing_path.is_some();
        let command_edited = !is_multiline && original_command.as_deref() != Some(command.as_str());
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || match editing_path {
                    Some(path) if command_edited => match original_command {
                        Some(expected) => scripts::update_script_if_unchanged(
                            &path,
                            &title,
                            &description,
                            &expected,
                            &command,
                            mode,
                            needs_arg,
                            timeout_secs,
                        ),
                        None => scripts::update_script(
                            &path,
                            &title,
                            &description,
                            Some(command.as_str()),
                            mode,
                            needs_arg,
                            timeout_secs,
                        ),
                    },
                    Some(path) => scripts::update_script(
                        &path,
                        &title,
                        &description,
                        None,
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

    pub(super) fn on_script_saved(
        &mut self,
        title: String,
        updated: bool,
        result: Result<PathBuf, String>,
    ) -> Task<Message> {
        match result {
            Ok(_path) => {
                self.mode = PaletteMode::Search;
                self.filter = SearchFilter::Scripts;
                self.query.clear();
                self.selected_index = 0;
                self.reset_scroll_state();
                self.recompute_search();
                let verb = if updated { "Updated" } else { "Added" };
                self.set_toast(format!("{verb} script \"{title}\""), false);
                let reload = reload_scripts();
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
        }
    }

    pub(super) fn on_script_deleted(
        &mut self,
        title: String,
        result: Result<(), String>,
    ) -> Task<Message> {
        match result {
            Ok(()) => {
                self.set_toast(format!("Removed script \"{title}\""), false);
                let reload = reload_scripts();
                Task::batch([reload, self.sync_selection_target(true)])
            }
            Err(err) => {
                self.set_toast(format!("Failed to delete script: {err}"), true);
                Task::none()
            }
        }
    }

    pub(super) fn on_reset_keybinds(&mut self) -> Task<Message> {
        let defaults = Config::default();
        self.config.hotkey = defaults.hotkey;
        self.config.clipboard_hotkey = defaults.clipboard_hotkey;
        self.config.keybinds = Keybinds::default();
        self.recording_keybind = None;
        self.parsed_keybinds = ParsedKeybinds::from_config(&self.config);
        let saved = self.save_config();
        crate::hotkey::reload(
            &self.config.hotkey,
            &self.config.clipboard_hotkey,
            self.ipc_tx.clone(),
        );
        if saved {
            self.set_toast("Reset keybinds to defaults", false);
        }
        Task::none()
    }

    pub(super) fn on_apps_loaded(
        &mut self,
        fp: AppsFingerprint,
        apps: Vec<AppEntry>,
    ) -> Task<Message> {
        self.apps_refresh_busy = false;
        self.apps_fingerprint = fp;
        self.apps = apps;
        self.icon_cache.clear_failed();
        let snap = self.refresh_results();
        Task::batch([self.ensure_visible_icons(), snap])
    }

    pub(super) fn on_clipboard_poll_tick(&mut self) -> Task<Message> {
        if self.clipboard_poll_busy {
            self.clipboard_poll_again = true;
            return Task::none();
        }
        self.clipboard_poll_busy = true;
        // Copying an image again must store its PNG again if that was lost.
        let last_id = self
            .last_polled_clip_id
            .clone()
            .filter(|id| !self.clipboard.image_file_is_missing(id));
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

    pub(super) fn on_clipboard_polled(&mut self, polled: PolledClipboard) -> Task<Message> {
        self.clipboard_poll_busy = false;
        self.clipboard_program_missing = polled == PolledClipboard::MissingProgram;
        let max_items = self.config.max_clipboard_items;
        let selected = self
            .cached_clipboard_indices
            .get(self.selected_index)
            .filter(|_| self.mode == PaletteMode::Clipboard && self.selected_index > 0)
            .and_then(|&i| self.clipboard.items.get(i))
            .map(|item| item.id.clone());
        let changed = match polled {
            PolledClipboard::Unchanged | PolledClipboard::MissingProgram => false,
            PolledClipboard::Text(t) => {
                let id = clipboard::text_id(&t);
                if self.last_polled_clip_id.as_deref() == Some(id.as_str()) {
                    false
                } else {
                    self.last_polled_clip_id = Some(id.clone());
                    self.clipboard.last_seen_id = Some(id);
                    self.clipboard.push_text(t, max_items)
                }
            }
            PolledClipboard::Image(item) => {
                self.last_polled_clip_id = Some(item.id.clone());
                self.clipboard.last_seen_id = Some(item.id.clone());
                self.clip_thumbs.clear_failed();
                self.clipboard.push_prepared_item(item, max_items)
            }
        };
        let mut tasks = Vec::new();
        if changed {
            self.save_clipboard();
            self.recompute_clipboard_filter();
            if self.mode == PaletteMode::Clipboard {
                if let Some(index) = selected.and_then(|id| {
                    self.cached_clipboard_indices
                        .iter()
                        .position(|&i| self.clipboard.items[i].id == id)
                }) {
                    self.selected_index = index;
                }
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

    pub(super) fn on_script_stdin_submit(&mut self) -> Task<Message> {
        if let Some(run) = self.script_run.as_mut()
            && let Some(tx) = &run.stdin
        {
            let mut payload = std::mem::take(&mut run.input).into_bytes();
            payload.push(b'\n');
            let _ = tx.send(payload);
            run.activity = run.activity.wrapping_add(1);
            run.reminder = None;
            run.mask_input = run.input_hidden;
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

    pub(super) fn on_silent_script_finished(
        &mut self,
        title: String,
        result: Result<ScriptOutput, String>,
    ) -> Task<Message> {
        self.running_silent_scripts = self.running_silent_scripts.saturating_sub(1);
        match result {
            Ok(output) if output.success => {
                let waits_for_window = self.window_id.is_none();
                self.toast = Some(Toast::new(
                    format!("{title} finished"),
                    false,
                    waits_for_window,
                ));
            }
            Ok(output) => {
                self.set_toast(format!("{title} failed: {}", output.stderr.trim()), true);
            }
            Err(err) => {
                self.set_toast(format!("{title} failed: {err}"), true);
            }
        }
        Task::none()
    }

    pub(super) fn on_clipboard_write_completed(
        &mut self,
        res: Result<Option<String>, String>,
    ) -> Task<Message> {
        self.clipboard_writes_in_flight = self.clipboard_writes_in_flight.saturating_sub(1);
        match res {
            Ok(Some(msg)) => self.set_toast(msg, false),
            Ok(None) => {}
            Err(err) => self.set_toast(err, true),
        }
        if self.window_id.is_none() && self.can_auto_restart() {
            return self.restart_daemon("--daemon");
        }
        Task::none()
    }

    pub(super) fn on_animation_frame(&mut self, now: Instant) -> Task<Message> {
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

    pub(super) fn on_back(&mut self) -> Task<Message> {
        if self.recording_keybind.is_some() {
            self.recording_keybind = None;
            Task::none()
        } else if self.mode != PaletteMode::Search {
            self.switch_mode(PaletteMode::Search)
        } else if self.script_run.as_ref().is_some_and(|r| !r.running) {
            self.script_run = None;
            self.reset_scroll_state();
            Task::batch([self.sync_selection_target(true), self.focus_main_input()])
        } else {
            self.hide_window()
        }
    }
}
