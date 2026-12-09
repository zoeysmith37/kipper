//! A stream played by URL through the TV's media service, `luna://com.webos.media`: `load` hands it the URL (with
//! the app's video window), `subscribe` brings its events (position, end, errors), and `play`, `pause`, `seek` and
//! `unload` steer it by the media id `load` answers with. The service's own pipeline fetches, demuxes and decodes,
//! so anything the TV plays natively plays here. This is the route plx-native proved on webOS 5 to 26; the
//! window id must be in the `load` itself, or the pipeline fails with 104 ("fail to create AVProxy").
//!
//! One thread owns the bus registration and pumps its private GLib context; the app talks to it through a channel.
//! It registers as `com.webos.media.client.kipper` (the name Developer Mode lets call the media service), or
//! anonymously if that's refused. `KIPPER_URI_PAYLOAD` overrides the load payload for testing (`$URI`, `$APP`,
//! `$WINDOW` filled in).

use std::ffi::{CStr, CString, c_char, c_int, c_ulong, c_void};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};

use crate::dl::Library;
use crate::{State, Status};

#[repr(C)]
struct LsError {
    error_code: c_int,
    message: *mut c_char,
    file: *const c_char,
    line: c_int,
    func: *const c_char,
    padding: *mut c_void,
    magic: c_ulong,
}

type Filter = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> bool;

struct Api {
    error_init: unsafe extern "C" fn(*mut LsError) -> bool,
    error_free: unsafe extern "C" fn(*mut LsError),
    register: unsafe extern "C" fn(*const c_char, *mut *mut c_void, *mut LsError) -> bool,
    unregister: unsafe extern "C" fn(*mut c_void, *mut LsError) -> bool,
    attach: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut LsError) -> bool,
    call: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, Filter, *mut c_void, *mut c_ulong, *mut LsError) -> bool,
    payload: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    context_new: unsafe extern "C" fn() -> *mut c_void,
    iteration: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    _libraries: (Library, Library),
}

fn api() -> Result<&'static Api> {
    static API: OnceLock<std::result::Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| {
        let load = || -> Result<Api> {
            let luna = Library::open("libluna-service2.so.3")?;
            let glib = Library::open("libglib-2.0.so.0")?;
            unsafe {
                Ok(Api {
                    error_init: luna.get("LSErrorInit")?,
                    error_free: luna.get("LSErrorFree")?,
                    register: luna.get("LSRegister")?,
                    unregister: luna.get("LSUnregister")?,
                    attach: luna.get("LSGmainContextAttach")?,
                    call: luna.get("LSCall")?,
                    payload: luna.get("LSMessageGetPayload")?,
                    context_new: glib.get("g_main_context_new")?,
                    iteration: glib.get("g_main_context_iteration")?,
                    _libraries: (luna, glib),
                })
            }
        };
        load().map_err(|e| format!("{e:#}"))
    })
    .as_ref()
    .map_err(|e| anyhow!("{e}"))
}

struct Error(LsError);

impl Error {
    fn new(api: &Api) -> Error {
        let mut error: LsError = unsafe { std::mem::zeroed() };
        unsafe { (api.error_init)(&mut error) };
        Error(error)
    }
    fn text(&self) -> String {
        if self.0.message.is_null() {
            format!("error {}", self.0.error_code)
        } else {
            format!("{} ({})", unsafe { CStr::from_ptr(self.0.message) }.to_string_lossy(), self.0.error_code)
        }
    }
    fn free(&mut self, api: &Api) {
        unsafe { (api.error_free)(&mut self.0) };
    }
}

/// A bus registration on its own GLib context.
struct Bus {
    handle: *mut c_void,
    context: *mut c_void,
}

impl Bus {
    fn register(name: Option<&str>) -> Result<Bus> {
        let api = api()?;
        let context = unsafe { (api.context_new)() };
        let name = name.map(CString::new).transpose()?;
        let mut handle = std::ptr::null_mut();
        let mut error = Error::new(api);
        if !unsafe { (api.register)(name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()), &mut handle, &mut error.0) } || handle.is_null() {
            let text = error.text();
            error.free(api);
            bail!("register: {text}");
        }
        error.free(api);
        let mut error = Error::new(api);
        if !unsafe { (api.attach)(handle, context, &mut error.0) } {
            let text = error.text();
            error.free(api);
            bail!("attach: {text}");
        }
        error.free(api);
        Ok(Bus { handle, context })
    }

    /// Calls `luna://com.webos.media/<method>`; every reply (a subscription's too) goes to `replies`.
    fn call(&self, method: &str, payload: &str, replies: &Sender<String>) -> Result<()> {
        let api = api()?;
        let uri = CString::new(format!("luna://com.webos.media/{method}"))?;
        let payload = CString::new(payload)?;
        // leaked on purpose: the bus may call back with it for as long as the registration lives
        let context = Box::into_raw(Box::new(Mutex::new(replies.clone()))).cast::<c_void>();
        let mut error = Error::new(api);
        let ok = unsafe { (api.call)(self.handle, uri.as_ptr(), payload.as_ptr(), on_message, context, std::ptr::null_mut(), &mut error.0) };
        let text = error.text();
        error.free(api);
        if ok { Ok(()) } else { bail!("{method}: {text}") }
    }

    fn pump(&self) {
        if let Ok(api) = api() {
            for _ in 0..32 {
                if unsafe { (api.iteration)(self.context, 0) } == 0 {
                    break;
                }
            }
        }
    }

    fn unregister(self) {
        if let Ok(api) = api() {
            let mut error = Error::new(api);
            unsafe { (api.unregister)(self.handle, &mut error.0) };
            error.free(api);
        }
    }
}

unsafe extern "C" fn on_message(_handle: *mut c_void, message: *mut c_void, context: *mut c_void) -> bool {
    let Ok(api) = api() else { return true };
    let text = unsafe { (api.payload)(message) };
    if !text.is_null() {
        let text = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
        if let Ok(sender) = unsafe { &*context.cast::<Mutex<Sender<String>>>() }.lock() {
            let _ = sender.send(text);
        }
    }
    true
}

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

/// The `load` payload for `url` into the window `window` (none for music), starting at `from`.
///
/// The `payload` is webOS's mediaOption. A server-side stream is HLS (`master.m3u8`), which needs
/// `mediaTransportType: "HLS"`: left to the default ("URI") the pipeline takes the playlist for a file and answers
/// "Media Not Found (202)". A start part-way goes in as `transmission.playTime.start`, so the pipeline begins there
/// rather than loading from the top and being asked to seek (which some files, AV1 MKVs among them, refuse).
pub fn payload(url: &str, app_id: &str, window: Option<&str>, from: Duration) -> String {
    if let Ok(template) = std::env::var("KIPPER_URI_PAYLOAD") {
        return template.replace("$URI", url).replace("$APP", app_id).replace("$WINDOW", window.unwrap_or(""));
    }
    let mut option = serde_json::json!({ "appId": app_id });
    match window {
        Some(window) => option["windowId"] = window.into(),
        // music: nothing to show, and no window to ask for
        None => option["windowType"] = "NoWindow".into(),
    }
    if from > Duration::from_secs(1) {
        option["transmission"] = serde_json::json!({ "playTime": { "start": from.as_millis() as u64 } });
    }
    let mut media_option = serde_json::json!({ "option": option });
    if is_hls(url) {
        media_option["mediaTransportType"] = "HLS".into();
    }
    serde_json::json!({"uri": url, "type": "media", "payload": media_option}).to_string()
}

/// The load for the log: the token in its URL hidden.
fn redact(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.to_ascii_lowercase().find("apikey=").or_else(|| rest.to_ascii_lowercase().find("api_key=")) {
        let key_end = at + rest[at..].find('=').map_or(0, |i| i + 1);
        out.push_str(&rest[..key_end]);
        out.push('…');
        let value_end = rest[key_end..].find(|c: char| c == '&' || c == '"').map_or(rest.len(), |i| key_end + i);
        rest = &rest[value_end..];
    }
    out.push_str(rest);
    out
}

/// A playlist rather than a file: the server's HLS (a transcode, or a stream it remuxes).
fn is_hls(url: &str) -> bool {
    url.split('?').next().is_some_and(|path| path.to_ascii_lowercase().ends_with(".m3u8"))
}

impl UriPlayer {
    pub fn start(url: &str, app_id: &str, window: Option<&str>, from: Duration) -> Result<UriPlayer> {
        api()?;
        let load = payload(url, app_id, window, from);
        let status = Arc::new(Mutex::new(Status { state: State::Loading, position: from, seeks_done: 0 }));
        let (control, controls) = channel();
        let thread_status = status.clone();
        std::thread::Builder::new().name("player".into()).spawn(move || {
            if let Err(error) = run(&load, controls, &thread_status, from) {
                eprintln!("player: {error:#}");
                thread_status.lock().unwrap().state = State::Failed(format!("{error:#}"));
            }
        })?;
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

/// What one message from the service says.
#[derive(Debug, Default, PartialEq)]
pub struct Message {
    pub media_id: Option<String>,
    pub return_value: Option<bool>,
    pub error: Option<String>,
    pub position_ms: Option<i64>,
    /// what the pipeline found in the stream ("sourceInfo"): its video tracks
    pub video_tracks: Option<u64>,
    /// the pipeline is drawing pictures ("videoInfo": it comes once frames decode)
    pub picture: bool,
    /// a seek finished ("seekDone")
    pub seek_done: bool,
    pub load_completed: bool,
    pub ended: bool,
    pub playing: bool,
    pub paused: bool,
}

pub fn parse(text: &str) -> Message {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(text) else { return Message::default() };
    let error_of = |v: &serde_json::Value| {
        let code = v.get("errorCode").map(|c| c.to_string());
        let text = v.get("errorText").and_then(|t| t.as_str()).map(String::from);
        match (text, code) {
            (Some(text), Some(code)) => Some(format!("{text} ({code})")),
            (Some(text), None) => Some(text),
            (None, Some(code)) => Some(format!("error {code}")),
            (None, None) => None,
        }
    };
    let number = |v: &serde_json::Value| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).filter(|n| *n >= 0);
    Message {
        media_id: json.get("mediaId").and_then(|m| m.as_str()).map(String::from),
        return_value: json.get("returnValue").and_then(|r| r.as_bool()),
        error: json.get("error").and_then(|e| error_of(e).or_else(|| e.as_str().map(String::from))).or_else(|| {
            (json.get("returnValue").and_then(|r| r.as_bool()) == Some(false)).then(|| error_of(&json).unwrap_or_else(|| "refused".into()))
        }),
        position_ms: json.get("currentTime").and_then(|t| number(t).or_else(|| t.get("currentTime").and_then(number))),
        video_tracks: json.pointer("/sourceInfo/programInfo/0/numVideoTracks").and_then(|n| n.as_u64()),
        picture: json.get("videoInfo").is_some(),
        seek_done: json.get("seekDone").is_some(),
        load_completed: json.get("loadCompleted").is_some(),
        ended: json.get("endOfStream").is_some(),
        playing: json.get("playing").is_some(),
        paused: json.get("paused").is_some(),
    }
}

/// Moves the player to `state`, unless it has failed: a failure sticks. The service often reports "playing" a
/// moment after an error (a resume or seek it refused, carrying on from 0:00), and the app must see the error to
/// stream the file another way.
fn set_state(status: &Mutex<Status>, state: State) {
    let mut status = status.lock().unwrap();
    if !matches!(status.state, State::Failed(_)) {
        status.state = state;
    }
}

/// The TV's media pipeline, one player at a time: a player holds this from registering on the bus to leaving it.
/// A new stream (the next song, the next episode, a restart from the server) starts the moment the app drops the
/// last player, but that player is still unloading and still holds `com.webos.media.client.kipper` for a moment;
/// two at once and the service answers the new one with "Media Not Found" or an unknown error (-1).
static PIPELINE: Mutex<()> = Mutex::new(());

/// Waits (up to `patience`) for the player before to let go of the pipeline. A player that never lets go (a hung
/// call) isn't waited on for ever: the new one goes ahead.
fn take_pipeline(patience: Duration) -> Option<std::sync::MutexGuard<'static, ()>> {
    let until = Instant::now() + patience;
    loop {
        match PIPELINE.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        }
    }
}

/// Playing this long with no picture decoded is a failure.
const NO_PICTURE_MS: i64 = 10_000;

fn run(load: &str, controls: Receiver<Control>, status: &Mutex<Status>, from: Duration) -> Result<()> {
    // a video window: pictures are expected
    let video = serde_json::from_str::<serde_json::Value>(load).ok().and_then(|v| v.pointer("/payload/option/windowId").cloned()).is_some();
    let (mut picture, mut found_tracks, mut first_position) = (false, None::<u64>, None::<i64>);
    let mut positions_logged = 0;
    let waited = Instant::now();
    let _pipeline = take_pipeline(Duration::from_secs(3));
    if waited.elapsed() > Duration::from_millis(20) {
        crate::debug_log!("player: waited {:?} for the last player to let go", waited.elapsed());
    }
    // stopped while it waited: never load
    if let Ok(Control::Stop) | Err(std::sync::mpsc::TryRecvError::Disconnected) = controls.try_recv() {
        return Ok(());
    }
    let (replies, inbox) = channel::<String>();
    let mut tried_anonymous = false;
    let mut bus = match Bus::register(Some("com.webos.media.client.kipper")) {
        Ok(bus) => bus,
        Err(error) => {
            eprintln!("player: named registration refused ({error:#}); going anonymous");
            tried_anonymous = true;
            Bus::register(None)?
        }
    };
    eprintln!("player: load {}", redact(load));
    bus.call("load", load, &replies)?;
    let mut media: Option<String> = None;
    let mut started = false;
    // a start part-way: checked against where it reports it is first
    let mut start_check = from > Duration::from_secs(1);
    let asked = Instant::now();
    // a failure sticks: the service often reports "playing" a moment after an error (a resume or seek it refused,
    // carrying on from 0:00), and the app must see the error to stream the file another way
    let set = |state: State| set_state(status, state);
    let result = 'main: loop {
        // the app's controls
        match controls.recv_timeout(Duration::from_millis(10)) {
            Ok(Control::Stop) | Err(RecvTimeoutError::Disconnected) => break 'main Ok(()),
            Ok(control) => {
                if let Some(id) = &media {
                    let (method, body) = match control {
                        Control::Pause => ("pause", serde_json::json!({"mediaId": id})),
                        Control::Resume => ("play", serde_json::json!({"mediaId": id})),
                        Control::Seek(to) => ("seek", serde_json::json!({"mediaId": id, "position": to.as_millis() as u64})),
                        Control::Stop => unreachable!(),
                    };
                    eprintln!("player: → {method} {body}");
                    if let Err(error) = bus.call(method, &body.to_string(), &replies) {
                        eprintln!("player: {error:#}");
                    }
                    match method {
                        "pause" => set(State::Paused),
                        "play" => set(State::Playing),
                        _ => {
                            let mut s = status.lock().unwrap();
                            if let Control::Seek(to) = control {
                                s.position = to;
                            }
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        bus.pump();
        // what the service said
        while let Ok(text) = inbox.try_recv() {
            // everything the service says, but the once-a-second position only in the detailed log
            if text.contains("currentTime") && !text.contains("error") {
                crate::debug_log!("player: ← {text}");
            } else {
                eprintln!("player: ← {text}");
            }
            let message = parse(&text);
            if media.is_none() {
                if let Some(error) = &message.error {
                    // a named client may register yet be denied the call: once more, anonymously
                    if !tried_anonymous && error.to_lowercase().contains("denied") {
                        eprintln!("player: load denied to the named client; going anonymous");
                        tried_anonymous = true;
                        bus.unregister();
                        bus = Bus::register(None)?;
                        bus.call("load", load, &replies)?;
                        continue;
                    }
                    break 'main Err(anyhow!("{error}"));
                }
                if let Some(id) = message.media_id.clone() {
                    eprintln!("player: loaded as {id}");
                    bus.call("subscribe", &serde_json::json!({"mediaId": id, "subscribe": true}).to_string(), &replies)?;
                    media = Some(id);
                }
                continue;
            }
            if let Some(error) = message.error.filter(|_| message.return_value != Some(true)) {
                eprintln!("player: {error}");
                // a refused control isn't the end; an error event from the pipeline is
                if message.return_value.is_none() {
                    set(State::Failed(error));
                }
                continue;
            }
            if message.load_completed && !started {
                started = true;
                let id = media.clone().unwrap_or_default();
                // the start went in with the load; a pipeline that ignored it is sent there once it reports
                bus.call("play", &serde_json::json!({"mediaId": id}).to_string(), &replies)?;
            }
            if let (Some(ms), true) = (message.position_ms, start_check) {
                start_check = false;
                if (ms as u64) + 5_000 < from.as_millis() as u64 {
                    eprintln!("player: started at {ms} ms, not {} ms: seeking there", from.as_millis());
                    if let Some(id) = &media {
                        bus.call("seek", &serde_json::json!({"mediaId": id, "position": from.as_millis() as u64}).to_string(), &replies)?;
                    }
                }
            }
            // sound without pictures: a stream whose video the TV can't decode plays on, black. It's a failure,
            // so the app can stream the file another way. (Only once the pipeline has said what's in the stream:
            // a pipeline that never says leaves this alone.)
            if let Some(tracks) = message.video_tracks {
                found_tracks = Some(tracks);
                if video && tracks == 0 {
                    eprintln!("player: the TV found no video in the stream");
                    set(State::Failed("No picture: the TV found no video in the stream".into()));
                }
            }
            if message.picture && !picture {
                picture = true;
                eprintln!("player: pictures are coming");
            }
            if let Some(ms) = message.position_ms
                && video
                && !picture
                && found_tracks.is_some()
            {
                let first = *first_position.get_or_insert(ms);
                if ms - first > NO_PICTURE_MS {
                    eprintln!("player: {} s of sound and no picture", (ms - first) / 1000);
                    set(State::Failed("No picture: the TV couldn't decode the video".into()));
                }
            }
            // the first positions, in the log: where the TV's clock starts tells a stream whose video waits on timestamps
            if let Some(ms) = message.position_ms
                && positions_logged < 3
            {
                positions_logged += 1;
                eprintln!("player: position {ms} ms");
            }
            if let Some(ms) = message.position_ms {
                let mut s = status.lock().unwrap();
                s.position = Duration::from_millis(ms as u64);
                if s.state == State::Loading {
                    s.state = State::Playing;
                }
            }
            if message.seek_done {
                status.lock().unwrap().seeks_done += 1;
            }
            if message.playing {
                set(State::Playing);
            }
            if message.paused {
                set(State::Paused);
            }
            if message.ended {
                set(State::Ended);
            }
        }
        if media.is_none() && asked.elapsed() > Duration::from_secs(20) {
            break 'main Err(anyhow!("the TV's media service didn't answer"));
        }
    };
    // unload, and let it reach the service before leaving the bus (the service unloads for a client that leaves)
    if let Some(id) = &media {
        let _ = bus.call("unload", &serde_json::json!({"mediaId": id}).to_string(), &replies);
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            bus.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    bus.unregister();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_puts_the_uri_on_top_and_the_window_in_the_option() {
        let p: serde_json::Value = serde_json::from_str(&payload("http://nas:8096/x", "org.kipper.tv", Some("_window_1"), Duration::ZERO)).unwrap();
        assert_eq!(p["uri"], "http://nas:8096/x");
        assert_eq!(p["type"], "media");
        assert_eq!(p["payload"]["option"]["windowId"], "_window_1");
        assert_eq!(p["payload"]["option"]["appId"], "org.kipper.tv");
        let music: serde_json::Value = serde_json::from_str(&payload("http://nas:8096/a", "org.kipper.tv", None, Duration::ZERO)).unwrap();
        assert_eq!(music["payload"]["option"]["windowType"], "NoWindow");
        assert!(p["payload"].get("mediaTransportType").is_none(), "a file is the default, URI");
        assert!(p["payload"]["option"].get("transmission").is_none(), "from the top: no start");
    }

    #[test]
    fn a_server_stream_is_loaded_as_hls_and_a_resume_starts_where_it_left_off() {
        let hls = "http://nas:8096/videos/abc/master.m3u8?MediaSourceId=abc&ApiKey=k";
        let p: serde_json::Value = serde_json::from_str(&payload(hls, "org.kipper.tv", Some("_w"), Duration::ZERO)).unwrap();
        assert_eq!(p["payload"]["mediaTransportType"], "HLS");
        let resume: serde_json::Value =
            serde_json::from_str(&payload("http://nas:8096/Videos/abc/stream.mkv?static=true", "org.kipper.tv", Some("_w"), Duration::from_secs(754))).unwrap();
        assert_eq!(resume["payload"]["option"]["transmission"]["playTime"]["start"], 754_000);
        assert!(resume["payload"].get("mediaTransportType").is_none());
    }

    #[test]
    fn messages_read_both_shapes_of_position_and_errors() {
        assert_eq!(parse(r#"{"currentTime":1234,"mediaId":"_m"}"#).position_ms, Some(1234));
        assert_eq!(parse(r#"{"currentTime":{"currentTime":99,"mediaId":"_m"}}"#).position_ms, Some(99));
        assert_eq!(parse(r#"{"returnValue":true,"mediaId":"_m1"}"#).media_id.as_deref(), Some("_m1"));
        assert_eq!(parse(r#"{"error":{"errorCode":200,"errorText":"Audio Codec Not Supported"}}"#).error.as_deref(), Some("Audio Codec Not Supported (200)"));
        assert_eq!(parse(r#"{"returnValue":false,"errorText":"Denied method call"}"#).error.as_deref(), Some("Denied method call"));
        assert!(parse(r#"{"endOfStream":{"mediaId":"_m"}}"#).ended);
        let source = parse(r#"{"sourceInfo":{"numPrograms":1,"container":"mp4","programInfo":[{"numVideoTracks":0,"numAudioTracks":1}]}}"#);
        assert_eq!((source.video_tracks, source.picture), (Some(0), false), "a stream the TV found no video in");
        assert!(parse(r#"{"videoInfo":{"width":1920,"height":1080}}"#).picture);
        assert_eq!(parse(r#"{"currentTime":5}"#).video_tracks, None);
        assert!(parse(r#"{"loadCompleted":{"mediaId":"_m"}}"#).load_completed);
    }

    #[test]
    fn a_new_player_waits_for_the_last_to_let_go_of_the_pipeline() {
        let first = take_pipeline(Duration::from_secs(1)).expect("free at first");
        let waiter = std::thread::spawn(|| {
            let asked = Instant::now();
            let got = take_pipeline(Duration::from_secs(2)).is_some();
            (got, asked.elapsed())
        });
        std::thread::sleep(Duration::from_millis(150));
        drop(first);
        let (got, waited) = waiter.join().unwrap();
        assert!(got);
        assert!(waited >= Duration::from_millis(120), "it waited for the unload ({waited:?})");
        // one that never lets go isn't waited on for ever
        let _stuck = take_pipeline(Duration::from_secs(1)).unwrap();
        let gave_up = std::thread::spawn(|| take_pipeline(Duration::from_millis(50)).is_none()).join().unwrap();
        assert!(gave_up);
    }

    #[test]
    fn the_logged_load_hides_the_token() {
        let load = payload("http://nas/videos/x/master.m3u8?MediaSourceId=x&ApiKey=secret&a=1", "app", Some("_w"), Duration::ZERO);
        let logged = redact(&load);
        assert!(!logged.contains("secret"), "{logged}");
        assert!(logged.contains("ApiKey=…&a=1"));
    }

    #[test]
    fn a_refused_resume_stays_a_failure_when_the_tv_plays_on_from_the_top() {
        let status = Mutex::new(Status { state: State::Loading, position: Duration::ZERO, seeks_done: 0 });
        set_state(&status, State::Failed("Resume error (702)".into()));
        set_state(&status, State::Playing);
        assert_eq!(status.lock().unwrap().state, State::Failed("Resume error (702)".into()));
    }
}

