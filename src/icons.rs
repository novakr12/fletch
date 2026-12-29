use fletch_core::clipboard::safe_image_limits;
use iced::widget::image;
use iced::window;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const APP_LOGO_SVG: &str = include_str!("../assets/fletch.svg");
const TRAY_ICON_SVG: &str = include_str!("../assets/fletch-tray.svg");

pub fn rasterize_svg(svg: &str, pixels: u32) -> Option<Vec<u8>> {
    rasterize_svg_bytes(svg.as_bytes(), pixels)
}

pub fn rasterize_svg_bytes(svg: &[u8], pixels: u32) -> Option<Vec<u8>> {
    if pixels == 0 {
        return None;
    }
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixels, pixels)?;
    let size = tree.size();
    if size.width() <= 0.0 || size.height() <= 0.0 {
        return None;
    }
    let scale = (pixels as f32 / size.width()).min(pixels as f32 / size.height());
    let tx = (pixels as f32 - size.width() * scale) * 0.5;
    let ty = (pixels as f32 - size.height() * scale) * 0.5;
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let src = pixmap.pixels();
    let mut rgba = Vec::with_capacity(src.len() * 4);
    for px in src {
        let c = px.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Some(rgba)
}

pub fn app_window_icon() -> Option<window::Icon> {
    const SIZE: u32 = 64;
    static LOGO_RGBA: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let rgba = LOGO_RGBA
        .get_or_init(|| rasterize_svg(APP_LOGO_SVG, SIZE))
        .clone()?;
    window::icon::from_rgba(rgba, SIZE, SIZE).ok()
}

pub fn tray_rgba(size: u32) -> Option<Vec<u8>> {
    rasterize_svg(TRAY_ICON_SVG, size)
}

pub type RgbaImage = (Vec<u8>, u32, u32);
pub type LoadedIcon = (PathBuf, Option<RgbaImage>);

pub fn load_icon_rgba(path: &Path, target_px: u32) -> Option<RgbaImage> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if ext == "svg" || ext == "svgz" {
        let bytes = std::fs::read(path).ok()?;
        let rgba = rasterize_svg_bytes(&bytes, target_px)?;
        return Some((rgba, target_px, target_px));
    }

    let img = ::image::open(path).ok()?;
    let resized = img.resize(
        target_px,
        target_px,
        ::image::imageops::FilterType::Triangle,
    );
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((rgba.into_raw(), w, h))
}

/// Decode and downscale a clipboard PNG safely off the UI thread so full-size
/// screenshots never bloat renderer RAM.
pub fn load_clipboard_image_rgba(path: &Path, max_w: u32, max_h: u32) -> Option<RgbaImage> {
    let mut reader = ::image::ImageReader::open(path).ok()?;
    reader.limits(safe_image_limits());
    let img = reader.decode().ok()?;
    let resized = img.resize(max_w, max_h, ::image::imageops::FilterType::Triangle);
    let rgba = resized.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((rgba.into_raw(), w, h))
}

#[derive(Default)]
pub struct IconCache {
    handles: HashMap<PathBuf, (Option<image::Handle>, u64)>,
    pending: HashSet<PathBuf>,
    clock: u64,
}

impl IconCache {
    pub fn get(&self, path: &Path) -> Option<&image::Handle> {
        self.handles.get(path).and_then(|(h, _)| h.as_ref())
    }

    pub fn touch(&mut self, path: &Path) {
        if let Some((_, stamp)) = self.handles.get_mut(path) {
            self.clock = self.clock.wrapping_add(1);
            *stamp = self.clock;
        }
    }

    pub fn needs_load(&self, path: &Path) -> bool {
        !self.handles.contains_key(path) && !self.pending.contains(path)
    }

    pub fn mark_pending(&mut self, paths: &[PathBuf]) {
        for p in paths {
            self.pending.insert(p.clone());
        }
    }

    pub fn insert_loaded(&mut self, loaded: Vec<LoadedIcon>, max_entries: usize) {
        for (path, data) in loaded {
            self.pending.remove(&path);
            let handle = data.map(|(rgba, w, h)| image::Handle::from_rgba(w, h, rgba));
            self.clock = self.clock.wrapping_add(1);
            self.handles.insert(path, (handle, self.clock));
        }
        self.trim_if_large(max_entries);
    }

    pub fn clear_failed(&mut self) {
        self.handles.retain(|_, (handle, _)| handle.is_some());
    }

    pub fn trim_if_large(&mut self, max_entries: usize) {
        if self.handles.len() <= max_entries {
            return;
        }
        let drop_count = self.handles.len() - max_entries;
        let mut by_age: Vec<(PathBuf, u64)> = self
            .handles
            .iter()
            .map(|(k, (_, stamp))| (k.clone(), *stamp))
            .collect();
        by_age.select_nth_unstable_by_key(drop_count, |(_, stamp)| *stamp);
        for (key, _) in by_age.into_iter().take(drop_count) {
            self.handles.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logo_svg_rasterizes_to_rgba() {
        let rgba = rasterize_svg(APP_LOGO_SVG, 32).expect("rasterize logo");
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert!(rgba.chunks(4).any(|px| px[3] > 200));
        assert!(rgba.chunks(4).any(|px| px[0] > 200 && px[3] > 200));
    }
}
