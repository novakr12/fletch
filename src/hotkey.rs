use fletch_core::ipc::IpcCommand;
use tokio::sync::mpsc::UnboundedSender;

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParsedHotkey {
    alt: bool,
    ctrl: bool,
    shift: bool,
    win: bool,
    vk: u32,
}

#[cfg(any(target_os = "windows", test))]
fn parse_hotkey(spec: &str) -> Option<ParsedHotkey> {
    let mut alt = false;
    let mut ctrl = false;
    let mut shift = false;
    let mut win = false;
    let mut vk: Option<u32> = None;

    for raw in spec.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        match raw.to_ascii_lowercase().as_str() {
            "alt" => alt = true,
            "ctrl" | "control" => ctrl = true,
            "shift" => shift = true,
            "super" | "win" | "meta" | "mod" => win = true,
            "space" => vk = Some(0x20),
            "return" | "enter" => vk = Some(0x0D),
            "tab" => vk = Some(0x09),
            "esc" | "escape" => vk = Some(0x1B),
            s if s.len() == 1 => {
                let b = s.as_bytes()[0];
                if b.is_ascii_alphanumeric() {
                    vk = Some(u32::from(b.to_ascii_uppercase()));
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }

    let vk = vk?;
    if !alt && !ctrl && !shift && !win {
        return None;
    }
    Some(ParsedHotkey {
        alt,
        ctrl,
        shift,
        win,
        vk,
    })
}

#[cfg(target_os = "windows")]
static HOTKEY_THREAD_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(target_os = "windows")]
pub fn start(hotkey_spec: &str, tx: UnboundedSender<IpcCommand>) {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey, VK_SPACE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

    let parsed = parse_hotkey(hotkey_spec);
    std::thread::spawn(move || {
        HOTKEY_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
        const HOTKEY_ID: i32 = 1;

        let mut registered = false;
        if let Some(hk) = parsed {
            let mut mods = 0u32;
            if hk.alt {
                mods |= MOD_ALT;
            }
            if hk.ctrl {
                mods |= MOD_CONTROL;
            }
            if hk.shift {
                mods |= MOD_SHIFT;
            }
            if hk.win {
                mods |= MOD_WIN;
            }
            registered =
                unsafe { RegisterHotKey(core::ptr::null_mut(), HOTKEY_ID, mods, hk.vk) != 0 };
        }
        if !registered {
            registered = unsafe {
                RegisterHotKey(core::ptr::null_mut(), HOTKEY_ID, MOD_ALT, VK_SPACE as u32) != 0
                    || RegisterHotKey(
                        core::ptr::null_mut(),
                        HOTKEY_ID,
                        MOD_CONTROL | MOD_ALT,
                        VK_SPACE as u32,
                    ) != 0
            };
        }
        if !registered {
            return;
        }
        let mut msg: MSG = unsafe { core::mem::zeroed() };
        unsafe {
            while GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) > 0 {
                if msg.message == WM_HOTKEY && msg.wParam as i32 == HOTKEY_ID {
                    let _ = tx.send(IpcCommand::Toggle);
                }
            }
            let _ = UnregisterHotKey(core::ptr::null_mut(), HOTKEY_ID);
        }
    });
}

#[cfg(not(target_os = "windows"))]
pub fn start(_hotkey_spec: &str, _tx: UnboundedSender<IpcCommand>) {
    // On Linux/Wayland, desktop environments and compositors bind `fletch --toggle`
    // directly over the IPC socket.
}

#[cfg(target_os = "windows")]
pub fn shutdown() {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

    let tid = HOTKEY_THREAD_ID.swap(0, Ordering::AcqRel);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn shutdown() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_windows_hotkey_chords() {
        assert_eq!(
            parse_hotkey("Alt+Space"),
            Some(ParsedHotkey {
                alt: true,
                ctrl: false,
                shift: false,
                win: false,
                vk: 0x20,
            })
        );
        assert_eq!(
            parse_hotkey("Ctrl+Alt+K"),
            Some(ParsedHotkey {
                alt: true,
                ctrl: true,
                shift: false,
                win: false,
                vk: u32::from(b'K'),
            })
        );
        assert_eq!(parse_hotkey("Space"), None);
        assert_eq!(parse_hotkey("Alt+UnknownKey"), None);
    }
}
