//! Video and music on the TV without a browser: the TV's media service is handed a stream URL ([`uri`]), so its own
//! demuxers and decoders do the work and the picture goes to the app's video window.

#[cfg(target_os = "linux")]
pub mod ass;
#[cfg(target_os = "linux")]
mod dl;
#[cfg(target_os = "linux")]
pub mod uri;

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

static DEBUG: AtomicBool = AtomicBool::new(false);
static START: OnceLock<Instant> = OnceLock::new();

/// Turns detailed logging on or off (the app's "Detailed log" setting, or `KIPPER_DEBUG`).
pub fn set_debug(on: bool) {
    START.get_or_init(Instant::now);
    DEBUG.store(on, Ordering::Relaxed);
}

pub fn debug() -> bool {
    DEBUG.load(Ordering::Relaxed)
}

pub fn stamp() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// A detailed log line, only while [`debug`] is on.
#[macro_export]
macro_rules! debug_log {
    ($($arg:tt)*) => {
        if $crate::debug() {
            eprintln!("[{:9.3}] {}", $crate::stamp(), format_args!($($arg)*));
        }
    };
}

/// Where playback stands.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// opening, or filling after a seek
    Loading,
    Playing,
    Paused,
    Ended,
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Status {
    pub state: State,
    pub position: std::time::Duration,
    /// seeks the pipeline has said it finished (the TV's `seekDone`): a seek sent is done when this moves
    pub seeks_done: u32,
}
