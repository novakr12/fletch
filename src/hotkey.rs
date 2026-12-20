use fletch_core::ipc::IpcCommand;
use tokio::sync::mpsc::UnboundedSender;

#[cfg(target_os = "windows")]
pub fn start(tx: UnboundedSender<IpcCommand>) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, RegisterHotKey, UnregisterHotKey, VK_SPACE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG, WM_HOTKEY};

    std::thread::spawn(move || {
        const HOTKEY_ID: i32 = 1;
        let registered = unsafe {
            RegisterHotKey(core::ptr::null_mut(), HOTKEY_ID, MOD_ALT, VK_SPACE as u32) != 0
                || RegisterHotKey(
                    core::ptr::null_mut(),
                    HOTKEY_ID,
                    MOD_CONTROL | MOD_ALT,
                    VK_SPACE as u32,
                ) != 0
        };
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
pub fn start(_tx: UnboundedSender<IpcCommand>) {
    // On Linux/Wayland, desktop environments and compositors bind `fletch --toggle`
    // directly over the IPC socket.
}
