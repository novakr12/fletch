use serde_json::Value;
use std::io;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowBackend {
    Umbriel,
    Hyprland,
    Sway,
    Niri,
    X11,
    Windows,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowEntry {
    pub id: String,
    pub title: String,
    pub app_class: String,
    pub workspace: Option<String>,
    pub backend: WindowBackend,
}

/// Parse JSON output from `umbriel windows --json`.
pub fn parse_umbriel_windows(json: &str) -> Vec<WindowEntry> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let mut windows = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        let app_class = item
            .get("app_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if app_class == "io.github.novakr12.Fletch" {
            continue;
        }
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if title.is_empty() && app_class.is_empty() {
            continue;
        }
        let workspace = item
            .get("workspace")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        windows.push(WindowEntry {
            id: id.to_string(),
            title: if title.is_empty() {
                app_class.clone()
            } else {
                title
            },
            app_class,
            workspace,
            backend: WindowBackend::Umbriel,
        });
    }
    windows
}

/// Parse JSON output from `hyprctl clients -j`.
pub fn parse_hyprland_clients(json: &str) -> Vec<WindowEntry> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let mut windows = Vec::new();
    for item in items {
        let Some(address) = item.get("address").and_then(Value::as_str) else {
            continue;
        };
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let app_class = item
            .get("class")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if title.is_empty() && app_class.is_empty() {
            continue;
        }
        let workspace = item
            .get("workspace")
            .and_then(|ws| ws.get("name"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        windows.push(WindowEntry {
            id: address.to_string(),
            title: if title.is_empty() {
                app_class.clone()
            } else {
                title
            },
            app_class,
            workspace,
            backend: WindowBackend::Hyprland,
        });
    }
    windows
}

/// Parse JSON output from `swaymsg -t get_tree`.
pub fn parse_sway_tree(json: &str) -> Vec<WindowEntry> {
    let Ok(root) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let mut windows = Vec::new();
    collect_sway_nodes(&root, None, &mut windows);
    windows
}

fn collect_sway_nodes(node: &Value, workspace: Option<&str>, out: &mut Vec<WindowEntry>) {
    let node_type = node.get("type").and_then(Value::as_str).unwrap_or_default();
    let ws_name = if node_type == "workspace" {
        node.get("name").and_then(Value::as_str).or(workspace)
    } else {
        workspace
    };

    let is_window = matches!(node_type, "con" | "floating_con")
        && node.get("pid").and_then(Value::as_i64).is_some();
    if is_window && let Some(id) = node.get("id").and_then(Value::as_i64) {
        let title = node
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let app_class = node
            .get("app_id")
            .and_then(Value::as_str)
            .or_else(|| {
                node.get("window_properties")
                    .and_then(|wp| wp.get("class"))
                    .and_then(Value::as_str)
            })
            .unwrap_or_default()
            .to_string();
        if !title.is_empty() || !app_class.is_empty() {
            out.push(WindowEntry {
                id: id.to_string(),
                title: if title.is_empty() {
                    app_class.clone()
                } else {
                    title
                },
                app_class,
                workspace: ws_name.map(ToString::to_string),
                backend: WindowBackend::Sway,
            });
        }
    }

    for key in ["nodes", "floating_nodes"] {
        if let Some(Value::Array(children)) = node.get(key) {
            for child in children {
                collect_sway_nodes(child, ws_name, out);
            }
        }
    }
}

/// Parse JSON output from `niri msg --json windows`.
pub fn parse_niri_windows(json: &str) -> Vec<WindowEntry> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let mut windows = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let app_class = item
            .get("app_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if title.is_empty() && app_class.is_empty() {
            continue;
        }
        let workspace = item
            .get("workspace_id")
            .and_then(Value::as_u64)
            .map(|w| w.to_string());
        windows.push(WindowEntry {
            id: id.to_string(),
            title: if title.is_empty() {
                app_class.clone()
            } else {
                title
            },
            app_class,
            workspace,
            backend: WindowBackend::Niri,
        });
    }
    windows
}

/// Parse text output from `wmctrl -lx`.
pub fn parse_wmctrl_list(output: &str) -> Vec<WindowEntry> {
    let mut windows = Vec::new();
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let Some(id) = parts.next() else {
            continue;
        };
        let Some(desktop) = parts.next() else {
            continue;
        };
        let Some(wm_class) = parts.next() else {
            continue;
        };
        let Some(_host) = parts.next() else {
            continue;
        };
        let title = parts.collect::<Vec<&str>>().join(" ");
        let app_class = wm_class.rsplit('.').next().unwrap_or(wm_class).to_string();
        if title.is_empty() && app_class.is_empty() {
            continue;
        }
        windows.push(WindowEntry {
            id: id.to_string(),
            title: if title.is_empty() {
                app_class.clone()
            } else {
                title
            },
            app_class,
            workspace: (desktop != "-1").then(|| desktop.to_string()),
            backend: WindowBackend::X11,
        });
    }
    windows
}

/// List currently open windows across supported compositors / OS backends.
/// Quietly returns an empty `Vec` on unsupported compositors.
pub fn list_windows() -> Vec<WindowEntry> {
    #[cfg(target_os = "linux")]
    {
        if std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|d| d.to_ascii_lowercase().contains("umbriel"))
            && let Some(out) = run_stdout("umbriel", &["windows", "--json"])
        {
            return parse_umbriel_windows(&out);
        }
        if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
            && let Some(out) = run_stdout("hyprctl", &["clients", "-j"])
        {
            return parse_hyprland_clients(&out);
        }
        if std::env::var_os("SWAYSOCK").is_some()
            && let Some(out) = run_stdout("swaymsg", &["-t", "get_tree"])
        {
            return parse_sway_tree(&out);
        }
        if std::env::var_os("NIRI_SOCKET").is_some()
            && let Some(out) = run_stdout("niri", &["msg", "--json", "windows"])
        {
            return parse_niri_windows(&out);
        }
        if std::env::var_os("DISPLAY").is_some()
            && let Some(out) = run_stdout("wmctrl", &["-lx"])
        {
            return parse_wmctrl_list(&out);
        }
        Vec::new()
    }

    #[cfg(target_os = "windows")]
    {
        list_windows_win32()
    }

    #[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
    {
        Vec::new()
    }
}

/// Focus a running window returned by `list_windows()`.
pub fn focus_window(win: &WindowEntry) -> io::Result<()> {
    match win.backend {
        WindowBackend::Umbriel => {
            Command::new("umbriel")
                .args(["msg", "window-focus", &win.id])
                .status()?;
            Ok(())
        }
        WindowBackend::Hyprland => {
            Command::new("hyprctl")
                .args(["dispatch", "focuswindow", &format!("address:{}", win.id)])
                .status()?;
            Ok(())
        }
        WindowBackend::Sway => {
            Command::new("swaymsg")
                .arg(format!("[con_id={}] focus", win.id))
                .status()?;
            Ok(())
        }
        WindowBackend::Niri => {
            Command::new("niri")
                .args(["msg", "action", "focus-window", "--id", &win.id])
                .status()?;
            Ok(())
        }
        WindowBackend::X11 => {
            Command::new("wmctrl").args(["-ia", &win.id]).status()?;
            Ok(())
        }
        WindowBackend::Windows => focus_window_win32(&win.id),
    }
}

#[cfg(target_os = "linux")]
fn run_stdout(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

#[cfg(target_os = "windows")]
fn list_windows_win32() -> Vec<WindowEntry> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible,
    };
    use windows::core::BOOL;

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return BOOL(1);
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let read = GetWindowTextW(hwnd, &mut buf);
            if read <= 0 {
                return BOOL(1);
            }
            let title = String::from_utf16_lossy(&buf[..read as usize]);
            if title.trim().is_empty() {
                return BOOL(1);
            }
            let list = &mut *(lparam.0 as *mut Vec<WindowEntry>);
            list.push(WindowEntry {
                id: format!("{}", hwnd.0 as isize),
                title,
                app_class: "Window".to_string(),
                workspace: None,
                backend: WindowBackend::Windows,
            });
            BOOL(1)
        }
    }

    let mut list: Vec<WindowEntry> = Vec::new();
    let ptr = &mut list as *mut Vec<WindowEntry> as isize;
    let _ = unsafe { EnumWindows(Some(enum_cb), LPARAM(ptr)) };
    list
}

#[cfg(target_os = "windows")]
fn focus_window_win32(id: &str) -> io::Result<()> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_RESTORE, SetForegroundWindow, ShowWindow};

    let raw = id
        .parse::<isize>()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid window handle"))?;
    let hwnd = HWND(raw as *mut core::ffi::c_void);
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn focus_window_win32(_id: &str) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows backend unavailable",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_umbriel_windows() {
        let json = r#"[
            {"id":"abc123","title":"RAM Usage","app_id":"antigravity","workspace":"ws-13"},
            {"id":"self99","title":"Fletch","app_id":"io.github.novakr12.Fletch","workspace":"ws-13"}
        ]"#;
        let wins = parse_umbriel_windows(json);
        assert_eq!(wins.len(), 1);
        assert_eq!(wins[0].id, "abc123");
        assert_eq!(wins[0].title, "RAM Usage");
        assert_eq!(wins[0].app_class, "antigravity");
        assert_eq!(wins[0].workspace.as_deref(), Some("ws-13"));
        assert_eq!(wins[0].backend, WindowBackend::Umbriel);
    }

    #[test]
    fn parses_hyprland_clients() {
        let json = r#"[
            {"address":"0xabc","title":"Firefox","class":"firefox","workspace":{"id":1,"name":"1"}},
            {"address":"0xdef","title":"","class":"","workspace":{"id":2,"name":"2"}}
        ]"#;
        let wins = parse_hyprland_clients(json);
        assert_eq!(wins.len(), 1);
        assert_eq!(wins[0].id, "0xabc");
        assert_eq!(wins[0].title, "Firefox");
        assert_eq!(wins[0].app_class, "firefox");
        assert_eq!(wins[0].workspace.as_deref(), Some("1"));
        assert_eq!(wins[0].backend, WindowBackend::Hyprland);
    }

    #[test]
    fn parses_sway_tree() {
        let json = r#"{
            "type": "root",
            "nodes": [{
                "type": "workspace",
                "name": "2",
                "nodes": [{
                    "type": "con",
                    "id": 42,
                    "pid": 1234,
                    "name": "Alacritty",
                    "app_id": "Alacritty",
                    "nodes": [],
                    "floating_nodes": []
                }],
                "floating_nodes": []
            }],
            "floating_nodes": []
        }"#;
        let wins = parse_sway_tree(json);
        assert_eq!(wins.len(), 1);
        assert_eq!(wins[0].id, "42");
        assert_eq!(wins[0].workspace.as_deref(), Some("2"));
        assert_eq!(wins[0].app_class, "Alacritty");
    }

    #[test]
    fn parses_niri_windows() {
        let json = r#"[
            {"id":7,"title":"Cargo.toml - Helix","app_id":"foot","workspace_id":3}
        ]"#;
        let wins = parse_niri_windows(json);
        assert_eq!(wins.len(), 1);
        assert_eq!(wins[0].id, "7");
        assert_eq!(wins[0].workspace.as_deref(), Some("3"));
        assert_eq!(wins[0].backend, WindowBackend::Niri);
    }

    #[test]
    fn parses_wmctrl_list() {
        let text = "0x03600003  0 code.Code host-pc main.rs - Visual Studio Code\n\
                    0x04000001 -1 panel.Panel host-pc Top Panel\n";
        let wins = parse_wmctrl_list(text);
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].app_class, "Code");
        assert_eq!(wins[0].title, "main.rs - Visual Studio Code");
        assert_eq!(wins[0].workspace.as_deref(), Some("0"));
        assert_eq!(wins[1].workspace, None);
    }
}
