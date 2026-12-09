//! Text: Inter rasterised by fontdue into one atlas texture, glyph by glyph as they're first drawn, at the
//! framebuffer's pixel size so text is sharp. Layout is single lines (with an ellipsis) and greedy word wrap — all
//! the UI needs. Characters Inter lacks come from the fallback fonts (`fallback.rs`).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use anyhow::{Result, anyhow};
use fontdue::{Font as FontFace, FontSettings};
use glow::HasContext;

use super::Texture;
use super::fallback::Fallback;
use super::icons::{self, Icon};

/// Atlas side at 1080p; twice that from 2x up, where glyphs take four times the room.
const ATLAS_1X: u32 = 1024;
const PAD: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    Regular,
    SemiBold,
    Bold,
}

/// Where a glyph is in the atlas, in logical pixels relative to the pen position and baseline.
#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub uv: [f32; 4],
}

/// A laid-out line in the cache, with what it was laid out for (a hash can collide).
struct Line {
    font: Font,
    px: u32,
    max: Option<u32>,
    text: Box<str>,
    placed: Rc<[Placed]>,
}

#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub x: f32,
    pub advance: f32,
    pub cell: Option<Cell>,
}

#[derive(Clone, Copy, Debug)]
struct Glyph {
    cell: Option<Cell>,
    advance: f32,
}

pub struct TextAtlas {
    faces: [FontFace; 3],
    texture: Texture,
    pixels: Vec<u8>,
    /// the atlas's side in pixels
    size: u32,
    glyphs: HashMap<(Font, char, u32), Glyph>,
    icons: HashMap<(Icon, u32), Option<Cell>>,
    /// paragraphs already wrapped (a frame wraps the same ones as the last, and wrapping measures a line per word)
    /// wrapped paragraphs, by a hash of (font, size, width, lines allowed, text); checked against the text
    wraps: HashMap<u64, (Box<str>, (Font, u32, u32, usize), Rc<[String]>)>,
    /// laid-out lines, by a hash of (font, size, width allowed, text): most of a screen's text is the same each
    /// frame, and laying a line out is a glyph lookup and a kerning lookup a character
    lines: HashMap<u64, Line>,
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
    /// rows of the atlas changed since the last upload
    dirty: Option<(u32, u32)>,
    scale: f32,
    /// times the atlas was started over (a line laid out across one is laid out again)
    resets: u32,
    /// found the first time Inter lacks a character
    fallback: Option<Fallback>,
}

fn face_index(font: Font) -> usize {
    match font {
        Font::Regular => 0,
        Font::SemiBold => 1,
        Font::Bold => 2,
    }
}

impl TextAtlas {
    pub fn new(gl: &glow::Context) -> Result<TextAtlas> {
        let load = |bytes: &[u8]| FontFace::from_bytes(bytes, FontSettings::default()).map_err(|e| anyhow!(e));
        let faces = [
            load(include_bytes!("../../../../assets/fonts/Inter-Regular.ttf"))?,
            load(include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf"))?,
            load(include_bytes!("../../../../assets/fonts/Inter-ExtraBold.ttf"))?,
        ];
        let pixels = vec![0u8; (ATLAS_1X * ATLAS_1X * 4) as usize];
        let texture = unsafe { super::upload(gl, ATLAS_1X, ATLAS_1X, super::PixelFormat::Rgba, Some(&pixels))? };
        Ok(TextAtlas {
            faces,
            texture,
            pixels,
            size: ATLAS_1X,
            glyphs: HashMap::new(),
            icons: HashMap::new(),
            wraps: HashMap::new(),
            lines: HashMap::new(),
            shelf_x: 0,
            shelf_y: 0,
            shelf_h: 0,
            dirty: None,
            scale: 1.0,
            resets: 0,
            fallback: None,
        })
    }

    pub fn texture(&self) -> Texture {
        self.texture
    }

    pub fn set_scale(&mut self, gl: &glow::Context, scale: f32) {
        if (scale - self.scale).abs() > 0.001 {
            self.scale = scale;
            let size = if scale > 1.5 { ATLAS_1X * 2 } else { ATLAS_1X };
            if size != self.size {
                self.pixels = vec![0u8; (size * size * 4) as usize];
                if let Ok(texture) = unsafe { super::upload(gl, size, size, super::PixelFormat::Rgba, Some(&self.pixels)) } {
                    unsafe { gl.delete_texture(self.texture.id) };
                    self.texture = texture;
                    self.size = size;
                } else {
                    self.pixels = vec![0u8; (self.size * self.size * 4) as usize];
                }
            }
            self.reset();
        }
    }

    fn reset(&mut self) {
        self.resets += 1;
        self.glyphs.clear();
        self.icons.clear();
        self.wraps.clear();
        self.lines.clear();
        self.pixels.iter_mut().for_each(|p| *p = 0);
        self.shelf_x = 0;
        self.shelf_y = 0;
        self.shelf_h = 0;
        self.dirty = Some((0, self.size));
    }

    fn px(&self, size: f32) -> u32 {
        (size * self.scale).round().max(1.0) as u32
    }

    pub fn ascent(&self, font: Font, size: f32) -> f32 {
        let px = self.px(size) as f32;
        self.faces[face_index(font)]
            .horizontal_line_metrics(px)
            .map(|m| m.ascent / self.scale)
            .unwrap_or(size * 0.8)
    }

    fn glyph(&mut self, font: Font, ch: char, size: f32) -> Glyph {
        let px = self.px(size);
        if let Some(glyph) = self.glyphs.get(&(font, ch, px)) {
            return *glyph;
        }
        let face = &self.faces[face_index(font)];
        if face.lookup_glyph_index(ch) == 0 && !ch.is_whitespace() && !ch.is_control() {
            let bold = match font {
                Font::Regular => 0.0,
                Font::SemiBold => 0.018,
                Font::Bold => 0.032,
            };
            let drawn = self.fallback.get_or_insert_with(Fallback::find).draw(ch, px as f32, bold);
            if let Some(drawn) = drawn {
                let mut cell = None;
                if drawn.width > 0 && drawn.height > 0 {
                    let uv = self.place(drawn.width, drawn.height, &drawn.coverage);
                    cell = Some(Cell {
                        left: drawn.left as f32 / self.scale,
                        top: drawn.top as f32 / self.scale,
                        width: drawn.width as f32 / self.scale,
                        height: drawn.height as f32 / self.scale,
                        uv,
                    });
                }
                let glyph = Glyph { cell, advance: drawn.advance / self.scale };
                self.glyphs.insert((font, ch, px), glyph);
                return glyph;
            }
        }
        let (metrics, coverage) = self.faces[face_index(font)].rasterize(ch, px as f32);
        let advance = metrics.advance_width / self.scale;
        let mut cell = None;
        if metrics.width > 0 && metrics.height > 0 {
            let (w, h) = (metrics.width as u32, metrics.height as u32);
            let uv = self.place(w, h, &coverage);
            cell = Some(Cell {
                left: metrics.xmin as f32 / self.scale,
                top: (metrics.ymin as f32 + h as f32) / self.scale,
                width: w as f32 / self.scale,
                height: h as f32 / self.scale,
                uv,
            });
        }
        let glyph = Glyph { cell, advance };
        self.glyphs.insert((font, ch, px), glyph);
        glyph
    }

    /// Copies a coverage bitmap into the atlas; returns where it went, as texture coordinates.
    fn place(&mut self, w: u32, h: u32, coverage: &[u8]) -> [f32; 4] {
        let atlas_size = self.size;
        if self.shelf_x + w + PAD > atlas_size {
            self.shelf_x = 0;
            self.shelf_y += self.shelf_h + PAD;
            self.shelf_h = 0;
        }
        if self.shelf_y + h + PAD > atlas_size {
            // full: start over (rare; glyphs come back as they're drawn again)
            self.reset();
        }
        let (x0, y0) = (self.shelf_x, self.shelf_y);
        for row in 0..h {
            for col in 0..w {
                let alpha = coverage[(row * w + col) as usize];
                let at = (((y0 + row) * atlas_size + x0 + col) * 4) as usize;
                self.pixels[at..at + 4].copy_from_slice(&[255, 255, 255, alpha]);
            }
        }
        self.shelf_x += w + PAD;
        self.shelf_h = self.shelf_h.max(h);
        self.dirty = Some(match self.dirty {
            Some((from, to)) => (from.min(y0), to.max(y0 + h)),
            None => (y0, y0 + h),
        });
        let atlas = atlas_size as f32;
        [x0 as f32 / atlas, y0 as f32 / atlas, (x0 + w) as f32 / atlas, (y0 + h) as f32 / atlas]
    }

    /// An icon `size` logical pixels tall (its box's top-left at 0,0), or `None` when the set has no such icon.
    pub fn icon(&mut self, icon: Icon, size: f32) -> Option<Cell> {
        let px = self.px(size);
        if let Some(cell) = self.icons.get(&(icon, px)) {
            return *cell;
        }
        let cell = icons::rasterize(icon, px).map(|(w, h, coverage)| {
            let uv = self.place(w, h, &coverage);
            Cell { left: 0.0, top: 0.0, width: w as f32 / self.scale, height: h as f32 / self.scale, uv }
        });
        self.icons.insert((icon, px), cell);
        cell
    }

    fn kern(&self, font: Font, size: f32, left: char, right: char) -> f32 {
        let px = self.px(size) as f32;
        self.faces[face_index(font)].horizontal_kern(left, right, px).unwrap_or(0.0) / self.scale
    }

    /// Glyph positions for one line, cut with "…" when it's wider than `max_width` (laid out once, then cached).
    pub fn layout_line(&mut self, font: Font, size: f32, text: &str, max_width: Option<f32>) -> Rc<[Placed]> {
        let px = self.px(size);
        let max = max_width.map(f32::to_bits);
        let key = {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (font, px, max, text).hash(&mut hasher);
            hasher.finish()
        };
        if let Some(line) = self.lines.get(&key)
            && line.font == font
            && line.px == px
            && line.max == max
            && &*line.text == text
        {
            return line.placed.clone();
        }
        let resets = self.resets;
        let mut placed: Rc<[Placed]> = self.layout_now(font, size, text, max_width).into();
        if self.resets != resets {
            // the atlas filled part-way through: the letters placed before it started over point at wiped places
            placed = self.layout_now(font, size, text, max_width).into();
        }
        // a bound on it: lines that change every frame (a clock, a position) don't pile up
        if self.lines.len() >= 4096 {
            self.lines.clear();
        }
        self.lines.insert(key, Line { font, px, max, text: text.into(), placed: placed.clone() });
        placed
    }

    fn layout_now(&mut self, font: Font, size: f32, text: &str, max_width: Option<f32>) -> Vec<Placed> {
        let mut placed = Vec::with_capacity(text.len());
        let mut x = 0.0;
        let mut previous: Option<char> = None;
        for ch in text.chars() {
            if let Some(prev) = previous {
                x += self.kern(font, size, prev, ch);
            }
            let glyph = self.glyph(font, ch, size);
            placed.push(Placed { x, advance: glyph.advance, cell: glyph.cell });
            x += glyph.advance;
            previous = Some(ch);
        }
        if let Some(max) = max_width
            && x > max
        {
            let ellipsis = self.glyph(font, '…', size);
            while let Some(last) = placed.last() {
                if last.x + ellipsis.advance <= max {
                    break;
                }
                placed.pop();
            }
            let at = placed.last().map(|p| p.x + p.advance).unwrap_or(0.0);
            placed.push(Placed { x: at, advance: ellipsis.advance, cell: ellipsis.cell });
        }
        placed
    }

    pub fn measure(&mut self, font: Font, size: f32, text: &str) -> f32 {
        self.layout_line(font, size, text, None).last().map(|p| p.x + p.advance).unwrap_or(0.0)
    }

    /// Greedy word wrap; the last allowed line keeps the rest (and gets cut with an ellipsis when drawn).
    pub fn wrap(&mut self, font: Font, size: f32, text: &str, max_width: f32, max_lines: usize) -> Rc<[String]> {
        let shape = (font, self.px(size), max_width.round() as u32, max_lines);
        let key = {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (shape, text).hash(&mut hasher);
            hasher.finish()
        };
        if let Some((cached, cached_shape, lines)) = self.wraps.get(&key)
            && &**cached == text
            && *cached_shape == shape
        {
            return lines.clone();
        }
        let lines: Rc<[String]> = self.wrap_now(font, size, text, max_width, max_lines).into();
        if self.wraps.len() >= 512 {
            self.wraps.clear();
        }
        self.wraps.insert(key, (text.into(), shape, lines.clone()));
        lines
    }

    fn wrap_now(&mut self, font: Font, size: f32, text: &str, max_width: f32, max_lines: usize) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut current = String::new();
        let words: Vec<&str> = text.split_whitespace().collect();
        for (index, word) in words.iter().enumerate() {
            let candidate = if current.is_empty() { word.to_string() } else { format!("{current} {word}") };
            if current.is_empty() || self.measure(font, size, &candidate) <= max_width {
                current = candidate;
                continue;
            }
            lines.push(std::mem::take(&mut current));
            if lines.len() == max_lines.saturating_sub(1).max(1) && max_lines > 1 {
                current = words[index..].join(" ");
                break;
            }
            current = word.to_string();
        }
        if !current.is_empty() {
            lines.push(current);
        }
        lines.truncate(max_lines.max(1));
        lines
    }

    /// Whether glyphs rasterised since the last upload wait to go to the GPU.
    pub fn has_pending(&self) -> bool {
        self.dirty.is_some()
    }

    /// Sends the glyphs rasterised since the last call to the GPU.
    pub fn upload_pending(&mut self, gl: &glow::Context) {
        let Some((from, to)) = self.dirty.take() else { return };
        let size = self.size;
        let to = to.min(size);
        let start = (from * size * 4) as usize;
        let end = (to * size * 4) as usize;
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture.id));
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                from as i32,
                size as i32,
                (to - from) as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&self.pixels[start..end])),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An atlas with no GL behind it, `size` pixels a side.
    fn headless(size: u32) -> TextAtlas {
        let load = |bytes: &[u8]| FontFace::from_bytes(bytes, FontSettings::default()).unwrap();
        TextAtlas {
            faces: [
                load(include_bytes!("../../../../assets/fonts/Inter-Regular.ttf")),
                load(include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf")),
                load(include_bytes!("../../../../assets/fonts/Inter-ExtraBold.ttf")),
            ],
            texture: Texture { id: glow::NativeTexture(std::num::NonZeroU32::new(1).unwrap()), width: size, height: size },
            pixels: vec![0u8; (size * size * 4) as usize],
            size,
            glyphs: HashMap::new(),
            icons: HashMap::new(),
            wraps: HashMap::new(),
            lines: HashMap::new(),
            shelf_x: 0,
            shelf_y: 0,
            shelf_h: 0,
            dirty: None,
            scale: 1.0,
            resets: 0,
            fallback: None,
        }
    }

    /// The atlas filling up part-way through a line starts it over: the line kept for later frames is laid out
    /// in the new atlas, not with the first letters pointing at places since wiped.
    #[test]
    fn a_line_laid_out_as_the_atlas_fills_is_kept_with_its_glyphs_where_they_are_now() {
        let mut atlas = headless(128);
        atlas.layout_line(Font::Bold, 40.0, "QWERTYUIOP", None);
        let placed = atlas.layout_line(Font::Regular, 40.0, "ASDFGHJKLZXCVBNM", None);
        assert!(atlas.resets > 0, "the test needs the atlas to fill part-way through the line");
        let px = atlas.px(40.0);
        for (placed, ch) in placed.iter().zip("ASDFGHJKLZXCVBNM".chars()) {
            let now = atlas.glyphs.get(&(Font::Regular, ch, px)).and_then(|g| g.cell).map(|c| c.uv);
            assert_eq!(placed.cell.map(|c| c.uv), now, "{ch} points where it is in the atlas now");
        }
    }
}
