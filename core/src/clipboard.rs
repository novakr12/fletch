use crate::config::data_dir;
use crate::{now_unix_secs, write_file_atomic};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "windows"))]
use std::process::{Command, Stdio};

const MAX_IMAGE_PNG_BYTES: usize = 16 * 1024 * 1024;
const MAX_PREVIEW_CHARS: usize = 120;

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

pub fn clipboard_history_path() -> PathBuf {
    data_dir().join("clipboard.json")
}

pub fn clipboard_images_dir() -> PathBuf {
    data_dir().join("clipboard")
}

pub fn text_id(text: &str) -> String {
    format!("txt:{:016x}", fnv1a_64(text.as_bytes()))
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

fn make_preview(text: &str) -> String {
    let single_line: String = text.split_whitespace().collect::<Vec<&str>>().join(" ");
    if single_line.chars().count() <= MAX_PREVIEW_CHARS {
        return single_line;
    }
    let truncated: String = single_line.chars().take(MAX_PREVIEW_CHARS - 1).collect();
    format!("{truncated}…")
}

impl ClipboardHistory {
    pub fn load() -> Self {
        Self::load_from(&clipboard_history_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut history: Self = serde_json::from_str(&raw).unwrap_or_default();
        history.normalize_order();
        history
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to(&clipboard_history_path())
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec(self).map_err(io::Error::other)?;
        write_file_atomic(path, &json)
    }

    /// Push a text item, deduplicating by FNV-1a hash while keeping pinned items at the top.
    pub fn push_text(&mut self, text: String, max_items: usize) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        let id = text_id(&text);
        let now = now_unix_secs();

        if let Some(pos) = self.items.iter().position(|item| item.id == id) {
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
            return true;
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

        let hash = format!("{:016x}", fnv1a_64(&rgba[..expected_len]));
        let id = image_id(&rgba[..expected_len]);
        let now = now_unix_secs();

        if let Some(pos) = self.items.iter().position(|item| item.id == id) {
            let dest = if self.items[pos].pinned {
                0
            } else {
                self.pinned_count()
            };
            if pos == dest {
                return Ok(false);
            }
            let mut existing = self.items.remove(pos);
            existing.created_at = now;
            self.items.insert(dest, existing);
            return Ok(true);
        }

        let mut png_bytes = Vec::new();
        {
            use image::ImageEncoder;
            let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
            encoder
                .write_image(
                    &rgba[..expected_len],
                    width,
                    height,
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(io::Error::other)?;
        }
        if png_bytes.len() > MAX_IMAGE_PNG_BYTES {
            return Ok(false);
        }

        fs::create_dir_all(images_dir)?;
        let image_path = images_dir.join(format!("{hash}.png"));
        write_file_atomic(&image_path, &png_bytes)?;

        let item = ClipboardItem {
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
            created_at: now,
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

/// Read plain text from the OS clipboard (prefers `wl-paste` on Wayland, falls back to `arboard`).
pub fn read_os_text() -> Option<String> {
    #[cfg(target_os = "linux")]
    if is_wayland()
        && let Ok(out) = Command::new("wl-paste")
            .args(["--no-newline", "--type", "text"])
            .stderr(Stdio::null())
            .output()
        && out.status.success()
        && let Ok(text) = String::from_utf8(out.stdout)
    {
        return (!text.is_empty()).then_some(text);
    }

    let mut cb = arboard::Clipboard::new().ok()?;
    let text = cb.get_text().ok()?;
    (!text.is_empty()).then_some(text)
}

/// Read an RGBA image from the OS clipboard (returns `(rgba_bytes, width, height)`).
pub fn read_os_image() -> Option<(Vec<u8>, u32, u32)> {
    #[cfg(target_os = "linux")]
    if is_wayland()
        && let Ok(out) = Command::new("wl-paste")
            .args(["--type", "image/png"])
            .stderr(Stdio::null())
            .output()
        && out.status.success()
        && !out.stdout.is_empty()
        && out.stdout.len() <= MAX_IMAGE_PNG_BYTES
        && let Ok(img) = image::load_from_memory_with_format(&out.stdout, image::ImageFormat::Png)
    {
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        return Some((rgba.into_raw(), w, h));
    }

    let mut cb = arboard::Clipboard::new().ok()?;
    let img = cb.get_image().ok()?;
    let w = u32::try_from(img.width).ok()?;
    let h = u32::try_from(img.height).ok()?;
    Some((img.bytes.into_owned(), w, h))
}

/// Write plain text to the OS clipboard (prefers `wl-copy` on Wayland, falls back to `arboard`).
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
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes())?;
        }
        let status = child.wait()?;
        if status.success() {
            return Ok(());
        }
    }

    let mut cb = arboard::Clipboard::new().map_err(io::Error::other)?;
    cb.set_text(text.to_string()).map_err(io::Error::other)
}

/// Write a PNG image file to the OS clipboard.
pub fn write_os_image_path(path: &Path) -> io::Result<()> {
    let bytes = fs::read(path)?;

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
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(&bytes)?;
        }
        let status = child.wait()?;
        if status.success() {
            return Ok(());
        }
    }

    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .map_err(io::Error::other)?
        .to_rgba8();
    let (w, h) = img.dimensions();
    let mut cb = arboard::Clipboard::new().map_err(io::Error::other)?;
    cb.set_image(arboard::ImageData {
        width: w as usize,
        height: h as usize,
        bytes: std::borrow::Cow::Owned(img.into_raw()),
    })
    .map_err(io::Error::other)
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
        // "first" stays pinned at the top; "second" is evicted, leaving ["first", "third"].
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["first", "third"]);

        // Re-pushing items already at the top of their section is a no-op.
        assert!(!hist.push_text("first".to_string(), 2));
        assert!(!hist.push_text("third".to_string(), 2));

        // Adding another unpinned item with higher cap pushes an older unpinned repeat back to index 1.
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
        // Pinning "one" moves it to index 0.
        let one_id = text_id("one");
        assert!(hist.toggle_pin(&one_id));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["one", "three", "two"]);

        // New unpinned items land right below pinned items.
        assert!(hist.push_text("four".to_string(), 10));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["one", "four", "three", "two"]);

        // Pinning a second item puts it at the top of the pinned section.
        let two_id = text_id("two");
        assert!(hist.toggle_pin(&two_id));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents, vec!["two", "one", "four", "three"]);

        // Unpinning moves it back below remaining pinned items.
        assert!(hist.toggle_pin(&two_id));
        let contents: Vec<&str> = hist.items.iter().map(|i| i.content.as_str()).collect();
        assert_eq!(contents[0], "one");
        assert!(hist.items[1..].iter().all(|i| !i.pinned));

        // Loading an unsorted JSON file normalizes pinned entries to the top.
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

        // Deduplicates identical image buffer.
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
}
