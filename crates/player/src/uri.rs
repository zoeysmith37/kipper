//! A stream played by URL: the pipeline is loaded in `URI` transport mode (as `<video src>` is on webOS) and does
//! the fetching, demuxing and decoding itself. Its events come back on its own thread; a thread here turns them
//! into a [`Status`] and carries out the controls.
//!
//! The load payload can be overridden for testing on a TV with `KIPPER_URI_PAYLOAD`, a JSON template where
//! `$URI`, `$APP`, `$WINDOW` and `$START_MS` are filled in.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;

use crate::starfish::{EVENT_POSITION, Event, Pipeline};
use crate::{State, Status};

const EVENT_ERROR: i32 = 18;
const EVENT_END_OF_STREAM: i32 = 28;
/// Load completed (the pipeline can play).
const EVENT_LOAD_COMPLETED: i32 = 2;

enum Control {
    Pause,
    Resume,
    Seek(Duration),
    Stop,
}

pub struct UriPlayer {
    control: Sender<Control>,
    status: Arc<Mutex<Status>>,
}

/// The payload for `url`, from `from`, into the video window `window` (none for music).
pub fn payload(url: &str, app_id: &str, window: Option<&str>, from: Duration) -> String {
    let start_ms = from.as_millis() as u64;
    if let Ok(template) = std::env::var("KIPPER_URI_PAYLOAD") {
        return template
            .replace("$URI", url)
            .replace("$APP", app_id)
            .replace("$WINDOW", window.unwrap_or(""))
            .replace("$START_MS", &start_ms.to_string());
    }
    let mut option = serde_json::json!({
        "appId": app_id,
        "queryPosition": true,
        "transmission": {"playTime": {"start": start_ms}},
    });
    if let Some(window) = window {
        option["windowId"] = window.into();
    }
    serde_json::json!({"args": [{"uri": url, "mediaTransportType": "URI", "option": option}]}).to_string()
}

impl UriPlayer {
    pub fn start(url: &str, app_id: &str, window: Option<&str>, from: Duration) -> Result<UriPlayer> {
        let payload = payload(url, app_id, window, from);
        crate::debug_log!("player: load {payload}");
        let mut pipeline = Pipeline::new()?;
        let events = pipeline.load(&payload)?;
        let status = Arc::new(Mutex::new(Status { state: State::Loading, position: from }));
        let (control, controls) = channel();
        let thread_status = status.clone();
        std::thread::Builder::new().name("player".into()).spawn(move || run(pipeline, events, controls, thread_status, from))?;
        Ok(UriPlayer { control, status })
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn pause(&self) {
        let _ = self.control.send(Control::Pause);
    }

    pub fn resume(&self) {
        let _ = self.control.send(Control::Resume);
    }

    pub fn seek(&self, to: Duration) {
        let _ = self.control.send(Control::Seek(to));
    }
}

impl Drop for UriPlayer {
    fn drop(&mut self) {
        let _ = self.control.send(Control::Stop);
    }
}

fn run(mut pipeline: Pipeline, events: Receiver<Event>, controls: Receiver<Control>, status: Arc<Mutex<Status>>, from: Duration) {
    let set = |state: State| status.lock().unwrap().state = state;
    let mut started = false;
    let mut paused = false;
    loop {
        match controls.recv_timeout(Duration::from_millis(50)) {
            Ok(Control::Pause) => {
                paused = pipeline.pause() || paused;
                set(State::Paused);
            }
            Ok(Control::Resume) => {
                paused = !pipeline.play() && paused;
                set(State::Playing);
            }
            Ok(Control::Seek(to)) => {
                pipeline.seek(to.as_millis() as u64);
                let mut s = status.lock().unwrap();
                s.position = to;
                s.state = State::Loading;
            }
            Ok(Control::Stop) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(_) => {}
        }
        while let Ok(event) = events.try_recv() {
            match event.kind {
                EVENT_POSITION if event.number >= 0 => {
                    let mut s = status.lock().unwrap();
                    s.position = Duration::from_nanos(event.number as u64);
                    if s.state == State::Loading {
                        s.state = if paused { State::Paused } else { State::Playing };
                    }
                }
                EVENT_LOAD_COMPLETED if !started => {
                    started = true;
                    // some firmware ignores the start time in the payload: seek there too
                    if from > Duration::from_secs(1) {
                        pipeline.seek(from.as_millis() as u64);
                    }
                    pipeline.play();
                }
                EVENT_END_OF_STREAM => set(State::Ended),
                EVENT_ERROR => {
                    eprintln!("player: pipeline error {} {}", event.number, event.text);
                    set(State::Failed(format!("{} ({})", event.text, event.number)));
                }
                kind => crate::debug_log!("player: event {kind} {} {}", event.number, event.text),
            }
        }
        // a pipeline that never says it loaded still gets told to play once it has
        if !started && pipeline.load_completed() {
            started = true;
            if from > Duration::from_secs(1) {
                pipeline.seek(from.as_millis() as u64);
            }
            pipeline.play();
        }
        // with queryPosition the pipeline sends no position events: ask (as Chromium does)
        if started {
            let at = pipeline.position();
            let mut s = status.lock().unwrap();
            if at > 0 && !matches!(s.state, State::Ended | State::Failed(_)) {
                let now = Duration::from_nanos(at as u64);
                if s.state == State::Loading && now != s.position {
                    s.state = if paused { State::Paused } else { State::Playing };
                }
                s.position = now;
            }
        }
    }
    pipeline.unload();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_payload_names_the_uri_window_and_start() {
        let p: serde_json::Value = serde_json::from_str(&payload("http://nas:8096/x", "org.kipper.tv", Some("_window_1"), Duration::from_secs(90))).unwrap();
        let args = &p["args"][0];
        assert_eq!(args["mediaTransportType"], "URI");
        assert_eq!(args["uri"], "http://nas:8096/x");
        assert_eq!(args["option"]["windowId"], "_window_1");
        assert_eq!(args["option"]["transmission"]["playTime"]["start"], 90_000);
    }
}
