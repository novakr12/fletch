use tokio::sync::mpsc::UnboundedSender;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    Toggle,
    OpenClipboard,
    OpenSettings,
    ReloadIndex,
    Quit,
}

#[cfg(target_os = "linux")]
pub fn start(tx: UnboundedSender<TrayEvent>) {
    use ksni::menu::{MenuItem, StandardItem};
    use ksni::{Icon, ToolTip, Tray, TrayMethods};

    struct FletchTray {
        tx: UnboundedSender<TrayEvent>,
        icons: Vec<Icon>,
    }

    impl FletchTray {
        fn send(&self, ev: TrayEvent) {
            let _ = self.tx.send(ev);
        }
    }

    impl Tray for FletchTray {
        fn id(&self) -> String {
            "io.github.novakr12.Fletch".to_string()
        }

        fn title(&self) -> String {
            "Fletch".to_string()
        }

        fn icon_pixmap(&self) -> Vec<Icon> {
            self.icons.clone()
        }

        fn tool_tip(&self) -> ToolTip {
            ToolTip {
                title: "Fletch".to_string(),
                description: "Command palette & launcher".to_string(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32, _xdg_token: Option<String>) {
            self.send(TrayEvent::Toggle);
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            vec![
                StandardItem {
                    label: "Toggle Fletch".to_string(),
                    activate: Box::new(|this: &mut Self, _| this.send(TrayEvent::Toggle)),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Clipboard History".to_string(),
                    activate: Box::new(|this: &mut Self, _| this.send(TrayEvent::OpenClipboard)),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Settings".to_string(),
                    activate: Box::new(|this: &mut Self, _| this.send(TrayEvent::OpenSettings)),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Reload Index".to_string(),
                    activate: Box::new(|this: &mut Self, _| this.send(TrayEvent::ReloadIndex)),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: "Quit".to_string(),
                    activate: Box::new(|this: &mut Self, _| this.send(TrayEvent::Quit)),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    // StatusNotifierItem expects big-endian ARGB pixmaps, so swizzle from RGBA.
    let mut icons = Vec::new();
    for px in [24u32, 48u32] {
        if let Some(rgba) = crate::icons::tray_rgba(px) {
            let argb: Vec<u8> = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|[r, g, b, a]| [*a, *r, *g, *b])
                .collect();
            icons.push(Icon {
                width: px as i32,
                height: px as i32,
                data: argb,
            });
        }
    }

    tokio::spawn(async move {
        let tray = FletchTray { tx, icons };
        // Register even if the desktop tray host starts up after Fletch.
        let _ = tray.assume_sni_available(true).spawn().await;
    });
}

#[cfg(target_os = "windows")]
static TRAY_THREAD_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

#[cfg(target_os = "windows")]
static TRAY_WINDOW: std::sync::atomic::AtomicPtr<core::ffi::c_void> =
    std::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

#[cfg(target_os = "windows")]
const HIGHEST_TRAY_ICON_ID: u32 = 4;

#[cfg(target_os = "windows")]
pub fn start(tx: UnboundedSender<TrayEvent>) {
    use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use std::sync::atomic::Ordering;
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, TranslateMessage,
    };

    std::thread::spawn(move || {
        TRAY_THREAD_ID.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
        let menu = Menu::new();
        let toggle = MenuItem::with_id("toggle", "Toggle Fletch", true, None);
        let clip = MenuItem::with_id("clipboard", "Clipboard History", true, None);
        let settings = MenuItem::with_id("settings", "Settings", true, None);
        let reload = MenuItem::with_id("reload", "Reload Index", true, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);

        let _ = menu.append(&toggle);
        let _ = menu.append(&clip);
        let _ = menu.append(&settings);
        let _ = menu.append(&reload);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&quit);

        let icon = crate::icons::tray_rgba(32).and_then(|rgba| Icon::from_rgba(rgba, 32, 32).ok());

        let mut builder = TrayIconBuilder::new()
            .with_tooltip("Fletch")
            .with_menu(Box::new(menu));
        if let Some(icon) = icon {
            builder = builder.with_icon(icon);
        }
        let Ok(tray) = builder.build() else {
            return;
        };
        TRAY_WINDOW.store(tray.window_handle(), Ordering::Release);

        let tx_menu = tx.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |ev: MenuEvent| {
            let mapped = match ev.id().0.as_str() {
                "toggle" => Some(TrayEvent::Toggle),
                "clipboard" => Some(TrayEvent::OpenClipboard),
                "settings" => Some(TrayEvent::OpenSettings),
                "reload" => Some(TrayEvent::ReloadIndex),
                "quit" => Some(TrayEvent::Quit),
                _ => None,
            };
            if let Some(e) = mapped {
                let _ = tx_menu.send(e);
            }
        })));

        TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                let _ = tx.send(TrayEvent::Toggle);
            }
        }));

        let mut msg: MSG = unsafe { core::mem::zeroed() };
        unsafe {
            while GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    });
}

#[cfg(target_os = "windows")]
pub fn show_note(title: &str, body: &str) {
    use windows_sys::Win32::UI::Shell::{
        NIF_INFO, NIIF_RESPECT_QUIET_TIME, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
    };

    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: TRAY_WINDOW.load(std::sync::atomic::Ordering::Acquire),
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_RESPECT_QUIET_TIME,
        ..unsafe { core::mem::zeroed() }
    };
    copy_text(&mut data.szInfoTitle, title);
    copy_text(&mut data.szInfo, body);
    for id in 1..=HIGHEST_TRAY_ICON_ID {
        data.uID = id;
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } != 0 {
            break;
        }
    }
}

#[cfg(any(target_os = "windows", test))]
fn copy_text(target: &mut [u16], text: &str) {
    let mut used = 0;
    for letter in text.chars() {
        let end = used + letter.len_utf16();
        if end >= target.len() {
            break;
        }
        letter.encode_utf16(&mut target[used..end]);
        used = end;
    }
    target[used..].fill(0);
}

#[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
pub fn start(_tx: UnboundedSender<TrayEvent>) {}

#[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
pub fn show_note(_title: &str, _body: &str) {}

#[cfg(target_os = "windows")]
pub fn shutdown() {
    use std::sync::atomic::Ordering;
    use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};

    let tid = TRAY_THREAD_ID.swap(0, Ordering::AcqRel);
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
    use super::copy_text;

    #[test]
    fn long_notes_are_cut_between_letters() {
        let mut target = [7u16; 6];
        copy_text(&mut target, "abcd😀");
        assert_eq!(target, [97, 98, 99, 100, 0, 0]);
    }
}
