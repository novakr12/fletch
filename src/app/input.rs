use super::*;
use iced::keyboard;
use iced::window;

pub(super) fn unhandled_key(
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

impl App {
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

    pub(super) fn selected_script(&self) -> Option<&ScriptCommand> {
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

    pub(super) fn handle_key(&mut self, event: keyboard::Event) -> Task<Message> {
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
            self.pending_confirm = None;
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
                let action = Confirm::DeleteScript(path.clone());
                if !repeat && confirmed(&mut self.pending_confirm, action, Instant::now()) {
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
                if !repeat
                    && self.mode == PaletteMode::Clipboard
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
            Key::Named(Named::Enter) if !repeat => {
                return self.handle_enter(modifiers.control());
            }
            Key::Character(ref c)
                if !repeat
                    && modifiers.control()
                    && !modifiers.shift()
                    && !modifiers.alt()
                    && c.eq_ignore_ascii_case("d") =>
            {
                return self.update(Message::SendViaDropline);
            }
            _ => {}
        }

        Task::none()
    }

    pub(super) fn move_selection(&mut self, delta: isize) -> Task<Message> {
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
        self.pending_confirm = None;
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
}
