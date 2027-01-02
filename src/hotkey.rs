use fletch_core::ipc::IpcCommand;
use tokio::sync::mpsc::UnboundedSender;

#[cfg(target_os = "windows")]
mod win {
    use crate::keybinds::KeyChord;
    use fletch_core::ipc::IpcCommand;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::thread::JoinHandle;
    use tokio::sync::mpsc::UnboundedSender;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
        VK_SPACE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetMessageW, MSG, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
    };

    const HOTKEY_ID_TOGGLE: i32 = 1;
    const HOTKEY_ID_CLIPBOARD: i32 = 2;

    static HOTKEY_THREAD_ID: AtomicU32 = AtomicU32::new(0);
    static HOTKEY_THREAD: OnceLock<Mutex<Option<JoinHandle<()>>>> = OnceLock::new();

    fn thread_slot() -> &'static Mutex<Option<JoinHandle<()>>> {
        HOTKEY_THREAD.get_or_init(|| Mutex::new(None))
    }

    fn mods_for(chord: KeyChord) -> u32 {
        let mut mods = MOD_NOREPEAT;
        if chord.alt {
            mods |= MOD_ALT;
        }
        if chord.ctrl {
            mods |= MOD_CONTROL;
        }
        if chord.shift {
            mods |= MOD_SHIFT;
        }
        if chord.super_key {
            mods |= MOD_WIN;
        }
        mods
    }

    pub fn start(toggle_spec: &str, clipboard_spec: &str, tx: UnboundedSender<IpcCommand>) {
        let toggle = KeyChord::parse_global(toggle_spec);
        let clipboard = KeyChord::parse_global(clipboard_spec).filter(|cb| Some(*cb) != toggle);

        let handle = std::thread::spawn(move || {
            HOTKEY_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::Release);

            let mut toggle_registered = false;
            if let Some(hk) = toggle
                && let Some(vk) = hk.to_win_vk()
            {
                toggle_registered = unsafe {
                    RegisterHotKey(core::ptr::null_mut(), HOTKEY_ID_TOGGLE, mods_for(hk), vk) != 0
                };
            }
            if !toggle_registered {
                toggle_registered = unsafe {
                    RegisterHotKey(
                        core::ptr::null_mut(),
                        HOTKEY_ID_TOGGLE,
                        MOD_ALT | MOD_NOREPEAT,
                        VK_SPACE as u32,
                    ) != 0
                        || RegisterHotKey(
                            core::ptr::null_mut(),
                            HOTKEY_ID_TOGGLE,
                            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                            VK_SPACE as u32,
                        ) != 0
                };
            }

            let mut clip_registered = false;
            if let Some(hk) = clipboard
                && let Some(vk) = hk.to_win_vk()
            {
                clip_registered = unsafe {
                    RegisterHotKey(core::ptr::null_mut(), HOTKEY_ID_CLIPBOARD, mods_for(hk), vk)
                        != 0
                };
            }

            if !toggle_registered && !clip_registered {
                HOTKEY_THREAD_ID.store(0, Ordering::Release);
                return;
            }

            let mut msg: MSG = unsafe { core::mem::zeroed() };
            unsafe {
                while GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) > 0 {
                    if msg.message == WM_HOTKEY {
                        match msg.wParam as i32 {
                            HOTKEY_ID_TOGGLE => {
                                let _ = tx.send(IpcCommand::Toggle);
                            }
                            HOTKEY_ID_CLIPBOARD => {
                                let _ = tx.send(IpcCommand::Clipboard);
                            }
                            _ => {}
                        }
                    }
                }
                if toggle_registered {
                    let _ = UnregisterHotKey(core::ptr::null_mut(), HOTKEY_ID_TOGGLE);
                }
                if clip_registered {
                    let _ = UnregisterHotKey(core::ptr::null_mut(), HOTKEY_ID_CLIPBOARD);
                }
            }
            HOTKEY_THREAD_ID.store(0, Ordering::Release);
        });

        if let Ok(mut guard) = thread_slot().lock() {
            *guard = Some(handle);
        }
    }

    pub fn shutdown() {
        let tid = HOTKEY_THREAD_ID.swap(0, Ordering::AcqRel);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
            }
        }
        let handle = thread_slot().lock().ok().and_then(|mut g| g.take());
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    pub fn reload(toggle_spec: &str, clipboard_spec: &str, tx: UnboundedSender<IpcCommand>) {
        shutdown();
        start(toggle_spec, clipboard_spec, tx);
    }
}

#[cfg(target_os = "windows")]
pub fn start(toggle_spec: &str, clipboard_spec: &str, tx: UnboundedSender<IpcCommand>) {
    win::start(toggle_spec, clipboard_spec, tx);
}

#[cfg(target_os = "windows")]
pub fn reload(toggle_spec: &str, clipboard_spec: &str, tx: UnboundedSender<IpcCommand>) {
    win::reload(toggle_spec, clipboard_spec, tx);
}

#[cfg(target_os = "windows")]
pub fn shutdown() {
    win::shutdown();
}

#[cfg(not(target_os = "windows"))]
pub fn start(_toggle_spec: &str, _clipboard_spec: &str, _tx: UnboundedSender<IpcCommand>) {
    // On Linux/Wayland, desktop environments and compositors bind `fletch --toggle`
    // and `fletch --clipboard` directly over the IPC socket.
}

#[cfg(not(target_os = "windows"))]
pub fn reload(_toggle_spec: &str, _clipboard_spec: &str, _tx: UnboundedSender<IpcCommand>) {}

#[cfg(not(target_os = "windows"))]
pub fn shutdown() {}
