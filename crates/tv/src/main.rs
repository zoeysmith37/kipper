//! Kipper: a native Jellyfin client for LG webOS TVs and the Linux desktop. The UI is drawn straight with OpenGL;
//! there's no web view anywhere. Built on the Crunchy fork's renderer and platform layer (MIT).

mod app;
mod gfx;
#[cfg(webos)]
mod luna;
mod platform;

/// The detailed log: off unless Settings or `KIPPER_DEBUG=1` turn it on.
pub mod debug {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    static DEBUG: AtomicBool = AtomicBool::new(false);
    static START: OnceLock<Instant> = OnceLock::new();

    pub fn set_debug(on: bool) {
        START.get_or_init(Instant::now);
        DEBUG.store(on, Ordering::Relaxed);
    }

    pub fn debug() -> bool {
        DEBUG.load(Ordering::Relaxed)
    }

    /// Seconds since logging was set up, to stamp detailed lines.
    pub fn stamp() -> f64 {
        START.get_or_init(Instant::now).elapsed().as_secs_f64()
    }
}

/// A detailed log line (with the time in front), only while [`debug::debug`] is on.
#[macro_export]
macro_rules! debug_log {
    ($($arg:tt)*) => {
        if $crate::debug::debug() {
            eprintln!("[{:9.3}] {}", $crate::debug::stamp(), format_args!($($arg)*));
        }
    };
}

fn main() -> anyhow::Result<()> {
    platform::log_to_file(&platform::data_dir());
    eprintln!("kipper {} starting, args {:?}", env!("CARGO_PKG_VERSION"), std::env::args().collect::<Vec<_>>());
    let result = platform::run(app::KipperApp::new());
    if let Err(error) = &result {
        eprintln!("kipper: fatal: {error:#}");
    }
    result
}
