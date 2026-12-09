//! The desktop's player: mpv, in its own window, steered over its JSON IPC socket. It plays every container, codec
//! and subtitle format as it is (ASS with all its styling), which is why the desktop asks the server for the file
//! untouched. Where playback is comes back as property changes.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use kipper_player::{State, Status};

pub struct Mpv {
    child: Child,
    socket: Arc<Mutex<Option<UnixStream>>>,
    status: Arc<Mutex<Status>>,
    path: PathBuf,
}

pub struct Options<'a> {
    pub url: &'a str,
    pub title: &'a str,
    pub from: Duration,
    pub video: bool,
    pub fullscreen: bool,
    /// subtitle files beside the stream (a transcode carries none of its own)
    pub subtitles: &'a [String],
}

impl Mpv {
    pub fn start(options: Options) -> Result<Mpv> {
        let path = std::env::temp_dir().join(format!("kipper-mpv-{}-{}.sock", std::process::id(), options.from.as_millis()));
        let _ = std::fs::remove_file(&path);
        let mut command = Command::new(std::env::var("KIPPER_MPV").unwrap_or_else(|_| "mpv".into()));
        command
            .arg("--no-terminal")
            .arg(format!("--input-ipc-server={}", path.display()))
            .arg(format!("--force-media-title={}", options.title))
            .arg(format!("--start={}", options.from.as_secs_f64()))
            .arg("--keep-open=no");
        // extra arguments, for a setup of the user's own (or the tests: `--ao=null`)
        for arg in std::env::var("KIPPER_MPV_ARGS").unwrap_or_default().split_whitespace() {
            command.arg(arg);
        }
        if options.video {
            command.arg(if options.fullscreen { "--fullscreen" } else { "--no-fullscreen" }).arg("--force-window=immediate");
        } else {
            command.arg("--no-video").arg("--force-window=no");
        }
        for sub in options.subtitles {
            command.arg(format!("--sub-file={sub}"));
        }
        command.arg(options.url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let child = command.spawn().context("mpv isn't installed (the desktop plays through it)")?;
        let status = Arc::new(Mutex::new(Status { state: State::Loading, position: options.from, seeks_done: 0 }));
        let socket = Arc::new(Mutex::new(None));
        let (thread_status, thread_socket, thread_path) = (status.clone(), socket.clone(), path.clone());
        std::thread::Builder::new().name("mpv".into()).spawn(move || listen(thread_path, thread_socket, thread_status))?;
        Ok(Mpv { child, socket, status, path })
    }

    pub fn status(&mut self) -> Status {
        // mpv gone (its window closed, or q): the end, for us
        if let Ok(Some(_)) = self.child.try_wait() {
            let mut s = self.status.lock().unwrap();
            if !matches!(s.state, State::Failed(_)) {
                s.state = State::Ended;
            }
        }
        self.status.lock().unwrap().clone()
    }

    fn send(&self, command: serde_json::Value) {
        if let Some(socket) = self.socket.lock().unwrap().as_mut() {
            let _ = writeln!(socket, "{}", serde_json::json!({ "command": command }));
        }
    }

    pub fn pause(&self) {
        self.send(serde_json::json!(["set_property", "pause", true]));
    }

    pub fn resume(&self) {
        self.send(serde_json::json!(["set_property", "pause", false]));
    }

    /// The file's `n`th audio track (from 1).
    pub fn audio(&self, n: usize) {
        self.send(serde_json::json!(["set_property", "aid", n]));
    }

    /// Subtitle size (1.0 normal) and timing (ms, later when positive).
    pub fn style(&self, scale: f32, delay_ms: i32) {
        self.send(serde_json::json!(["set_property", "sub-scale", scale]));
        self.send(serde_json::json!(["set_property", "sub-delay", delay_ms as f64 / 1000.0]));
    }

    /// The file's `n`th subtitle track (from 1), or none.
    pub fn subtitle(&self, n: Option<usize>) {
        let value = n.map_or(serde_json::json!("no"), |n| serde_json::json!(n));
        self.send(serde_json::json!(["set_property", "sid", value]));
    }

    pub fn seek(&self, to: Duration) {
        self.send(serde_json::json!(["seek", to.as_secs_f64(), "absolute"]));
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        self.send(serde_json::json!(["quit"]));
        std::thread::sleep(Duration::from_millis(50));
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.path);
    }
}

fn listen(path: PathBuf, socket: Arc<Mutex<Option<UnixStream>>>, status: Arc<Mutex<Status>>) {
    // mpv makes the socket a moment after it starts
    let stream = (0..100).find_map(|_| {
        UnixStream::connect(&path).ok().or_else(|| {
            std::thread::sleep(Duration::from_millis(50));
            None
        })
    });
    let Some(stream) = stream else { return };
    let Ok(mut writer) = stream.try_clone() else { return };
    for (id, name) in [(1, "time-pos"), (2, "pause"), (3, "eof-reached")] {
        let _ = writeln!(writer, "{}", serde_json::json!({"command": ["observe_property", id, name]}));
    }
    *socket.lock().unwrap() = Some(writer);
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        if message["event"] != "property-change" {
            continue;
        }
        let mut s = status.lock().unwrap();
        match message["name"].as_str() {
            Some("time-pos") => {
                if let Some(at) = message["data"].as_f64() {
                    s.position = Duration::from_secs_f64(at.max(0.0));
                    if s.state == State::Loading {
                        s.state = State::Playing;
                    }
                }
            }
            Some("pause") => match message["data"].as_bool() {
                Some(true) if s.state != State::Loading => s.state = State::Paused,
                Some(false) if s.state == State::Paused => s.state = State::Playing,
                _ => {}
            },
            Some("eof-reached") if message["data"].as_bool() == Some(true) => s.state = State::Ended,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// mpv plays a clip, reports where it is, seeks, and says when it's done. Skipped without mpv and ffmpeg.
    #[test]
    fn mpv_reports_position_and_end() {
        let dir = std::env::temp_dir().join(format!("kipper-mpv-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("tone.wav");
        let made = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=4"])
            .arg(&clip)
            .status()
            .is_ok_and(|s| s.success());
        if !made || Command::new("mpv").arg("--version").output().is_err() {
            return;
        }
        // SAFETY: tests in this module don't read it from other threads
        unsafe { std::env::set_var("KIPPER_MPV_ARGS", "--ao=null") };
        let url = clip.to_string_lossy().into_owned();
        let mut mpv = Mpv::start(Options { url: &url, title: "tone", from: Duration::ZERO, video: false, fullscreen: false, subtitles: &[] }).unwrap();
        let wait = |mpv: &mut Mpv, until: &dyn Fn(&Status) -> bool| {
            for _ in 0..100 {
                if until(&mpv.status()) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        };
        assert!(wait(&mut mpv, &|s| s.state == State::Playing), "it starts playing");
        mpv.pause();
        assert!(wait(&mut mpv, &|s| s.state == State::Paused), "it pauses");
        mpv.seek(Duration::from_secs(3));
        mpv.resume();
        assert!(wait(&mut mpv, &|s| s.position >= Duration::from_secs(3)), "it seeks");
        assert!(wait(&mut mpv, &|s| s.state == State::Ended), "it ends");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
