use crate::config::data_dir;
use crate::{now_unix_secs, write_file_atomic};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
#[cfg(target_os = "linux")]
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "windows"))]
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
#[cfg(target_os = "linux")]
use std::time::Duration;

pub const MAX_IMAGE_PNG_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_CLIPBOARD_TEXT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_IMAGE_DIM: u32 = 8192;
pub const MAX_IMAGE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;
const MAX_PREVIEW_CHARS: usize = 120;
#[cfg(target_os = "linux")]
const MAX_TYPE_LIST_BYTES: usize = 64 * 1024;
#[cfg(target_os = "linux")]
const WL_PASTE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipboardKind {
    Text,
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardItem {
    pub id: String,
    pub kind: ClipboardKind,
    pub content: String,
    pub preview: String,
    pub image_path: Option<PathBuf>,
    pub width: u32,
    pub height: u32,
    pub pinned: bool,
    pub created_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardHistory {
    pub items: Vec<ClipboardItem>,
}

/// Outcome of polling the OS clipboard off the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolledClipboard {
    Unchanged,
    Text(String),
    ImageDuplicate(String),
    ImageNew(ClipboardItem),
}

pub fn clipboard_history_path() -> PathBuf {
    data_dir().join("clipboard.json")
}

pub fn clipboard_images_dir() -> PathBuf {
    data_dir().join("clipboard")
}

pub fn text_id(text: &str) -> String {
    format!("txt:{:016x}", fnv1a_64(text.as_bytes()))
}

fn image_id_from_hash(hash: u64, width: u32, height: u32) -> String {
    format!("img:{width}x{height}:{hash:016x}")
}

pub fn image_id(rgba: &[u8]) -> String {
    format!("img:{:016x}", fnv1a_64(rgba))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn fnv1a_64_mix_dims(bytes: &[u8], width: u32, height: u32) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for b in width.to_le_bytes().into_iter().chain(height.to_le_bytes()) {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn make_preview(text: &str) -> String {
    let mut out = String::with_capacity(MAX_PREVIEW_CHARS);
    let mut count = 0usize;
    for word in text.split_whitespace() {
        if count > 0 {
            if count + 1 >= MAX_PREVIEW_CHARS {
                out.push('…');
                return out;
            }
            out.push(' ');
            count += 1;
        }
        for ch in word.chars() {
            if count + 1 >= MAX_PREVIEW_CHARS {
                out.push('…');
                return out;
            }
            out.push(ch);
            count += 1;
        }
    }
    out
}

/// Build safe decoder limits for untrusted clipboard PNGs.
pub fn safe_image_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC_BYTES);
    limits
}

/// Decode a PNG buffer with strict dimension and memory caps.
pub fn decode_png_limited(bytes: &[u8]) -> Option<image::DynamicImage> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_PNG_BYTES {
        return None;
    }
    let mut reader =
        image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Png);
    reader.limits(safe_image_limits());
    reader.decode().ok()
}

impl ClipboardHistory {
    pub fn load() -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = data_dir();
            let _ = fs::create_dir_all(&dir);
            let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        }
        Self::load_from(&clipboard_history_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut history: Self = match serde_json::from_str(&raw) {
            Ok(h) => h,
            Err(_) => {
                crate::backup_corrupt_file(path);
                Self::default()
            }
        };
        history.normalize_order();
        history
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec(self).map_err(io::Error::other)?;
        write_file_atomic(path, &json)
    }

    /// Push a text item (capped at `MAX_CLIPBOARD_TEXT_BYTES`), deduplicating by
    /// FNV-1a hash while keeping pinned items at the top.
    pub fn push_text(&mut self, text: String, max_items: usize) -> bool {
        if text.trim().is_empty() || text.len() > MAX_CLIPBOARD_TEXT_BYTES {
            return false;
        }
        let id = text_id(&text);
        let now = now_unix_secs();

        if self.bump_existing(&id, now) {
            return true;
        }
        if self.items.iter().any(|item| item.id == id) {
            return false;
        }

        let item = ClipboardItem {
            id,
            kind: ClipboardKind::Text,
            preview: make_preview(&text),
            content: text,
            image_path: None,
            width: 0,
            height: 0,
            pinned: false,
            created_at: now,
        };
        let dest = self.pinned_count();
        self.items.insert(dest, item);
        self.trim_to(max_items);
        true
    }

    /// Insert an already-prepared `ClipboardItem` (e.g. encoded on a background thread).
    pub fn push_prepared_item(&mut self, item: ClipboardItem, max_items: usize) -> bool {
        if self.bump_existing(&item.id, item.created_at) {
            delete_image_file(&item);
            return true;
        }
        if self.items.iter().any(|existing| existing.id == item.id) {
            delete_image_file(&item);
            return false;
        }
        let dest = self.pinned_count();
        self.items.insert(dest, item);
        self.trim_to(max_items);
        true
    }

    /// Move an existing item with `id` to the top of its pinned/unpinned section.
    /// Returns `Some(true)` if moved, `Some(false)` if already at the top, `None` if missing.
    pub fn bump_id(&mut self, id: &str) -> Option<bool> {
        let now = now_unix_secs();
        let pos = self.items.iter().position(|item| item.id == id)?;
        let dest = if self.items[pos].pinned {
            0
        } else {
            self.pinned_count()
        };
        if pos == dest {
            return Some(false);
        }
        let mut existing = self.items.remove(pos);
        existing.created_at = now;
        self.items.insert(dest, existing);
        Some(true)
    }

    fn bump_existing(&mut self, id: &str, now: u64) -> bool {
        let Some(pos) = self.items.iter().position(|item| item.id == id) else {
            return false;
        };
        let dest = if self.items[pos].pinned {
            0
        } else {
            self.pinned_count()
        };
        if pos == dest {
            return false;
        }
        let mut existing = self.items.remove(pos);
        existing.created_at = now;
        self.items.insert(dest, existing);
        true
    }

    /// Encode an RGBA image to PNG under `images_dir` (capped at 16 MiB) and push it.
    pub fn push_image_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        images_dir: &Path,
        max_items: usize,
    ) -> io::Result<bool> {
        let expected_len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "image size overflow"))?;
        if rgba.len() < expected_len || width == 0 || height == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid RGBA image buffer",
            ));
        }

        let hash_val = fnv1a_64_mix_dims(&rgba[..expected_len], width, height);
        let id = image_id_from_hash(hash_val, width, height);
        let now = now_unix_secs();

        if self.bump_existing(&id, now) {
            return Ok(true);
        }
        if self.items.iter().any(|item| item.id == id) {
            return Ok(false);
        }

        let Some(item) = encode_rgba_item(
            &rgba[..expected_len],
            width,
            height,
            hash_val,
            id,
            images_dir,
        )?
        else {
            return Ok(false);
        };
        let dest = self.pinned_count();
        self.items.insert(dest, item);
        self.trim_to(max_items);
        Ok(true)
    }

    pub fn toggle_pin(&mut self, id: &str) -> bool {
        let Some(pos) = self.items.iter().position(|i| i.id == id) else {
            return false;
        };
        let mut item = self.items.remove(pos);
        item.pinned = !item.pinned;
        if item.pinned {
            self.items.insert(0, item);
        } else {
            let start = self.pinned_count();
            let rel = self.items[start..]
                .iter()
                .position(|i| i.created_at <= item.created_at)
                .unwrap_or(self.items.len() - start);
            self.items.insert(start + rel, item);
        }
        true
    }

    fn pinned_count(&self) -> usize {
        self.items.iter().take_while(|i| i.pinned).count()
    }

    fn normalize_order(&mut self) {
        let mut pinned = Vec::new();
        let mut unpinned = Vec::new();
        for item in self.items.drain(..) {
            if item.pinned {
                pinned.push(item);
            } else {
                unpinned.push(item);
            }
        }
        pinned.extend(unpinned);
        self.items = pinned;
    }

    pub fn remove(&mut self, id: &str) -> bool {
        if let Some(pos) = self.items.iter().position(|i| i.id == id) {
            let removed = self.items.remove(pos);
            delete_image_file(&removed);
            return true;
        }
        false
    }

    pub fn clear_unpinned(&mut self) {
        let mut keep = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if item.pinned {
                keep.push(item);
            } else {
                delete_image_file(&item);
            }
        }
        self.items = keep;
    }

    pub fn clear_all(&mut self) {
        for item in self.items.drain(..) {
            delete_image_file(&item);
        }
    }

    fn trim_to(&mut self, max_items: usize) {
        while self.items.len() > max_items {
            if let Some(pos) = self.items.iter().rposition(|i| !i.pinned) {
                let removed = self.items.remove(pos);
                delete_image_file(&removed);
            } else {
                break;
            }
        }
    }
}

fn encode_rgba_item(
    rgba: &[u8],
    width: u32,
    height: u32,
    hash_val: u64,
    id: String,
    images_dir: &Path,
) -> io::Result<Option<ClipboardItem>> {
    let mut png_bytes = Vec::new();
    {
        use image::ImageEncoder;
        let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
        encoder
            .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
            .map_err(io::Error::other)?;
    }
    store_png_item(&png_bytes, width, height, hash_val, id, images_dir).map(Some)
}

fn store_png_item(
    png_bytes: &[u8],
    width: u32,
    height: u32,
    hash_val: u64,
    id: String,
    images_dir: &Path,
) -> io::Result<ClipboardItem> {
    if png_bytes.len() > MAX_IMAGE_PNG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "clipboard image exceeds 16 MiB limit",
        ));
    }
    fs::create_dir_all(images_dir)?;
    let image_path = images_dir.join(format!("{hash_val:016x}.png"));
    write_file_atomic(&image_path, png_bytes)?;
    Ok(ClipboardItem {
        id,
        kind: ClipboardKind::Image,
        content: image_path.to_string_lossy().into_owned(),
        preview: format!(
            "Image {width}×{height} ({} KB)",
            png_bytes.len().div_ceil(1024)
        ),
        image_path: Some(image_path),
        width,
        height,
        pinned: false,
        created_at: now_unix_secs(),
    })
}

fn delete_image_file(item: &ClipboardItem) {
    if let Some(path) = &item.image_path {
        let _ = fs::remove_file(path);
    }
}

#[cfg(target_os = "linux")]
fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
}

#[cfg(target_os = "linux")]
pub fn spawn_wayland_watcher() -> Option<tokio::process::Child> {
    if !is_wayland() {
        return None;
    }
    let mut cmd = tokio::process::Command::new("wl-paste");
    cmd.args(["--watch", "printf", "1\n"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn().ok()
}

/// Sender used by the Windows clipboard-listener window procedure to wake the
/// async stream. `None` until a listener thread has been started.
#[cfg(target_os = "windows")]
static WIN_CLIP_TX: Mutex<Option<tokio::sync::mpsc::UnboundedSender<()>>> = Mutex::new(None);

/// Event-driven clipboard listener for Windows.
///
/// Spawns a dedicated thread that registers a message-only window with
/// `AddClipboardFormatListener` and forwards every `WM_CLIPBOARDUPDATE` through
/// the returned channel, so no polling is needed. Returns `None` when the
/// listener cannot be set up (or its thread fails to start) so the caller can
/// fall back to polling. The thread tears its window down and exits once the
/// receiver is dropped.
#[cfg(target_os = "windows")]
pub fn spawn_windows_clipboard_watcher() -> Option<tokio::sync::mpsc::UnboundedReceiver<()>> {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc::SyncSender;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::DataExchange::{
        AddClipboardFormatListener, RemoveClipboardFormatListener,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        HWND_MESSAGE, MSG, PostQuitMessage, RegisterClassW, TranslateMessage, WINDOW_EX_STYLE,
        WINDOW_STYLE, WM_CLIPBOARDUPDATE, WNDCLASSW,
    };
    use windows::core::PCWSTR;

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_CLIPBOARDUPDATE {
            let delivered = {
                let slot = WIN_CLIP_TX.lock().unwrap_or_else(|e| e.into_inner());
                slot.as_ref().is_some_and(|tx| tx.send(()).is_ok())
            };
            if !delivered {
                // Nobody is listening any more: tear the window down so the
                // message loop below exits and the thread ends.
                unsafe {
                    let _ = RemoveClipboardFormatListener(hwnd);
                    let _ = DestroyWindow(hwnd);
                    PostQuitMessage(0);
                }
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// Create the message-only window, then pump messages until it is
    /// destroyed. Reports startup success (or failure) through `ready_tx`.
    fn clip_pump(class_name: Vec<u16>, ready_tx: SyncSender<bool>) {
        unsafe {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                let _ = ready_tx.send(false);
                return;
            }
            let created = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            );
            let Ok(hwnd) = created else {
                let _ = ready_tx.send(false);
                return;
            };
            if AddClipboardFormatListener(hwnd).is_err() {
                let _ = DestroyWindow(hwnd);
                let _ = ready_tx.send(false);
                return;
            }
            let _ = ready_tx.send(true);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
            let _ = RemoveClipboardFormatListener(hwnd);
            let _ = DestroyWindow(hwnd);
        }
    }

    static CLASS_SEQ: AtomicU32 = AtomicU32::new(0);
    let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<bool>(1);
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    {
        let mut slot = WIN_CLIP_TX.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(tx);
    }

    // A unique class name keeps restarts working even if a previous listener
    // thread is still winding down.
    let seq = CLASS_SEQ.fetch_add(1, Ordering::Relaxed);
    let class_name: Vec<u16> = format!("FletchClip{seq}\0").encode_utf16().collect();
    let spawned = std::thread::Builder::new()
        .name("fletch-clipboard-watcher".to_string())
        .spawn(move || clip_pump(class_name, ready_tx));

    if spawned.is_err() || !ready_rx.recv().unwrap_or(false) {
        let mut slot = WIN_CLIP_TX.lock().unwrap_or_else(|e| e.into_inner());
        *slot = None;
        return None;
    }
    Some(rx)
}

#[cfg(target_os = "linux")]
fn run_wl_paste_capped(args: &[&str], limit: usize) -> Option<Vec<u8>> {
    let mut cmd = Command::new("wl-paste");
    cmd.args(args);
    run_capped(cmd, limit, WL_PASTE_TIMEOUT)
}

#[cfg(target_os = "linux")]
fn run_capped(mut cmd: Command, limit: usize, timeout: Duration) -> Option<Vec<u8>> {
    use std::os::unix::process::CommandExt;
    use std::sync::mpsc::{RecvTimeoutError, channel};

    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .ok()?;
    let group = child.id() as i32;
    let (done_tx, done_rx) = channel::<()>();
    std::thread::spawn(move || {
        if done_rx.recv_timeout(timeout) == Err(RecvTimeoutError::Timeout) {
            unsafe { libc::kill(-group, libc::SIGKILL) };
        }
    });

    let mut buf = Vec::new();
    let read_res = child
        .stdout
        .take()
        .map(|stdout| stdout.take((limit as u64) + 1).read_to_end(&mut buf));
    let status = child.wait();
    drop(done_tx);
    let ok = matches!(read_res, Some(Ok(_))) && status.is_ok_and(|s| s.success());
    (ok && !buf.is_empty() && buf.len() <= limit).then_some(buf)
}

#[cfg(target_os = "linux")]
fn has_concealed_type(types: &str) -> bool {
    types.lines().any(|t| {
        let t = t.trim().to_ascii_lowercase();
        t.contains("passwordmanager") || t == "application/x-password"
    })
}

#[cfg(target_os = "linux")]
fn offers_only_image(types: &str) -> bool {
    let mut has_png = false;
    for t in types.lines().map(str::trim) {
        if t.starts_with("text/plain") || matches!(t, "UTF8_STRING" | "STRING" | "TEXT") {
            return false;
        }
        has_png |= t == "image/png";
    }
    has_png
}

#[cfg(target_os = "linux")]
fn x11_clipboard_types() -> Option<String> {
    use std::time::Instant;
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, CreateWindowAux, WindowClass};

    let (conn, screen) = x11rb::connect(None).ok()?;
    let window = conn.generate_id().ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    conn.create_window(
        0,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::new(),
    )
    .ok()?;
    let atom = |name: &[u8]| Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom);
    let targets = atom(b"TARGETS")?;
    conn.convert_selection(
        window,
        atom(b"CLIPBOARD")?,
        targets,
        targets,
        x11rb::CURRENT_TIME,
    )
    .ok()?;
    conn.flush().ok()?;

    let deadline = Instant::now() + Duration::from_millis(500);
    let property = loop {
        match conn.poll_for_event().ok()? {
            Some(Event::SelectionNotify(e)) => break e.property,
            Some(_) => {}
            None if Instant::now() >= deadline => return None,
            None => std::thread::sleep(Duration::from_millis(2)),
        }
    };
    if property == x11rb::NONE {
        return Some(String::new());
    }
    let reply = conn
        .get_property(true, window, property, AtomEnum::ANY, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    let mut types = String::new();
    for atom in reply.value32()? {
        let name = conn.get_atom_name(atom).ok()?.reply().ok()?.name;
        types.push_str(&String::from_utf8_lossy(&name));
        types.push('\n');
    }
    Some(types)
}

fn is_clipboard_concealed() -> bool {
    #[cfg(target_os = "linux")]
    {
        !is_wayland() && x11_clipboard_types().is_none_or(|types| has_concealed_type(&types))
    }
    #[cfg(target_os = "windows")]
    {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn RegisterClipboardFormatW(name: *const u16) -> u32;
            fn IsClipboardFormatAvailable(format: u32) -> i32;
        }
        let name: Vec<u16> = "ExcludeClipboardContentFromMonitorProcessing\0"
            .encode_utf16()
            .collect();
        unsafe {
            let format = RegisterClipboardFormatW(name.as_ptr());
            format != 0 && IsClipboardFormatAvailable(format) != 0
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        false
    }
}

fn with_persistent_arboard<R>(f: impl FnOnce(&mut arboard::Clipboard) -> Option<R>) -> Option<R> {
    static CB: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    let mutex = CB.get_or_init(|| Mutex::new(None));
    let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = arboard::Clipboard::new().ok();
    }
    let cb = guard.as_mut()?;
    f(cb)
}

/// Poll the OS clipboard completely off the UI thread.
/// Hashes/deduplicates images and writes new PNG files directly to `images_dir`.
pub fn poll_os_clipboard(
    last_id: Option<&str>,
    capture_images: bool,
    images_dir: &Path,
) -> PolledClipboard {
    #[cfg(target_os = "linux")]
    let skip_text = if is_wayland() {
        let Some(types) = run_wl_paste_capped(&["--list-types"], MAX_TYPE_LIST_BYTES) else {
            return PolledClipboard::Unchanged;
        };
        let types = String::from_utf8_lossy(&types);
        if has_concealed_type(&types) {
            return PolledClipboard::Unchanged;
        }
        offers_only_image(&types)
    } else {
        false
    };
    #[cfg(not(target_os = "linux"))]
    let skip_text = false;

    if !skip_text && let Some(text) = read_os_text() {
        if text.trim().is_empty() || text.len() > MAX_CLIPBOARD_TEXT_BYTES {
            return PolledClipboard::Unchanged;
        }
        let id = text_id(&text);
        if last_id == Some(id.as_str()) {
            return PolledClipboard::Unchanged;
        }
        if is_clipboard_concealed() {
            return PolledClipboard::Unchanged;
        }
        return PolledClipboard::Text(text);
    }

    if !capture_images {
        return PolledClipboard::Unchanged;
    }

    // Fast path on Wayland: hash raw PNG bytes before decoding pixels.
    #[cfg(target_os = "linux")]
    if is_wayland() {
        let Some(png_bytes) = run_wl_paste_capped(&["--type", "image/png"], MAX_IMAGE_PNG_BYTES)
        else {
            return PolledClipboard::Unchanged;
        };
        let hash = fnv1a_64(&png_bytes);
        let fast_id = format!("png:{hash:016x}");
        if last_id == Some(fast_id.as_str()) {
            return PolledClipboard::Unchanged;
        }
        let Some(img) = decode_png_limited(&png_bytes) else {
            return PolledClipboard::Unchanged;
        };
        let (w, h) = (img.width(), img.height());
        if w == 0 || h == 0 {
            return PolledClipboard::Unchanged;
        }
        let id = image_id_from_hash(hash, w, h);
        if last_id == Some(id.as_str()) {
            return PolledClipboard::Unchanged;
        }
        if images_dir.join(format!("{hash:016x}.png")).is_file() {
            return PolledClipboard::ImageDuplicate(id);
        }
        return match store_png_item(&png_bytes, w, h, hash, id, images_dir) {
            Ok(item) => PolledClipboard::ImageNew(item),
            Err(_) => PolledClipboard::Unchanged,
        };
    }

    let Some((rgba, w, h)) = read_os_image() else {
        return PolledClipboard::Unchanged;
    };
    if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
        return PolledClipboard::Unchanged;
    }
    let expected = match (w as usize)
        .checked_mul(h as usize)
        .and_then(|p| p.checked_mul(4))
    {
        Some(len) if rgba.len() >= len => len,
        _ => return PolledClipboard::Unchanged,
    };
    let hash = fnv1a_64_mix_dims(&rgba[..expected], w, h);
    let id = image_id_from_hash(hash, w, h);
    if last_id == Some(id.as_str()) {
        return PolledClipboard::Unchanged;
    }
    if images_dir.join(format!("{hash:016x}.png")).is_file() {
        return PolledClipboard::ImageDuplicate(id);
    }
    match encode_rgba_item(&rgba[..expected], w, h, hash, id, images_dir) {
        Ok(Some(item)) => PolledClipboard::ImageNew(item),
        _ => PolledClipboard::Unchanged,
    }
}

/// Read plain text from the OS clipboard (prefers `wl-paste` on Wayland, falls back to `arboard`).
pub fn read_os_text() -> Option<String> {
    #[cfg(target_os = "linux")]
    if is_wayland() {
        let out = run_wl_paste_capped(
            &["--no-newline", "--type", "text"],
            MAX_CLIPBOARD_TEXT_BYTES,
        )?;
        let text = String::from_utf8(out).ok()?;
        return (!text.is_empty()).then_some(text);
    }

    with_persistent_arboard(|cb| {
        let text = cb.get_text().ok()?;
        (!text.is_empty() && text.len() <= MAX_CLIPBOARD_TEXT_BYTES).then_some(text)
    })
}

/// Read an RGBA image from the OS clipboard (returns `(rgba_bytes, width, height)`).
pub fn read_os_image() -> Option<(Vec<u8>, u32, u32)> {
    #[cfg(target_os = "linux")]
    if is_wayland() {
        let out = run_wl_paste_capped(&["--type", "image/png"], MAX_IMAGE_PNG_BYTES)?;
        let img = decode_png_limited(&out)?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        return Some((rgba.into_raw(), w, h));
    }

    with_persistent_arboard(|cb| {
        let img = cb.get_image().ok()?;
        let w = u32::try_from(img.width).ok()?;
        let h = u32::try_from(img.height).ok()?;
        if w == 0 || h == 0 || w > MAX_IMAGE_DIM || h > MAX_IMAGE_DIM {
            return None;
        }
        Some((img.bytes.into_owned(), w, h))
    })
}

/// Write plain text to the OS clipboard (prefers `wl-copy` on Wayland, falls back to persistent `arboard`).
pub fn write_os_text(text: &str) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if is_wayland()
        && let Ok(mut child) = Command::new("wl-copy")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    {
        use io::Write;
        let wrote = child
            .stdin
            .take()
            .is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
        let status = child.wait();
        if wrote && status.is_ok_and(|s| s.success()) {
            return Ok(());
        }
    }

    let text_owned = text.to_string();
    with_persistent_arboard(|cb| cb.set_text(text_owned).ok())
        .ok_or_else(|| io::Error::other("failed to write text to clipboard"))
}

/// Write a PNG image file to the OS clipboard.
pub fn write_os_image_path(path: &Path) -> io::Result<()> {
    let bytes = fs::read(path)?;
    if bytes.len() > MAX_IMAGE_PNG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "image exceeds 16 MiB limit",
        ));
    }

    #[cfg(target_os = "linux")]
    if is_wayland()
        && let Ok(mut child) = Command::new("wl-copy")
            .args(["--type", "image/png"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    {
        use io::Write;
        let wrote = child
            .stdin
            .take()
            .is_some_and(|mut stdin| stdin.write_all(&bytes).is_ok());
        let status = child.wait();
        if wrote && status.is_ok_and(|s| s.success()) {
            return Ok(());
        }
    }

    let img = decode_png_limited(&bytes)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid or oversized PNG"))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    with_persistent_arboard(|cb| {
        cb.set_image(arboard::ImageData {
            width: w as usize,
            height: h as usize,
            bytes: std::borrow::Cow::Owned(img.into_raw()),
        })
        .ok()
    })
    .ok_or_else(|| io::Error::other("failed to write image to clipboard"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("fletch-cb-{label}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn dedups_text_and_preserves_pinned_on_trim() {
        let mut hist = ClipboardHistory::default();
        assert!(hist.push_text("first".to_string(), 2));
        let first_id = hist.items[0].id.clone();
        assert!(hist.toggle_pin(&first_id));
        assert!(hist.push_text("second".to_string(), 2));
        assert!(hist.push_text("third".to_string(), 2));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["first", "third"]);

        assert!(!hist.push_text("first".to_string(), 2));
        assert!(!hist.push_text("third".to_string(), 2));

        assert!(hist.push_text("fourth".to_string(), 3));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["first", "fourth", "third"]);
        assert!(hist.push_text("third".to_string(), 3));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["first", "third", "fourth"]);
    }

    #[test]
    fn pinned_items_stay_at_top_and_normalize_on_load() {
        let mut hist = ClipboardHistory::default();
        assert!(hist.push_text("one".to_string(), 10));
        assert!(hist.push_text("two".to_string(), 10));
        assert!(hist.push_text("three".to_string(), 10));
        let one_id = text_id("one");
        assert!(hist.toggle_pin(&one_id));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["one", "three", "two"]);

        assert!(hist.push_text("four".to_string(), 10));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["one", "four", "three", "two"]);

        let two_id = text_id("two");
        assert!(hist.toggle_pin(&two_id));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["two", "one", "four", "three"]);

        assert!(hist.toggle_pin(&two_id));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents[0], "one");
        assert!(hist.items[1..].iter().all(|i| !i.pinned));

        let dir = temp_dir("normalize");
        fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("clipboard.json");
        let mut unsorted = hist.clone();
        unsorted.items[0].pinned = false;
        unsorted.items[2].pinned = true;
        unsorted.save_to(&path).expect("save unsorted");

        let reloaded = ClipboardHistory::load_from(&path);
        assert!(reloaded.items[0].pinned);
        assert_eq!(reloaded.items[0].id, unsorted.items[2].id);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stores_and_cleans_up_image_files() {
        let dir = temp_dir("images");
        let mut hist = ClipboardHistory::default();
        let rgba = vec![
            255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        assert!(
            hist.push_image_rgba(&rgba, 2, 2, &dir, 10)
                .expect("push image")
        );
        let path = hist.items[0].image_path.clone().expect("image path");
        assert!(path.is_file());

        assert!(
            !hist
                .push_image_rgba(&rgba, 2, 2, &dir, 10)
                .expect("dedup image")
        );

        hist.clear_unpinned();
        assert!(hist.items.is_empty());
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_oversized_text_and_streams_preview() {
        let mut hist = ClipboardHistory::default();
        let huge = "a".repeat(MAX_CLIPBOARD_TEXT_BYTES + 1);
        assert!(!hist.push_text(huge, 10));

        let long_ws = "hello   world\n\n".repeat(30);
        let preview = make_preview(&long_ws);
        assert!(preview.ends_with('…'));
        assert!(preview.chars().count() <= MAX_PREVIEW_CHARS);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn detects_password_manager_types() {
        assert!(has_concealed_type(
            "text/plain\nx-kde-passwordManagerHint\n"
        ));
        assert!(!has_concealed_type("text/plain;charset=utf-8\nimage/png\n"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_browser_picture_is_taken_as_an_image() {
        assert!(offers_only_image("text/html\nimage/png\nimage/bmp\n"));
        assert!(offers_only_image("image/png\n"));
        for text in ["text/plain;charset=utf-8", "UTF8_STRING", "STRING", "TEXT"] {
            assert!(!offers_only_image(&format!(
                "image/png\ntext/html\n{text}\n"
            )));
        }
        assert!(!offers_only_image("text/html\n"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_hanging_clipboard_program_is_stopped_with_its_children() {
        let shell = |script: &str| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", script]);
            cmd
        };
        let limit = Duration::from_millis(300);
        let started = std::time::Instant::now();
        assert_eq!(run_capped(shell("sleep 30 & sleep 30"), 100, limit), None);
        assert!(started.elapsed() < Duration::from_secs(5));

        let output = |script: &str| run_capped(shell(script), 4, Duration::from_secs(10));
        assert_eq!(output("printf abcd"), Some(b"abcd".to_vec()));
        assert_eq!(output("printf abcde"), None);
        assert_eq!(output("printf abcd; exit 1"), None);
    }
}
