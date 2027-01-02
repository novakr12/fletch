use serde_json::Value;
use std::collections::HashMap;
use std::io;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};

const SELF_APP_ID: &str = "io.github.novakr12.Fletch";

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
        if app_class == SELF_APP_ID {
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
        if app_class == SELF_APP_ID || (title.is_empty() && app_class.is_empty()) {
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
        if app_class != SELF_APP_ID && (!title.is_empty() || !app_class.is_empty()) {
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

fn parse_niri_workspaces(json: &str) -> HashMap<u64, String> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return HashMap::new();
    };
    let mut map = HashMap::with_capacity(items.len());
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let label = item
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                item.get("idx")
                    .and_then(Value::as_u64)
                    .map(|idx| idx.to_string())
            });
        if let Some(label) = label {
            map.insert(id, label);
        }
    }
    map
}

/// Parse JSON output from `niri msg --json windows`.
pub fn parse_niri_windows(json: &str) -> Vec<WindowEntry> {
    parse_niri_windows_with_workspaces(json, None)
}

/// Parse JSON output from `niri msg --json windows`, resolving each window's
/// internal `workspace_id` against `niri msg --json workspaces` when provided.
pub fn parse_niri_windows_with_workspaces(
    json: &str,
    workspaces_json: Option<&str>,
) -> Vec<WindowEntry> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let workspace_map = workspaces_json
        .map(parse_niri_workspaces)
        .unwrap_or_default();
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
        if app_class == SELF_APP_ID || (title.is_empty() && app_class.is_empty()) {
            continue;
        }
        let workspace = item.get("workspace_id").and_then(Value::as_u64).map(|w| {
            workspace_map
                .get(&w)
                .cloned()
                .unwrap_or_else(|| w.to_string())
        });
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

fn split_first_token(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    match s.find(char::is_whitespace) {
        Some(idx) => Some((&s[..idx], &s[idx..])),
        None => Some((s, "")),
    }
}

fn split_wmctrl_class_and_title<'a>(
    rest: &'a str,
    hostname: Option<&str>,
) -> Option<(&'a str, &'a str)> {
    if let Some(host) = hostname.filter(|h| !h.is_empty()) {
        let mut chars = rest.char_indices().peekable();
        // WM_CLASS always has at least one token before the hostname column.
        while chars.next_if(|(_, c)| !c.is_whitespace()).is_some() {}
        while let Some(&(ws_start, _)) = chars.peek() {
            while chars.next_if(|(_, c)| c.is_whitespace()).is_some() {}
            let Some(&(tok_start, _)) = chars.peek() else {
                break;
            };
            while chars.next_if(|(_, c)| !c.is_whitespace()).is_some() {}
            let tok_end = chars.peek().map_or(rest.len(), |&(i, _)| i);
            if &rest[tok_start..tok_end] == host {
                let wm_class = rest[..ws_start].trim_end();
                let title = rest[tok_end..].trim_start();
                return Some((wm_class, title));
            }
        }
    }
    let (wm_class, after_class) = split_first_token(rest)?;
    let (_host, after_host) = split_first_token(after_class)?;
    Some((wm_class, after_host.trim_start()))
}

#[cfg(target_os = "linux")]
fn current_hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
        return None;
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let host = std::str::from_utf8(&buf[..len]).ok()?.trim();
    (!host.is_empty()).then(|| host.to_string())
}

#[cfg(not(target_os = "linux"))]
fn current_hostname() -> Option<String> {
    None
}

/// Parse text output from `wmctrl -lx`.
pub fn parse_wmctrl_list(output: &str) -> Vec<WindowEntry> {
    parse_wmctrl_list_with_host(output, current_hostname().as_deref())
}

/// Parse text output from `wmctrl -lx`, using `hostname` to locate the host
/// column when `WM_CLASS` contains spaces.
pub fn parse_wmctrl_list_with_host(output: &str, hostname: Option<&str>) -> Vec<WindowEntry> {
    let mut windows = Vec::new();
    for line in output.lines() {
        let Some((id, after_id)) = split_first_token(line) else {
            continue;
        };
        let Some((desktop, after_desktop)) = split_first_token(after_id) else {
            continue;
        };
        let rest = after_desktop.trim_start();
        if rest.is_empty() {
            continue;
        }
        let Some((wm_class, title_str)) = split_wmctrl_class_and_title(rest, hostname) else {
            continue;
        };
        let title = title_str.to_string();
        let app_class = wm_class
            .rsplit('.')
            .next()
            .unwrap_or(wm_class)
            .trim()
            .to_string();
        if app_class.eq_ignore_ascii_case("fletch")
            || app_class == SELF_APP_ID
            || (title.is_empty() && app_class.is_empty())
        {
            continue;
        }
        let workspace = if desktop == "-1" {
            None
        } else if let Ok(n) = desktop.parse::<u64>() {
            Some((n + 1).to_string())
        } else {
            Some(desktop.to_string())
        };
        windows.push(WindowEntry {
            id: id.to_string(),
            title: if title.is_empty() {
                app_class.clone()
            } else {
                title
            },
            app_class,
            workspace,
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
            let workspaces = run_stdout("niri", &["msg", "--json", "workspaces"]);
            return parse_niri_windows_with_workspaces(&out, workspaces.as_deref());
        }
        if std::env::var_os("DISPLAY").is_some()
            && let Some(out) = run_stdout("wmctrl", &["-lx"])
        {
            return parse_wmctrl_list_with_host(&out, current_hostname().as_deref());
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

#[cfg(target_os = "linux")]
fn run_focus(program: &str, args: &[&str]) -> io::Result<()> {
    let mut cmd = Command::new(program);
    crate::sanitize_child_env(&mut cmd);
    let status = cmd
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!("{program} exited with {status}")));
    }
    Ok(())
}

/// Focus a running window returned by `list_windows()`.
pub fn focus_window(win: &WindowEntry) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    match win.backend {
        WindowBackend::Umbriel => run_focus("umbriel", &["msg", "window-focus", &win.id]),
        WindowBackend::Hyprland => {
            let target = format!("address:{}", win.id);
            run_focus("hyprctl", &["dispatch", "focuswindow", &target])
        }
        WindowBackend::Sway => {
            let target = format!("[con_id={}] focus", win.id);
            run_focus("swaymsg", &[&target])
        }
        WindowBackend::Niri => {
            run_focus("niri", &["msg", "action", "focus-window", "--id", &win.id])
        }
        WindowBackend::X11 => run_focus("wmctrl", &["-ia", &win.id]),
        WindowBackend::Windows => focus_window_win32(&win.id),
    }

    #[cfg(not(target_os = "linux"))]
    match win.backend {
        WindowBackend::Windows => focus_window_win32(&win.id),
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "window backend unsupported on this OS",
        )),
    }
}

#[cfg(target_os = "linux")]
fn run_stdout(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    crate::sanitize_child_env(&mut cmd);
    let output = cmd.args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

#[cfg(target_os = "windows")]
fn list_windows_win32() -> Vec<WindowEntry> {
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible, WS_EX_TOOLWINDOW,
    };
    use windows::core::BOOL;

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex_style & WS_EX_TOOLWINDOW.0 != 0 {
                return BOOL(1);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == std::process::id() {
                return BOOL(1);
            }
            let mut cloaked = 0u32;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                core::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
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
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindow, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };

    let raw = id
        .parse::<isize>()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid window handle"))?;
    let hwnd = HWND(raw as *mut core::ffi::c_void);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "window no longer exists",
            ));
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if !SetForegroundWindow(hwnd).as_bool() {
            return Err(io::Error::other("failed to bring window to foreground"));
        }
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
            {"id":7,"title":"Cargo.toml - Helix","app_id":"foot","workspace_id":17},
            {"id":8,"title":"Browser","app_id":"firefox","workspace_id":23}
        ]"#;
        let workspaces = r#"[
            {"id":17,"idx":2,"name":null},
            {"id":23,"idx":3,"name":"web"}
        ]"#;
        let wins = parse_niri_windows_with_workspaces(json, Some(workspaces));
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].id, "7");
        assert_eq!(wins[0].workspace.as_deref(), Some("2"));
        assert_eq!(wins[1].workspace.as_deref(), Some("web"));
        assert_eq!(wins[0].backend, WindowBackend::Niri);

        let fallback = parse_niri_windows(json);
        assert_eq!(fallback[0].workspace.as_deref(), Some("17"));
    }

    #[test]
    fn parses_wmctrl_list() {
        let text = "0x03600003  0 code.Code host-pc main.rs - Visual Studio Code\n\
                    0x04000001 -1 panel.Panel host-pc Top Panel\n\
                    0x05000002  2 code - oss.Code - OSS host-pc app.rs - Code\n";
        let wins = parse_wmctrl_list_with_host(text, Some("host-pc"));
        assert_eq!(wins.len(), 3);
        assert_eq!(wins[0].app_class, "Code");
        assert_eq!(wins[0].title, "main.rs - Visual Studio Code");
        assert_eq!(wins[0].workspace.as_deref(), Some("1"));
        assert_eq!(wins[1].workspace, None);
        assert_eq!(wins[2].app_class, "Code - OSS");
        assert_eq!(wins[2].title, "app.rs - Code");
        assert_eq!(wins[2].workspace.as_deref(), Some("3"));
    }
}
