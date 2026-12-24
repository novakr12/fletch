use crate::write_file_atomic;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebBang {
    pub trigger: String,
    pub name: String,
    pub url_template: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub trigger: String,
    pub name: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keybinds {
    pub toggle_clipboard: String,
    pub open_settings: String,
    pub edit_script: String,
    pub delete_script: String,
    pub next_filter: String,
}

impl Default for Keybinds {
    fn default() -> Self {
        Self {
            toggle_clipboard: "Alt+V".to_string(),
            open_settings: "Ctrl+,".to_string(),
            edit_script: "Ctrl+E".to_string(),
            delete_script: "Ctrl+Delete".to_string(),
            next_filter: "Tab".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hotkey: String,
    pub clipboard_hotkey: String,
    pub keybinds: Keybinds,
    pub theme: ThemeMode,
    pub accent_hex: String,
    pub max_results: usize,
    pub max_clipboard_items: usize,
    pub file_search_roots: Vec<PathBuf>,
    pub max_indexed_files: usize,
    pub custom_bangs: Vec<WebBang>,
    pub snippets: Vec<Snippet>,
    pub start_in_tray: bool,
    pub show_tray_icon: bool,
    pub close_on_blur: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: "Alt+Space".to_string(),
            clipboard_hotkey: "Alt+Shift+V".to_string(),
            keybinds: Keybinds::default(),
            theme: ThemeMode::Dark,
            accent_hex: "#7C5CFF".to_string(),
            max_results: 12,
            max_clipboard_items: 200,
            file_search_roots: default_file_search_roots(),
            max_indexed_files: 10_000,
            custom_bangs: Vec::new(),
            snippets: Vec::new(),
            start_in_tray: false,
            show_tray_icon: true,
            close_on_blur: true,
        }
    }
}

fn default_file_search_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for dir in [
        dirs::desktop_dir(),
        dirs::document_dir(),
        dirs::download_dir(),
        dirs::picture_dir(),
        dirs::audio_dir(),
        dirs::video_dir(),
    ]
    .into_iter()
    .flatten()
    {
        if !roots.contains(&dir) {
            roots.push(dir);
        }
    }
    if roots.is_empty()
        && let Some(home) = dirs::home_dir()
    {
        roots.push(home);
    }
    roots
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("fletch")
}

pub fn data_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(dirs::data_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("fletch")
}

pub fn scripts_dir() -> PathBuf {
    config_dir().join("scripts")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

impl Config {
    pub fn load() -> Self {
        Self::load_from(&config_path())
    }

    pub fn load_from(path: &Path) -> Self {
        read_config(path).ok().flatten().unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        write_file_atomic(path, &json)
    }
}

fn read_config(path: &Path) -> io::Result<Option<Config>> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(Some(serde_json::from_str(&raw)?)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

fn keep_changes(synced: &Value, current: &Value, disk: &mut Value) {
    if let (Value::Object(synced), Value::Object(current), Value::Object(disk)) =
        (synced, current, &mut *disk)
    {
        for (key, value) in current {
            if let (Some(synced), Some(disk)) = (synced.get(key), disk.get_mut(key)) {
                keep_changes(synced, value, disk);
            }
        }
    } else if current != synced {
        *disk = current.clone();
    }
}

pub struct ConfigFile {
    path: PathBuf,
    synced: Config,
}

impl ConfigFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            synced: Config::default(),
        }
    }

    pub fn sync(&mut self, current: &Config) -> io::Result<Config> {
        let disk = read_config(&self.path)?.unwrap_or_else(|| self.synced.clone());
        let mut merged = serde_json::to_value(&disk)?;
        keep_changes(
            &serde_json::to_value(&self.synced)?,
            &serde_json::to_value(current)?,
            &mut merged,
        );
        let merged: Config = serde_json::from_value(merged)?;
        if merged != disk {
            merged.save_to(&self.path)?;
        }
        self.synced = merged.clone();
        Ok(merged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_config_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "fletch-config-{label}-{}-{nanos}.json",
            std::process::id()
        ))
    }

    #[test]
    fn round_trip_save_and_load() {
        let path = temp_config_path("roundtrip");
        let cfg = Config {
            hotkey: "Super+Space".to_string(),
            clipboard_hotkey: "Ctrl+Shift+V".to_string(),
            keybinds: Keybinds {
                toggle_clipboard: "Alt+C".to_string(),
                open_settings: "Ctrl+P".to_string(),
                edit_script: "F2".to_string(),
                delete_script: "Shift+Delete".to_string(),
                next_filter: "Ctrl+Tab".to_string(),
            },
            theme: ThemeMode::Light,
            accent_hex: "#00B894".to_string(),
            max_results: 20,
            max_clipboard_items: 50,
            file_search_roots: vec![PathBuf::from("/tmp")],
            max_indexed_files: 1_000,
            custom_bangs: vec![WebBang {
                trigger: "!so".to_string(),
                name: "Stack Overflow".to_string(),
                url_template: "https://stackoverflow.com/search?q={query}".to_string(),
            }],
            snippets: vec![Snippet {
                trigger: ";sig".to_string(),
                name: "Signature".to_string(),
                content: "Best regards".to_string(),
            }],
            start_in_tray: true,
            show_tray_icon: false,
            close_on_blur: false,
        };

        cfg.save_to(&path).expect("save config");
        let loaded = Config::load_from(&path);
        let _ = fs::remove_file(&path);

        assert_eq!(loaded, cfg);
    }

    #[test]
    fn missing_or_corrupt_file_returns_default() {
        let path = temp_config_path("corrupt");
        assert_eq!(Config::load_from(&path), Config::default());

        fs::write(&path, "{not valid json").expect("write corrupt file");
        let loaded = Config::load_from(&path);
        let _ = fs::remove_file(&path);
        assert_eq!(loaded, Config::default());
    }

    #[test]
    fn partial_json_fills_defaults() {
        let cfg: Config =
            serde_json::from_str(r#"{"theme":"system","max_results":7}"#).expect("parse partial");
        assert_eq!(cfg.theme, ThemeMode::System);
        assert_eq!(cfg.max_results, 7);
        assert_eq!(cfg.hotkey, "Alt+Space");
        assert_eq!(cfg.clipboard_hotkey, "Alt+Shift+V");
        assert_eq!(cfg.keybinds, Keybinds::default());
        assert!(cfg.close_on_blur);
    }

    fn write(path: &Path, change: impl FnOnce(&mut Config)) -> Config {
        let mut cfg = Config::load_from(path);
        change(&mut cfg);
        cfg.save_to(path).expect("write config");
        cfg
    }

    #[test]
    fn a_setting_change_keeps_hand_edits() {
        let path = temp_config_path("handedit");
        write(&path, |c| c.max_results = 5);
        let mut file = ConfigFile::new(path.clone());
        let mut current = file.sync(&Config::default()).expect("first load");
        assert_eq!(current.max_results, 5);

        let edited = write(&path, |c| {
            c.max_results = 9;
            c.theme = ThemeMode::System;
            c.keybinds.edit_script = "F2".to_string();
            c.snippets.push(Snippet {
                trigger: ";sig".to_string(),
                name: "Signature".to_string(),
                content: "Best regards".to_string(),
            });
        });
        current.theme = ThemeMode::Light;
        current.keybinds.next_filter = "Ctrl+Tab".to_string();
        let merged = file.sync(&current).expect("save");

        let mut expected = edited;
        expected.theme = ThemeMode::Light;
        expected.keybinds.next_filter = "Ctrl+Tab".to_string();
        assert_eq!(merged, expected);
        assert_eq!(Config::load_from(&path), expected);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn an_unreadable_file_is_never_overwritten_and_the_change_is_saved_later() {
        let path = temp_config_path("broken");
        for broken in [&b"{\"max_results\": 7,}"[..], b"", b"\xff\xfe"] {
            fs::write(&path, broken).expect("write broken file");
            let mut file = ConfigFile::new(path.clone());
            let mut current = Config::default();
            assert!(file.sync(&current).is_err());
            current.close_on_blur = false;
            assert!(file.sync(&current).is_err());
            assert_eq!(fs::read(&path).expect("read back"), broken);

            fs::write(&path, r#"{"max_results": 7}"#).expect("fix file");
            let merged = file.sync(&current).expect("save after the fix");
            assert_eq!(merged.max_results, 7);
            assert!(!merged.close_on_blur);
            assert_eq!(Config::load_from(&path), merged);
        }
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_missing_file_is_only_written_after_a_change() {
        let path = temp_config_path("missing");
        let mut file = ConfigFile::new(path.clone());
        let mut current = file.sync(&Config::default()).expect("no file yet");
        assert!(!path.exists());

        current.max_results = 3;
        file.sync(&current).expect("first save");
        fs::remove_file(&path).expect("remove");
        current.start_in_tray = true;
        file.sync(&current).expect("save again");
        assert_eq!(Config::load_from(&path), current);
        let _ = fs::remove_file(&path);
    }
}
