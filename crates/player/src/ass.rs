//! Subtitles drawn by libass, as fansubs are written: their fonts (the ones attached to the file), positions,
//! colours, outlines, shadows, rotations, karaoke and moves. Loaded at run time (the IPK carries its own
//! `lib/libass.so`; the desktop has the system's), so a build without it still plays, with plain subtitles.
//!
//! libass gives a frame as a list of alpha bitmaps, each with a colour and a place; [`Ass::render`] lays them
//! over each other into one RGBA region (straight alpha, as the renderer blends), only when the picture changed.

use std::ffi::{CString, c_char, c_double, c_int, c_longlong, c_uint, c_void};
use std::path::PathBuf;
use std::sync::OnceLock;

use anyhow::{Result, anyhow, bail};

use crate::dl::Library;

#[repr(C)]
struct AssImage {
    w: c_int,
    h: c_int,
    stride: c_int,
    bitmap: *const u8,
    /// RGBA, the alpha being transparency (0 opaque)
    color: c_uint,
    dst_x: c_int,
    dst_y: c_int,
    next: *const AssImage,
    kind: c_int,
}

struct Api {
    library_init: unsafe extern "C" fn() -> *mut c_void,
    library_done: unsafe extern "C" fn(*mut c_void),
    add_font: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_int),
    renderer_init: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
    renderer_done: unsafe extern "C" fn(*mut c_void),
    set_frame_size: unsafe extern "C" fn(*mut c_void, c_int, c_int),
    set_storage_size: unsafe extern "C" fn(*mut c_void, c_int, c_int),
    set_font_scale: unsafe extern "C" fn(*mut c_void, c_double),
    set_line_position: unsafe extern "C" fn(*mut c_void, c_double),
    set_fonts: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_int, *const c_char, c_int),
    read_memory: unsafe extern "C" fn(*mut c_void, *mut c_char, usize, *const c_char) -> *mut c_void,
    free_track: unsafe extern "C" fn(*mut c_void),
    render_frame: unsafe extern "C" fn(*mut c_void, *mut c_void, c_longlong, *mut c_int) -> *const AssImage,
    _library: Library,
}

/// Where libass might be: `KIPPER_LIBASS`, the app's own `lib/`, then the system's.
fn candidates() -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(path) = std::env::var("KIPPER_LIBASS") {
        out.push(path);
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("lib"))) {
        out.push(dir.join("libass.so").to_string_lossy().into_owned());
    }
    out.extend(["libass.so.9".to_string(), "libass.so".to_string()]);
    out
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<std::result::Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let mut last = String::from("not found");
        for name in candidates() {
            let library = match Library::open(&name) {
                Ok(library) => library,
                Err(error) => {
                    last = format!("{error:#}");
                    continue;
                }
            };
            let load = || -> Result<Api> {
                unsafe {
                    Ok(Api {
                        library_init: library.get("ass_library_init")?,
                        library_done: library.get("ass_library_done")?,
                        add_font: library.get("ass_add_font")?,
                        renderer_init: library.get("ass_renderer_init")?,
                        renderer_done: library.get("ass_renderer_done")?,
                        set_frame_size: library.get("ass_set_frame_size")?,
                        set_storage_size: library.get("ass_set_storage_size")?,
                        set_font_scale: library.get("ass_set_font_scale")?,
                        set_line_position: library.get("ass_set_line_position")?,
                        set_fonts: library.get("ass_set_fonts")?,
                        read_memory: library.get("ass_read_memory")?,
                        free_track: library.get("ass_free_track")?,
                        render_frame: library.get("ass_render_frame")?,
                        _library: Library::open(&name)?,
                    })
                }
            };
            match load() {
                Ok(api) => {
                    eprintln!("subtitles: libass from {name}");
                    return Ok(api);
                }
                Err(error) => last = format!("{error:#}"),
            }
        }
        Err(last)
    })
    .as_ref()
    .map_err(|e| anyhow!("libass: {e}"))
}

/// Whether libass can be used here.
pub fn available() -> bool {
    api().is_ok()
}

/// What changed in the subtitle picture: the rows `y .. y + height` of the frame, full width, as RGBA. Rows
/// with nothing on them are transparent (so an old line is wiped by the same upload).
pub struct Region {
    pub y: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// One subtitle track, ready to draw at any time.
pub struct Ass {
    api: &'static Api,
    library: *mut c_void,
    renderer: *mut c_void,
    track: *mut c_void,
    width: u32,
    height: u32,
    /// the rows drawn on last time, to wipe
    last: Option<(u32, u32)>,
}

// libass objects are used from one thread at a time (the UI's)
unsafe impl Send for Ass {}

impl Ass {
    /// Reads `script` (ASS) to draw at `width` × `height`, with `fonts` (name, bytes: the file's attachments, and
    /// the app's own) and `default_font` (a file) for anything they don't cover. `system_fonts`: let libass
    /// look for fonts itself (fontconfig, on the desktop).
    pub fn new(script: &[u8], width: u32, height: u32, fonts: &[(String, Vec<u8>)], default_font: Option<PathBuf>, system_fonts: bool) -> Result<Ass> {
        let api = api()?;
        unsafe {
            let library = (api.library_init)();
            if library.is_null() {
                bail!("libass wouldn't start");
            }
            for (name, data) in fonts {
                let name = CString::new(name.as_str()).unwrap_or_default();
                (api.add_font)(library, name.as_ptr(), data.as_ptr().cast(), data.len() as c_int);
            }
            let renderer = (api.renderer_init)(library);
            if renderer.is_null() {
                (api.library_done)(library);
                bail!("libass's renderer wouldn't start");
            }
            (api.set_frame_size)(renderer, width as c_int, height as c_int);
            (api.set_storage_size)(renderer, width as c_int, height as c_int);
            let default = default_font.and_then(|p| CString::new(p.to_string_lossy().as_bytes()).ok());
            let family = CString::new("Inter").unwrap_or_default();
            // 1: the platform's font provider (fontconfig); 0: none (only the fonts given)
            let provider = if system_fonts { 1 } else { 0 };
            (api.set_fonts)(renderer, default.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()), family.as_ptr(), provider, std::ptr::null(), 1);
            let mut buffer = script.to_vec();
            let track = (api.read_memory)(library, buffer.as_mut_ptr().cast(), buffer.len(), std::ptr::null());
            if track.is_null() {
                (api.renderer_done)(renderer);
                (api.library_done)(library);
                bail!("libass couldn't read the subtitles");
            }
            Ok(Ass { api, library, renderer, track, width, height, last: None })
        }
    }

    /// Subtitles this much bigger (1.0 as written).
    pub fn set_scale(&mut self, scale: f64) {
        unsafe { (self.api.set_font_scale)(self.renderer, scale) };
    }

    /// Lifts the dialogue (not positioned signs) this far up, as a percentage of the frame: clear of the
    /// player's controls while they show.
    pub fn set_line_position(&mut self, percent: f64) {
        unsafe { (self.api.set_line_position)(self.renderer, percent) };
    }

    /// The picture at `ms` into the video, when it differs from the last one asked for.
    pub fn render(&mut self, ms: i64) -> Option<Region> {
        let mut changed: c_int = 0;
        let first = unsafe { (self.api.render_frame)(self.renderer, self.track, ms, &mut changed) };
        if changed == 0 && self.last.is_some() {
            return None;
        }
        // the rows the new picture covers
        let (w, h) = (self.width as i32, self.height as i32);
        let mut top = i32::MAX;
        let mut bottom = i32::MIN;
        let mut image = first;
        while let Some(i) = unsafe { image.as_ref() } {
            if i.w > 0 && i.h > 0 {
                top = top.min(i.dst_y.max(0));
                bottom = bottom.max((i.dst_y + i.h).min(h));
            }
            image = i.next;
        }
        let new = (top < bottom).then_some((top as u32, bottom as u32));
        // with the old rows, so they're wiped
        let rows = match (new, self.last) {
            (Some((a, b)), Some((c, d))) => (a.min(c), b.max(d)),
            (Some(r), None) | (None, Some(r)) => r,
            (None, None) => {
                self.last = Some((0, 0));
                return None;
            }
        };
        self.last = new.or(Some((0, 0)));
        let (y0, y1) = rows;
        if y1 <= y0 {
            return None;
        }
        let mut pixels = vec![0u8; (y1 - y0) as usize * self.width as usize * 4];
        let mut image = first;
        while let Some(i) = unsafe { image.as_ref() } {
            let (r, g, b) = ((i.color >> 24) as u8, (i.color >> 16) as u8, (i.color >> 8) as u8);
            let opacity = 255 - (i.color & 0xff) as u32;
            for row in 0..i.h {
                let y = i.dst_y + row;
                if y < y0 as i32 || y >= y1 as i32 || y >= h || y < 0 {
                    continue;
                }
                let line = unsafe { std::slice::from_raw_parts(i.bitmap.add((row * i.stride) as usize), i.w as usize) };
                for (col, &coverage) in line.iter().enumerate() {
                    let x = i.dst_x + col as i32;
                    if coverage == 0 || x < 0 || x >= w {
                        continue;
                    }
                    let alpha = coverage as u32 * opacity / 255;
                    let at = (((y - y0 as i32) * w + x) * 4) as usize;
                    let dst = &mut pixels[at..at + 4];
                    // straight-alpha "over"
                    let (sa, da) = (alpha, dst[3] as u32);
                    let out = sa + da * (255 - sa) / 255;
                    if out == 0 {
                        continue;
                    }
                    let mix = |s: u8, d: u8| ((s as u32 * sa + d as u32 * da * (255 - sa) / 255) / out) as u8;
                    dst[0] = mix(r, dst[0]);
                    dst[1] = mix(g, dst[1]);
                    dst[2] = mix(b, dst[2]);
                    dst[3] = out as u8;
                }
            }
            image = i.next;
        }
        Some(Region { y: y0, height: y1 - y0, pixels })
    }
}

impl Drop for Ass {
    fn drop(&mut self) {
        unsafe {
            (self.api.free_track)(self.track);
            (self.api.renderer_done)(self.renderer);
            (self.api.library_done)(self.library);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "[Script Info]\nScriptType: v4.00+\nPlayResX: 1920\nPlayResY: 1080\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: Default,Sans,72,&H0000FFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,3,2,2,40,40,60,1\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,Hello from libass\nDialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,{\\an7\\pos(100,100)}A sign up top\n";

    #[test]
    fn libass_draws_a_line_where_and_when_it_should() {
        if !available() {
            return; // no libass on this machine
        }
        let mut ass = Ass::new(SCRIPT.as_bytes(), 1920, 1080, &[], None, true).unwrap();
        assert!(ass.render(0).is_none(), "nothing before the line starts");
        let region = ass.render(1500).expect("the line shows at 1.5 s");
        assert!(region.y < 200, "the sign at the top is in the region: {}", region.y);
        assert!(region.y + region.height > 900, "and the line at the bottom");
        let inked = region.pixels.chunks(4).filter(|p| p[3] > 200).count();
        assert!(inked > 2000, "{inked} pixels drawn");
        // yellow text (&H0000FFFF is BGR): some pixels are yellow
        assert!(region.pixels.chunks(4).any(|p| p[3] > 250 && p[0] > 200 && p[1] > 200 && p[2] < 80));
        assert!(ass.render(1600).is_none(), "an unchanged picture isn't drawn again");
        let gone = ass.render(3500).expect("wiped when the line ends");
        assert!(gone.pixels.iter().all(|&b| b == 0));
    }
}
