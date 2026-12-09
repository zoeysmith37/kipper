//! Where frames are drawn and keys come from: the TV (Wayland + EGL, OpenGL ES 2) or, on a computer, a window
//! that simulates it (desktop OpenGL), both drawing through the same [`crate::gfx::Renderer`].

// Until playback lands (iteration 2), the video window, upload thread and player's icons go unused, and each
// build uses only its own half of the platform layer.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Mutex;

use crate::gfx::Renderer;

#[cfg(not(webos))]
pub mod desktop;
#[cfg(webos)]
pub mod webos;

/// Remote keys the app acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Ok,
    Back,
    /// the channel buttons (P+ / P−), Page Up and Page Down: a page of a list at a time
    PageUp,
    PageDown,
    /// anything else, by its platform code (logged, to map later)
    Other(u32),
}

/// What came from the remote since the last frame: keys, and the Magic Remote's pointer (in the UI's 1920x1080
/// coordinates).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Input {
    Key(Key),
    /// the pointer is here (it moved, or came onto the screen)
    Move(f32, f32),
    /// the pointer's button (OK on the remote while the pointer shows)
    Click,
    /// the wheel turned this many notches (down is positive)
    Wheel(i32),
    /// the pointer went away (hidden after the remote's arrows, or off the window)
    Leave,
    /// a character typed on a real keyboard (the desktop; a USB keyboard on the TV): fields take it straight
    Text(char),
    /// Ctrl+C: the focused field's text to the clipboard (the desktop)
    Copy,
}

/// What the platform drives: one call per frame with what the remote did since the last one.
pub trait App {
    /// Draws a frame. Returns `false` to quit.
    fn frame(&mut self, gfx: &mut Renderer, input: &[Input]) -> bool;
}

/// The app's id on the TV (`pkg/appinfo.json`): its data folder, its window and its media pipeline go by it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const APP_ID: &str = "org.kipper.tv";

/// The id SAM launched the app with (`APPID`), else [`APP_ID`].
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
/// Wakes the main loop at once: a background thread has handed it something (the worker's news, a picture on the
/// GPU). On the TV a screen at rest otherwise looks only every quarter second; the desktop loop never rests.
pub fn wake() {
    #[cfg(webos)]
    webos::wake();
}

pub fn app_id() -> String {
    std::env::var("APPID").unwrap_or_else(|_| APP_ID.to_string())
}

/// The window the TV's media pipeline shows video in: a part of our surface handed to the compositor, which puts the
/// decoded picture there, under what we draw (so the app draws transparent where it should show). The app asks for
/// it before playing and lets it go after; its id arrives a moment later and goes in the pipeline's load payload.
static VIDEO_WINDOW: Mutex<(bool, Option<String>)> = Mutex::new((false, None));

pub fn want_video_window(wanted: bool) {
    VIDEO_WINDOW.lock().unwrap().0 = wanted;
}

static VIDEO_RENEW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A new video window for the next stream. The TV ties a window's picture to the first pipeline shown in it: a
/// second stream loaded into the same window played its sound under a black screen (every restart after a refused
/// seek, every seek in a server stream), where a stream in a fresh window always showed.
pub fn renew_video_window() {
    VIDEO_WINDOW.lock().unwrap().1 = None;
    VIDEO_RENEW.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn take_video_renew() -> bool {
    VIDEO_RENEW.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// The video window's id once the compositor assigned one.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn video_window() -> Option<String> {
    let window = VIDEO_WINDOW.lock().unwrap();
    if window.0 { window.1.clone() } else { None }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn video_window_wanted() -> bool {
    VIDEO_WINDOW.lock().unwrap().0
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn set_video_window(id: Option<String>) {
    VIDEO_WINDOW.lock().unwrap().1 = id;
}

/// The size the app's surface is drawn at (the UI is laid out at 1920x1080 and scaled to it), as the settings say;
/// the platform picks a change up between frames.
static SURFACE_SIZE: Mutex<(i32, i32)> = Mutex::new((1920, 1080));

pub fn set_surface_size(width: i32, height: i32) {
    *SURFACE_SIZE.lock().unwrap() = (width, height);
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn surface_size_wanted() -> (i32, i32) {
    *SURFACE_SIZE.lock().unwrap()
}

/// A writable folder for the session, caches and logs: the first of the candidates the app can write to.
pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("KIPPER_DATA_DIR") {
        return PathBuf::from(dir);
    }
    let candidates: Vec<PathBuf> = if cfg!(webos) {
        vec![
            // survives reinstalls; may not be writable for a sandboxed app
            PathBuf::from(format!("/media/developer/apps/usr/palm/data/{APP_ID}")),
            std::env::var("HOME").map(|home| PathBuf::from(home).join(".kipper")).unwrap_or_default(),
            PathBuf::from(format!("/tmp/{APP_ID}")),
        ]
    } else {
        // the desktop: the XDG data folder, else ~/.local/share
        let data = std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|_| std::env::var("HOME").map(|home| PathBuf::from(home).join(".local/share")))
            .unwrap_or_else(|_| std::env::temp_dir());
        vec![data.join("kipper"), std::env::temp_dir().join("kipper")]
    };
    for dir in candidates.into_iter().filter(|dir| !dir.as_os_str().is_empty()) {
        let probe = dir.join(".write-test");
        if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&probe, b"").is_ok() {
            let _ = std::fs::remove_file(probe);
            return dir;
        }
    }
    std::env::temp_dir()
}

/// The language the TV's menus are in ("en-US"): `localeInfo.locales.UI` of its preferences, which the app's jail can
/// read. The simulator has no such file and takes `KIPPER_LANG` ("en", "pt-BR") instead.
pub fn ui_locale() -> Option<String> {
    if cfg!(webos) {
        let bytes = std::fs::read("/var/luna/preferences/localeInfo").ok()?;
        let info: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        info.pointer("/localeInfo/locales/UI")?.as_str().map(String::from)
    } else {
        std::env::var("KIPPER_LANG").ok().or_else(|| std::env::var("LANG").ok().filter(|l| !l.is_empty() && l != "C" && l != "POSIX"))
    }
}

static RELEASES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// How many keys have been let go since the start: a key held down repeats its press with none in between, so a
/// count that moved means a new press, not a held one.
pub fn releases() -> u32 {
    RELEASES.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn key_released() {
    RELEASES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

static FOREGROUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Whether the window is in front (not minimized: the screensaver, LG's Home or another app over it). The TV only
/// lends the video decoder to the app in front.
pub fn foreground() -> bool {
    FOREGROUND.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn set_foreground(front: bool) {
    FOREGROUND.store(front, std::sync::atomic::Ordering::Relaxed);
}

/// On the TV nothing reads stderr: send it to `kipper.log` in the data folder (the two runs before kept as `.1`
/// and `.2`).
pub fn log_to_file(dir: &std::path::Path) {
    #[cfg(webos)]
    {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn dup2(old: i32, new: i32) -> i32;
        }
        let path = dir.join("kipper.log");
        let _ = std::fs::rename(dir.join("kipper.log.1"), dir.join("kipper.log.2"));
        let _ = std::fs::rename(&path, dir.join("kipper.log.1"));
        if let Ok(file) = std::fs::File::create(&path) {
            unsafe {
                dup2(file.as_raw_fd(), 2);
            }
            std::mem::forget(file);
        }
    }
    #[cfg(not(webos))]
    let _ = dir;
}

/// Puts `text` on the clipboard (the desktop; the TV has none).
pub fn set_clipboard(text: &str) {
    #[cfg(not(webos))]
    desktop::set_clipboard(text);
    #[cfg(webos)]
    let _ = text;
}

#[cfg(not(webos))]
pub fn run(app: impl App + 'static) -> anyhow::Result<()> {
    desktop::run(app)
}

#[cfg(webos)]
pub fn run(app: impl App + 'static) -> anyhow::Result<()> {
    webos::run(app)
}
