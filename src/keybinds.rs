use fletch_core::config::{Config, Keybinds};
use iced::keyboard::{Key, Modifiers, key::Named};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeybindTarget {
    GlobalLauncher,
    GlobalClipboard,
    ToggleClipboard,
    OpenSettings,
    EditScript,
    DeleteScript,
    NextFilter,
}

impl KeybindTarget {
    pub const IN_APP: [Self; 5] = [
        Self::ToggleClipboard,
        Self::OpenSettings,
        Self::EditScript,
        Self::DeleteScript,
        Self::NextFilter,
    ];

    pub const GLOBAL: [Self; 2] = [Self::GlobalLauncher, Self::GlobalClipboard];

    pub fn label(self) -> &'static str {
        match self {
            Self::GlobalLauncher => "Toggle Launcher",
            Self::GlobalClipboard => "Open Clipboard",
            Self::ToggleClipboard => "Toggle Clipboard",
            Self::OpenSettings => "Open Settings",
            Self::EditScript => "Edit Script",
            Self::DeleteScript => "Delete Script",
            Self::NextFilter => "Next Filter",
        }
    }

    pub fn is_global(self) -> bool {
        matches!(self, Self::GlobalLauncher | Self::GlobalClipboard)
    }

    pub fn get(self, config: &Config) -> &str {
        match self {
            Self::GlobalLauncher => &config.hotkey,
            Self::GlobalClipboard => &config.clipboard_hotkey,
            Self::ToggleClipboard => &config.keybinds.toggle_clipboard,
            Self::OpenSettings => &config.keybinds.open_settings,
            Self::EditScript => &config.keybinds.edit_script,
            Self::DeleteScript => &config.keybinds.delete_script,
            Self::NextFilter => &config.keybinds.next_filter,
        }
    }

    pub fn set(self, config: &mut Config, value: String) {
        match self {
            Self::GlobalLauncher => config.hotkey = value,
            Self::GlobalClipboard => config.clipboard_hotkey = value,
            Self::ToggleClipboard => config.keybinds.toggle_clipboard = value,
            Self::OpenSettings => config.keybinds.open_settings = value,
            Self::EditScript => config.keybinds.edit_script = value,
            Self::DeleteScript => config.keybinds.delete_script = value,
            Self::NextFilter => config.keybinds.next_filter = value,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindKey {
    Char(char),
    Space,
    Enter,
    Tab,
    Delete,
    Backspace,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Function(u8),
}

impl BindKey {
    fn from_name(raw: &str) -> Option<Self> {
        let lower = raw.to_ascii_lowercase();
        match lower.as_str() {
            "space" => Some(Self::Space),
            "tab" => Some(Self::Tab),
            "enter" | "return" => Some(Self::Enter),
            "delete" | "del" => Some(Self::Delete),
            "backspace" | "bksp" => Some(Self::Backspace),
            "home" => Some(Self::Home),
            "end" => Some(Self::End),
            "pageup" | "pgup" => Some(Self::PageUp),
            "pagedown" | "pgdn" => Some(Self::PageDown),
            "insert" | "ins" => Some(Self::Insert),
            "plus" => Some(Self::Char('+')),
            s if s.starts_with('f') && (2..=3).contains(&s.len()) => {
                let n = s[1..].parse::<u8>().ok()?;
                (1..=12).contains(&n).then_some(Self::Function(n))
            }
            s if s.len() == 1 => {
                let b = s.as_bytes()[0];
                if b.is_ascii_graphic() {
                    Some(Self::Char((b as char).to_ascii_lowercase()))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn from_iced_key(key: &Key) -> Option<Self> {
        match key {
            Key::Named(Named::Space) => Some(Self::Space),
            Key::Named(Named::Tab) => Some(Self::Tab),
            Key::Named(Named::Enter) => Some(Self::Enter),
            Key::Named(Named::Delete) => Some(Self::Delete),
            Key::Named(Named::Backspace) => Some(Self::Backspace),
            Key::Named(Named::Home) => Some(Self::Home),
            Key::Named(Named::End) => Some(Self::End),
            Key::Named(Named::PageUp) => Some(Self::PageUp),
            Key::Named(Named::PageDown) => Some(Self::PageDown),
            Key::Named(Named::Insert) => Some(Self::Insert),
            Key::Named(Named::F1) => Some(Self::Function(1)),
            Key::Named(Named::F2) => Some(Self::Function(2)),
            Key::Named(Named::F3) => Some(Self::Function(3)),
            Key::Named(Named::F4) => Some(Self::Function(4)),
            Key::Named(Named::F5) => Some(Self::Function(5)),
            Key::Named(Named::F6) => Some(Self::Function(6)),
            Key::Named(Named::F7) => Some(Self::Function(7)),
            Key::Named(Named::F8) => Some(Self::Function(8)),
            Key::Named(Named::F9) => Some(Self::Function(9)),
            Key::Named(Named::F10) => Some(Self::Function(10)),
            Key::Named(Named::F11) => Some(Self::Function(11)),
            Key::Named(Named::F12) => Some(Self::Function(12)),
            Key::Character(c) if c.as_str() == " " => Some(Self::Space),
            Key::Character(c) if c.len() == 1 => {
                let b = c.as_bytes()[0];
                if b.is_ascii_graphic() {
                    Some(Self::Char((b as char).to_ascii_lowercase()))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn format_long(self) -> String {
        match self {
            Self::Char('+') => "Plus".to_string(),
            Self::Char(c) => c.to_ascii_uppercase().to_string(),
            Self::Space => "Space".to_string(),
            Self::Enter => "Enter".to_string(),
            Self::Tab => "Tab".to_string(),
            Self::Delete => "Delete".to_string(),
            Self::Backspace => "Backspace".to_string(),
            Self::Home => "Home".to_string(),
            Self::End => "End".to_string(),
            Self::PageUp => "PageUp".to_string(),
            Self::PageDown => "PageDown".to_string(),
            Self::Insert => "Insert".to_string(),
            Self::Function(n) => format!("F{n}"),
        }
    }

    fn format_short(self) -> String {
        match self {
            Self::Delete => "Del".to_string(),
            Self::Backspace => "Bksp".to_string(),
            Self::PageUp => "PgUp".to_string(),
            Self::PageDown => "PgDn".to_string(),
            other => other.format_long(),
        }
    }

    fn requires_primary_mod(self) -> bool {
        matches!(
            self,
            Self::Char(_) | Self::Space | Self::Enter | Self::Backspace
        )
    }

    fn requires_any_mod(self) -> bool {
        matches!(
            self,
            Self::Delete | Self::Home | Self::End | Self::PageUp | Self::PageDown | Self::Insert
        )
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn to_win_vk(self) -> Option<u32> {
        match self {
            Self::Space => Some(0x20),
            Self::Tab => Some(0x09),
            Self::Enter => Some(0x0D),
            Self::Delete => Some(0x2E),
            Self::Backspace => Some(0x08),
            Self::Home => Some(0x24),
            Self::End => Some(0x23),
            Self::PageUp => Some(0x21),
            Self::PageDown => Some(0x22),
            Self::Insert => Some(0x2D),
            Self::Function(n) if (1..=12).contains(&n) => Some(0x70 + u32::from(n - 1)),
            Self::Char(c) if c.is_ascii_alphanumeric() => Some(u32::from(c.to_ascii_uppercase())),
            Self::Char(',') => Some(0xBC),
            Self::Char('.') => Some(0xBE),
            Self::Char('/') => Some(0xBF),
            Self::Char(';') => Some(0xBA),
            Self::Char('-') => Some(0xBD),
            Self::Char('=') => Some(0xBB),
            Self::Char('[') => Some(0xDB),
            Self::Char(']') => Some(0xDD),
            Self::Char('\\') => Some(0xDC),
            Self::Char('\'') => Some(0xDE),
            Self::Char('`') => Some(0xC0),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyChord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub super_key: bool,
    pub key: BindKey,
}

impl KeyChord {
    pub fn parse(spec: &str) -> Option<Self> {
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut super_key = false;
        let mut key: Option<BindKey> = None;

        let trimmed = spec.trim();
        let (mod_part, trailing_plus) = match trimmed.strip_suffix("++") {
            Some(prefix) if !prefix.ends_with('+') => (prefix, true),
            _ => (trimmed, false),
        };

        for raw in mod_part.split('+').map(str::trim).filter(|s| !s.is_empty()) {
            match raw.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" => alt = true,
                "shift" => shift = true,
                "super" | "win" | "meta" | "mod" => super_key = true,
                _ => {
                    if key.is_some() {
                        return None;
                    }
                    key = Some(BindKey::from_name(raw)?);
                }
            }
        }
        if trailing_plus {
            if key.is_some() {
                return None;
            }
            key = Some(BindKey::Char('+'));
        }

        let key = key?;
        let chord = Self {
            ctrl,
            alt,
            shift,
            super_key,
            key,
        };
        chord.is_valid_in_app().then_some(chord)
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn parse_global(spec: &str) -> Option<Self> {
        let chord = Self::parse(spec)?;
        (chord.has_primary_mod() && chord.to_win_vk().is_some()).then_some(chord)
    }

    fn has_primary_mod(&self) -> bool {
        self.ctrl || self.alt || self.super_key
    }

    fn has_any_mod(&self) -> bool {
        self.has_primary_mod() || self.shift
    }

    fn is_valid_in_app(&self) -> bool {
        if self.key.requires_primary_mod() {
            self.has_primary_mod()
        } else if self.key.requires_any_mod() {
            self.has_any_mod()
        } else {
            true
        }
    }

    fn format_with(&self, key_label: String) -> String {
        let mut parts = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.super_key {
            parts.push("Super".to_string());
        }
        parts.push(key_label);
        parts.join("+")
    }

    pub fn format(&self) -> String {
        self.format_with(self.key.format_long())
    }

    pub fn short_label(&self) -> String {
        self.format_with(self.key.format_short())
    }

    pub fn matches(&self, key: &Key, modifiers: Modifiers) -> bool {
        if self.ctrl != modifiers.control()
            || self.alt != modifiers.alt()
            || self.shift != modifiers.shift()
            || self.super_key != modifiers.logo()
        {
            return false;
        }
        BindKey::from_iced_key(key) == Some(self.key)
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn to_win_vk(self) -> Option<u32> {
        self.key.to_win_vk()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordOutcome {
    Cancel,
    IgnoreModifier,
    Invalid(&'static str),
    Recorded(KeyChord),
}

pub fn record_from_event(key: &Key, modifiers: Modifiers, global: bool) -> RecordOutcome {
    match key {
        Key::Named(Named::Escape) => return RecordOutcome::Cancel,
        Key::Named(
            Named::Shift | Named::Control | Named::Alt | Named::Super | Named::Meta | Named::Hyper,
        ) => return RecordOutcome::IgnoreModifier,
        _ => {}
    }

    let Some(bind_key) = BindKey::from_iced_key(key) else {
        return RecordOutcome::Invalid(
            "Unsupported key — try a letter, symbol, Tab, Del, or F1–F12",
        );
    };

    let chord = KeyChord {
        ctrl: modifiers.control(),
        alt: modifiers.alt(),
        shift: modifiers.shift(),
        super_key: modifiers.logo(),
        key: bind_key,
    };

    if global {
        if !chord.has_primary_mod() {
            return RecordOutcome::Invalid("Global shortcuts require Ctrl, Alt, or Super");
        }
        #[cfg(any(target_os = "windows", test))]
        if chord.to_win_vk().is_none() {
            return RecordOutcome::Invalid("Key is not supported for Windows global hotkeys");
        }
    } else if bind_key.requires_primary_mod() && !chord.has_primary_mod() {
        return RecordOutcome::Invalid("Include Ctrl, Alt, or Super so typing still works");
    } else if bind_key.requires_any_mod() && !chord.has_any_mod() {
        return RecordOutcome::Invalid("Include a modifier key (Ctrl, Alt, Shift, or Super)");
    }

    RecordOutcome::Recorded(chord)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKeybinds {
    pub toggle_clipboard: KeyChord,
    pub toggle_clipboard_label: String,
    pub open_settings: KeyChord,
    pub edit_script: KeyChord,
    pub edit_script_label: String,
    pub delete_script: KeyChord,
    pub delete_script_label: String,
    pub next_filter: KeyChord,
    pub next_filter_label: String,
}

impl ParsedKeybinds {
    pub fn from_config(config: &Config) -> Self {
        let defaults = Keybinds::default();
        let parse_or_default = |spec: &str, fallback: &str| {
            KeyChord::parse(spec)
                .or_else(|| KeyChord::parse(fallback))
                .expect("default keybind must be valid")
        };

        let toggle_clipboard = parse_or_default(
            &config.keybinds.toggle_clipboard,
            &defaults.toggle_clipboard,
        );
        let open_settings =
            parse_or_default(&config.keybinds.open_settings, &defaults.open_settings);
        let edit_script = parse_or_default(&config.keybinds.edit_script, &defaults.edit_script);
        let delete_script =
            parse_or_default(&config.keybinds.delete_script, &defaults.delete_script);
        let next_filter = parse_or_default(&config.keybinds.next_filter, &defaults.next_filter);

        Self {
            toggle_clipboard_label: toggle_clipboard.short_label(),
            toggle_clipboard,
            open_settings,
            edit_script_label: edit_script.short_label(),
            edit_script,
            delete_script_label: delete_script.short_label(),
            delete_script,
            next_filter_label: next_filter.short_label(),
            next_filter,
        }
    }

    pub fn chord_for(&self, target: KeybindTarget) -> Option<KeyChord> {
        match target {
            KeybindTarget::ToggleClipboard => Some(self.toggle_clipboard),
            KeybindTarget::OpenSettings => Some(self.open_settings),
            KeybindTarget::EditScript => Some(self.edit_script),
            KeybindTarget::DeleteScript => Some(self.delete_script),
            KeybindTarget::NextFilter => Some(self.next_filter),
            KeybindTarget::GlobalLauncher | KeybindTarget::GlobalClipboard => None,
        }
    }
}

pub fn quick_copy_index(key: &Key, modifiers: Modifiers) -> Option<usize> {
    let Key::Character(c) = key else {
        return None;
    };
    let digit: usize = c.parse().ok()?;
    (modifiers.alt() && !modifiers.control() && (1..=9).contains(&digit)).then(|| digit - 1)
}

pub fn selection_step(key: &Key, modifiers: Modifiers) -> Option<isize> {
    match key {
        Key::Named(Named::ArrowDown) => Some(1),
        Key::Named(Named::ArrowUp) => Some(-1),
        Key::Character(c) if modifiers.control() => match c.as_str() {
            "j" | "J" | "n" | "N" => Some(1),
            "k" | "K" | "p" | "P" => Some(-1),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_formats_and_short_labels() {
        let alt_v = KeyChord::parse("alt+v").expect("parse Alt+V");
        assert_eq!(alt_v.format(), "Alt+V");
        assert_eq!(alt_v.short_label(), "Alt+V");

        let ctrl_del = KeyChord::parse("control+del").expect("parse Ctrl+Delete");
        assert_eq!(ctrl_del.format(), "Ctrl+Delete");
        assert_eq!(ctrl_del.short_label(), "Ctrl+Del");

        let tab = KeyChord::parse("Tab").expect("parse bare Tab");
        assert_eq!(tab.format(), "Tab");

        let f2 = KeyChord::parse("f2").expect("parse bare F2");
        assert_eq!(f2.format(), "F2");

        let ctrl_comma = KeyChord::parse("Ctrl+,").expect("parse Ctrl+,");
        assert_eq!(ctrl_comma.format(), "Ctrl+,");
        assert_eq!(ctrl_comma.to_win_vk(), Some(0xBC));

        let ctrl_plus = KeyChord::parse("Ctrl+Plus").expect("parse Ctrl+Plus");
        assert_eq!(ctrl_plus.format(), "Ctrl+Plus");
        assert_eq!(ctrl_plus.short_label(), "Ctrl+Plus");
        assert!(ctrl_plus.matches(&Key::Character("+".into()), Modifiers::CTRL));
        assert_eq!(KeyChord::parse("Ctrl++"), Some(ctrl_plus));
        assert_eq!(KeyChord::parse("Ctrl+"), None);
        assert_eq!(
            record_from_event(&Key::Character("+".into()), Modifiers::CTRL, false),
            RecordOutcome::Recorded(ctrl_plus)
        );

        // Bare typing keys and Shift-only chars are rejected for in-app binds.
        assert_eq!(KeyChord::parse("v"), None);
        assert_eq!(KeyChord::parse("Shift+V"), None);
        assert_eq!(KeyChord::parse("Space"), None);
        assert_eq!(KeyChord::parse("Delete"), None);
        assert_eq!(KeyChord::parse("Alt+UnknownKey"), None);
        assert_eq!(KeyChord::parse_global("Tab"), None);
        assert_eq!(KeyChord::parse_global("F2"), None);
        assert_eq!(
            KeyChord::parse_global("Alt+Space").and_then(|c| c.to_win_vk()),
            Some(0x20)
        );
    }

    #[test]
    fn matches_iced_events_case_insensitively() {
        let chord = KeyChord::parse("Ctrl+Shift+V").expect("parse");
        assert!(chord.matches(
            &Key::Character("v".into()),
            Modifiers::CTRL | Modifiers::SHIFT
        ));
        assert!(chord.matches(
            &Key::Character("V".into()),
            Modifiers::CTRL | Modifiers::SHIFT
        ));
        assert!(!chord.matches(&Key::Character("v".into()), Modifiers::CTRL));

        let space = KeyChord::parse("Alt+Space").expect("parse");
        assert!(space.matches(&Key::Named(Named::Space), Modifiers::ALT));
        assert!(space.matches(&Key::Character(" ".into()), Modifiers::ALT));
    }

    #[test]
    fn records_valid_and_rejects_invalid_chords() {
        assert_eq!(
            record_from_event(&Key::Named(Named::Escape), Modifiers::empty(), false),
            RecordOutcome::Cancel
        );
        assert_eq!(
            record_from_event(&Key::Named(Named::Control), Modifiers::CTRL, false),
            RecordOutcome::IgnoreModifier
        );
        assert!(matches!(
            record_from_event(&Key::Character("a".into()), Modifiers::empty(), false),
            RecordOutcome::Invalid(_)
        ));
        assert!(matches!(
            record_from_event(&Key::Character("a".into()), Modifiers::SHIFT, false),
            RecordOutcome::Invalid(_)
        ));
        assert_eq!(
            record_from_event(&Key::Character(",".into()), Modifiers::CTRL, false),
            RecordOutcome::Recorded(KeyChord::parse("Ctrl+,").expect("valid"))
        );
        assert_eq!(
            record_from_event(&Key::Character("v".into()), Modifiers::ALT, false),
            RecordOutcome::Recorded(KeyChord::parse("Alt+V").expect("valid"))
        );
        assert_eq!(
            record_from_event(&Key::Named(Named::Tab), Modifiers::empty(), false),
            RecordOutcome::Recorded(KeyChord::parse("Tab").expect("valid"))
        );
        assert_eq!(
            record_from_event(&Key::Named(Named::F2), Modifiers::empty(), false),
            RecordOutcome::Recorded(KeyChord::parse("F2").expect("valid"))
        );
        assert_eq!(
            record_from_event(&Key::Named(Named::Delete), Modifiers::CTRL, false),
            RecordOutcome::Recorded(KeyChord::parse("Ctrl+Delete").expect("valid"))
        );
        assert!(matches!(
            record_from_event(&Key::Named(Named::F2), Modifiers::empty(), true),
            RecordOutcome::Invalid(_)
        ));
    }

    #[test]
    fn alt_digits_pick_a_clipboard_entry() {
        let index = |c: &str, modifiers| quick_copy_index(&Key::Character(c.into()), modifiers);
        assert_eq!(index("1", Modifiers::ALT), Some(0));
        assert_eq!(index("9", Modifiers::ALT), Some(8));
        assert_eq!(index("0", Modifiers::ALT), None);
        assert_eq!(index("1", Modifiers::empty()), None);
        assert_eq!(index("1", Modifiers::ALT | Modifiers::CTRL), None);
    }

    #[test]
    fn arrows_and_ctrl_letters_move_the_selection() {
        let step = |key: Key, modifiers| selection_step(&key, modifiers);
        assert_eq!(
            step(Key::Named(Named::ArrowDown), Modifiers::empty()),
            Some(1)
        );
        assert_eq!(
            step(Key::Named(Named::ArrowUp), Modifiers::empty()),
            Some(-1)
        );
        assert_eq!(step(Key::Character("j".into()), Modifiers::CTRL), Some(1));
        assert_eq!(step(Key::Character("k".into()), Modifiers::CTRL), Some(-1));
        assert_eq!(step(Key::Character("j".into()), Modifiers::empty()), None);
        assert_eq!(step(Key::Named(Named::PageDown), Modifiers::empty()), None);
    }
}
