//! Fallback fonts for what Inter (a Latin subset) lacks: Japanese, Chinese, Korean, Cyrillic, Greek and the rest.
//! The files are memory-mapped and read lazily by ttf-parser, and a glyph is drawn with tiny-skia only when it's
//! first needed. So a 20 MB CJK collection costs neither start-up time nor RAM until a title uses it.
//!
//! Where they come from, first found first asked:
//! - `KIPPER_FONTS`, a `:`-separated list of font files (`file.ttc#2` picks a face in a collection)
//! - `assets/fonts/fallback/` beside the binary (the IPK ships Noto Sans JP there)
//! - the system's usual places (Noto, DejaVu, Droid; the TV's own fonts too)

use std::path::{Path, PathBuf};

use memmap2::Mmap;
use tiny_skia::{FillRule, Mask, PathBuilder, Stroke, Transform};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

pub struct Fallback {
    faces: Vec<(Mmap, u32)>,
}

/// A drawn glyph: coverage, its size, where its top-left sits from the pen and baseline (pixels, y up), and the
/// advance (pixels).
pub struct Drawn {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    pub advance: f32,
    pub coverage: Vec<u8>,
}

const SYSTEM: &[&str] = &[
    // general text first (Latin extended, Cyrillic, Greek), then CJK
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/google-noto/NotoSans-Regular.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu-sans-fonts/DejaVuSans.ttf",
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/google-noto-sans-cjk-fonts/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/opentype/noto/NotoSansCJKjp-Regular.otf",
    "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    "/usr/share/fonts/DroidSansFallback.ttf",
];

impl Fallback {
    /// Nothing is read here but the file list: faces are opened on first use.
    pub fn find() -> Fallback {
        let mut paths: Vec<(PathBuf, u32)> = Vec::new();
        if let Ok(list) = std::env::var("KIPPER_FONTS") {
            for entry in list.split(':').filter(|e| !e.is_empty()) {
                let (path, index) = entry.split_once('#').map_or((entry, 0), |(p, i)| (p, i.parse().unwrap_or(0)));
                paths.push((path.into(), index));
            }
        }
        if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("assets/fonts/fallback"))) {
            paths.extend(fonts_in(&dir).into_iter().map(|p| (p, 0)));
        }
        paths.extend(fonts_in(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/fallback"))).into_iter().map(|p| (p, 0)));
        paths.extend(SYSTEM.iter().map(|p| (PathBuf::from(p), 0)));
        // the TV's own fonts, whatever they're called
        for dir in ["/usr/share/fonts", "/usr/share/fonts/truetype"] {
            paths.extend(
                fonts_in(Path::new(dir))
                    .into_iter()
                    .filter(|p| {
                        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_lowercase();
                        ["cjk", "jp", "japan", "fallback", "smart_ui", "smartui"].iter().any(|k| name.contains(k))
                    })
                    .map(|p| (p, 0)),
            );
        }
        let mut faces = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (path, index) in paths {
            if !seen.insert((path.clone(), index)) {
                continue;
            }
            let Ok(file) = std::fs::File::open(&path) else { continue };
            // SAFETY: font files aren't rewritten while the app runs; a truncated one just fails to parse
            let Ok(map) = (unsafe { Mmap::map(&file) }) else { continue };
            if Face::parse(&map, index).is_ok() {
                crate::debug_log!("fallback font {}#{index}", path.display());
                faces.push((map, index));
            }
        }
        Fallback { faces }
    }

    /// Draws `ch` from the first fallback face that has it; `bold` thickens the outline.
    pub fn draw(&self, ch: char, px: f32, bold: f32) -> Option<Drawn> {
        for (map, index) in &self.faces {
            let Ok(face) = Face::parse(map, *index) else { continue };
            let Some(id) = face.glyph_index(ch) else { continue };
            return Some(draw(&face, id, px, bold));
        }
        None
    }
}

fn fonts_in(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")))
        .collect();
    out.sort();
    out
}

struct Outline {
    path: PathBuilder,
    scale: f32,
    x0: f32,
    top: f32,
}

impl Outline {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (x * self.scale - self.x0, self.top - y * self.scale)
    }
}

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.at(x, y);
        self.path.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let ((x1, y1), (x, y)) = (self.at(x1, y1), self.at(x, y));
        self.path.quad_to(x1, y1, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let ((x1, y1), (x2, y2), (x, y)) = (self.at(x1, y1), self.at(x2, y2), self.at(x, y));
        self.path.cubic_to(x1, y1, x2, y2, x, y);
    }
    fn close(&mut self) {
        self.path.close();
    }
}

fn draw(face: &Face, id: GlyphId, px: f32, bold: f32) -> Drawn {
    let scale = px / face.units_per_em() as f32;
    let advance = face.glyph_hor_advance(id).unwrap_or(0) as f32 * scale;
    let empty = Drawn { width: 0, height: 0, left: 0, top: 0, advance, coverage: Vec::new() };
    let Some(bbox) = face.glyph_bounding_box(id) else { return empty };
    let grow = (bold * px).ceil() + 1.0;
    let x0 = (bbox.x_min as f32 * scale).floor() - grow;
    let top = (bbox.y_max as f32 * scale).ceil() + grow;
    let width = ((bbox.x_max as f32 * scale).ceil() + grow - x0) as u32;
    let height = (top - ((bbox.y_min as f32 * scale).floor() - grow)) as u32;
    let mut outline = Outline { path: PathBuilder::new(), scale, x0, top };
    if face.outline_glyph(id, &mut outline).is_none() || width == 0 || height == 0 {
        return empty;
    }
    let (Some(path), Some(mut mask)) = (outline.path.finish(), Mask::new(width, height)) else { return empty };
    mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
    if bold > 0.0
        && let Some(thick) = path.stroke(&Stroke { width: bold * px, ..Default::default() }, 1.0)
    {
        mask.fill_path(&thick, FillRule::Winding, true, Transform::identity());
    }
    Drawn { width, height, left: x0 as i32, top: top as i32, advance, coverage: mask.data().to_vec() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_japanese_when_a_font_has_it() {
        let fallback = Fallback::find();
        if fallback.faces.is_empty() {
            return; // no fallback font on this machine
        }
        let Some(glyph) = fallback.draw('猫', 32.0, 0.0) else { return };
        assert!(glyph.width > 10 && glyph.height > 10 && glyph.advance > 20.0);
        assert!(glyph.coverage.iter().filter(|&&c| c > 128).count() > 50, "the glyph has ink");
        let bold = fallback.draw('猫', 32.0, 0.03).unwrap();
        let ink = |g: &Drawn| g.coverage.iter().map(|&c| c as u32).sum::<u32>();
        assert!(ink(&bold) > ink(&glyph), "bold is darker");
    }
}
