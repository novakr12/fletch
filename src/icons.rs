use iced::widget::image;
use iced::window;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const APP_LOGO_SVG: &str = include_str!("../assets/fletch.svg");

pub fn rasterize_svg(svg: &str, pixels: u32) -> Option<Vec<u8>> {
    if pixels == 0 {
        return None;
    }
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).ok()?;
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

    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|px| {
                let c = px.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

pub fn app_window_icon() -> Option<window::Icon> {
    let size = 64u32;
    let rgba = rasterize_svg(APP_LOGO_SVG, size)?;
    window::icon::from_rgba(rgba, size, size).ok()
}

pub fn app_logo_rgba(size: u32) -> Option<Vec<u8>> {
    rasterize_svg(APP_LOGO_SVG, size)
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
        let content = std::fs::read_to_string(path).ok()?;
        let rgba = rasterize_svg(&content, target_px)?;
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

#[derive(Default)]
pub struct IconCache {
    handles: HashMap<PathBuf, Option<image::Handle>>,
    pending: HashSet<PathBuf>,
}

impl IconCache {
    pub fn get(&self, path: &Path) -> Option<&image::Handle> {
        self.handles.get(path).and_then(Option::as_ref)
    }

    pub fn needs_load(&self, path: &Path) -> bool {
        !self.handles.contains_key(path) && !self.pending.contains(path)
    }

    pub fn mark_pending(&mut self, paths: &[PathBuf]) {
        for p in paths {
            self.pending.insert(p.clone());
        }
    }

    pub fn insert_loaded(&mut self, loaded: Vec<LoadedIcon>) {
        for (path, data) in loaded {
            self.pending.remove(&path);
            let handle = data.map(|(rgba, w, h)| image::Handle::from_rgba(w, h, rgba));
            self.handles.insert(path, handle);
        }
    }

    pub fn trim_if_large(&mut self, max_entries: usize) {
        if self.handles.len() <= max_entries {
            return;
        }
        let drop_count = self.handles.len() - max_entries;
        let keys: Vec<PathBuf> = self.handles.keys().take(drop_count).cloned().collect();
        for key in keys {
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
        // the mark uses currentColor; make sure it renders white, not missing/black
        assert!(rgba.chunks(4).any(|px| px[0] > 200 && px[3] > 200));
    }
}
