//! Playing: a video, or a queue of songs. The server picks how ([`kipper_jf::playback`]); the TV plays through its
//! own media pipeline into the video window under the UI (the page draws transparent there, with the subtitles and
//! controls on top), and the desktop through mpv. Where playback is goes back to the server as it goes, so Continue
//! Watching and watched marks follow.
//!
//! The controls: with nothing shown, Left and Right skip back 10 s and on 30 s and OK brings the control row (skip
//! back, play/pause, skip on, next episode, subtitles, subtitle style, audio, quality). Up from the row is the
//! playhead: the arrows choose where (speeding up when held) and OK goes there. Back hides the controls, then stops. Songs move on to the next by themselves, and an episode to the next after a 10 s "Up next".
//! While the server's media segments say an intro, recap or credits are on, a skip button shows and OK takes it.
//!
//! A transcode can't be seeked in (the server makes it as it goes): it's started again at the new time, as
//! Jellyfin's own clients do. A seek the TV refuses in a direct play loads the file again at that time.

use std::time::{Duration, Instant};

use kipper_jf::model::{Card, Kind};
use kipper_jf::playback::{PlayMethod, Segment, Stream};
use kipper_jf::subtitles::Track;
use kipper_player::State as PlayState;

use crate::gfx::{Color, Font, Icon, Rect};
use crate::platform::Key;

use super::i18n::{Text, t, tr};
use super::theme::*;
use super::pointer::Spot;
use super::ui::Ui;
use super::worker::{Command, Event, Phase, next_key};
use super::{Env, Nav, Page, State};

/// The engine underneath.
pub(super) enum Engine {
    #[cfg(webos)]
    Tv(kipper_player::uri::UriPlayer),
    #[cfg(not(webos))]
    Mpv(super::mpv::Mpv),
    /// tests: records what it's told, plays nothing
    #[cfg(test)]
    Fake(fake::Fake),
}

/// The engine the tests use: what it was told goes in a log, and its state is theirs to set.
#[cfg(test)]
pub(super) mod fake {
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    use kipper_player::{State, Status};

    thread_local! {
        static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    pub struct Fake {
        pub status: Arc<Mutex<Status>>,
    }

    pub fn log(line: String) {
        LOG.with(|log| log.borrow_mut().push(line));
    }

    /// What the engines were told since the last call.
    pub fn take() -> Vec<String> {
        LOG.with(|log| std::mem::take(&mut *log.borrow_mut()))
    }

    /// Opens `url`; one with "fail" in it can't be played.
    pub fn open(url: &str) -> Result<Fake, String> {
        log(format!("open {url}"));
        if url.contains("fail") {
            return Err("can't play that".into());
        }
        let status = Arc::new(Mutex::new(Status { state: State::Playing, position: std::time::Duration::ZERO, seeks_done: 0 }));
        Ok(Fake { status })
    }
}

impl Engine {
    /// Opens `url` from `from`: on the TV through its media service (into `window` for video), on the desktop in
    /// mpv (with `subs` beside it).
    #[allow(unused_variables, unreachable_code)]
    pub(super) fn open(url: &str, title: &str, from: Duration, video: bool, window: Option<&str>, subs: &[String], fullscreen: bool) -> Result<Engine, String> {
        #[cfg(test)]
        {
            return fake::open(url).map(Engine::Fake);
        }
        #[cfg(webos)]
        {
            kipper_player::uri::UriPlayer::start(url, &crate::platform::app_id(), window, from).map(Engine::Tv).map_err(|e| format!("{e:#}"))
        }
        #[cfg(not(webos))]
        {
            let options = super::mpv::Options { url, title, from, video, fullscreen, subtitles: subs };
            super::mpv::Mpv::start(options).map(Engine::Mpv).map_err(|e| format!("{e:#}"))
        }
    }

    pub(super) fn status(&mut self) -> kipper_player::Status {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.status(),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.status(),
            #[cfg(test)]
            Engine::Fake(fake) => fake.status.lock().unwrap().clone(),
        }
    }
    pub(super) fn pause(&self) {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.pause(),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.pause(),
            #[cfg(test)]
            Engine::Fake(_) => fake::log("pause".into()),
        }
    }
    pub(super) fn resume(&self) {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.resume(),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.resume(),
            #[cfg(test)]
            Engine::Fake(_) => fake::log("resume".into()),
        }
    }
    pub(super) fn seek(&self, to: Duration) {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.seek(to),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.seek(to),
            #[cfg(test)]
            Engine::Fake(_) => fake::log(format!("seek {}", to.as_secs())),
        }
    }
}

/// A list open over the picture.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Menu {
    Subtitles(usize),
    /// subtitle size, then timing
    SubtitleStyle(usize),
    Audio(usize),
    Quality(usize),
}

/// The control row's buttons.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Button {
    Favourite,
    Watched,
    Back,
    PlayPause,
    Forward,
    NextEpisode,
    PrevEpisode,
    Subtitles,
    SubtitleStyle,
    Audio,
    Quality,
}

/// Where the remote is: nothing shown, on the control row, or on the playhead (choosing where to go).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Zone {
    Hidden,
    Controls(usize),
    Scrub { to: f64 },
}

/// The quality menu: the server's choice (as it is, where it can), or a cap it transcodes down to.
const QUALITIES: [(&str, Option<u64>); 5] =
    [("Original", None), ("20 Mbps", Some(20_000_000)), ("10 Mbps", Some(10_000_000)), ("4 Mbps", Some(4_000_000)), ("1.5 Mbps", Some(1_500_000))];

/// The size libass draws at (the UI's own frame).
pub const SUBTITLE_W: u32 = 1920;
pub const SUBTITLE_H: u32 = 1080;

/// Whether the app draws subtitles itself: on the TV (mpv draws its own on the desktop), or anywhere with
/// `KIPPER_DRAW_SUBTITLES` (for trying it out).
fn draws_subtitles() -> bool {
    cfg!(webos) || std::env::var_os("KIPPER_DRAW_SUBTITLES").is_some()
}

/// The file libass falls back on for anything the subtitle's own fonts don't cover (Japanese included).
fn default_font() -> Option<std::path::PathBuf> {
    let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|d| d.join("assets/fonts/fallback/NotoSansJP-Regular.otf")));
    [beside, Some("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into()), Some("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc".into())]
        .into_iter()
        .flatten()
        .find(|p| p.exists())
}

/// The subtitle URL asking the server for ASS (it converts SRT and VTT), so libass draws them all.
fn as_ass(url: &str) -> String {
    let (path, query) = url.split_once('?').map_or((url, ""), |(p, q)| (p, q));
    let path = match path.rfind("/Stream.") {
        Some(at) => format!("{}/Stream.ass", &path[..at]),
        None => path.to_string(),
    };
    if query.is_empty() { path } else { format!("{path}?{query}") }
}

/// What the server does next for a stream the TV gave up on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fallback {
    /// copies the file's video and audio into a fresh stream from the time wanted
    Remux,
    /// converts it (HLS)
    Convert,
}

/// A seek sent, waited on.
struct SeekWait {
    since: Instant,
    to: Duration,
    /// the engine's count of finished seeks when it was sent (`None`: a new stream, which has its own count)
    done_before: Option<u32>,
}

/// Longest a seek shows its spinner, landed or not.
const SPINNER_MAX: Duration = Duration::from_secs(10);
/// A seek that lands sooner shows no spinner.
const SPINNER_AFTER: Duration = Duration::from_millis(150);

impl SeekWait {
    /// The seek is done: the pipeline said so, or it's playing (or paused) near where it was sent.
    fn landed(&self, status: &kipper_player::Status) -> bool {
        let said = self.done_before.is_some_and(|before| status.seeks_done > before);
        let near = (status.position.as_secs_f64() - self.to.as_secs_f64()).abs() < 3.0;
        let there = matches!(status.state, PlayState::Playing | PlayState::Paused) && near && self.since.elapsed() >= Duration::from_millis(400);
        said || there || matches!(status.state, PlayState::Failed(_) | PlayState::Ended) || self.since.elapsed() >= SPINNER_MAX
    }
}

/// A ring of dots turning, centred on (`x`, `y`): something's on its way.
fn spinner(ui: &mut Ui, x: f32, y: f32) {
    ui.gfx.rect(Rect::new(x - 44.0, y - 44.0, 88.0, 88.0), 44.0, Color(0.0, 0.0, 0.0, 0.45));
    // twelve steps a second: the frames between are the same and aren't drawn
    let step = (ui.t * 12.0).floor() as usize;
    for i in 0..10 {
        let angle = i as f32 / 10.0 * std::f32::consts::TAU;
        let age = (step + 10 - i % 10) % 10;
        let alpha = 1.0 - age as f32 / 10.0;
        let (dx, dy) = (angle.cos() * 26.0, angle.sin() * 26.0);
        ui.gfx.rect(Rect::new(x + dx - 4.0, y + dy - 4.0, 8.0, 8.0), 4.0, Color(1.0, 1.0, 1.0, 0.25 + 0.75 * alpha));
    }
}

/// Files the TV has refused a seek or a resume in, this session: their seeks and resumes go to the server at once.
static WONT_SEEK: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn wont_seek(item_id: &str) -> bool {
    WONT_SEEK.lock().is_ok_and(|ids| ids.iter().any(|id| id == item_id))
}

/// Seeks and resumes in this file go to the server: the TV refused one already this session, or the video is AV1 or
/// VP9 (every AV1 file the TV was asked to resume or seek in refused, and those can't be copied: they're converted).
fn seeks_on_server(stream: &Stream) -> bool {
    !stream.copyable || wont_seek(&stream.item_id)
}

fn remember_wont_seek(item_id: &str) {
    if let Ok(mut ids) = WONT_SEEK.lock()
        && !ids.iter().any(|id| id == item_id)
    {
        ids.push(item_id.to_string());
    }
}

/// How long after a seek a failure is taken as the TV refusing it (a large file over the network can take a
/// while to give up).
const SEEK_PROBATION: Duration = Duration::from_secs(30);

/// How long an ended episode waits to hear whether there's one after it.
const NEXT_WAIT: Duration = Duration::from_secs(15);

const BUTTON_AREA: u8 = 80;
const PLAYHEAD_AREA: u8 = 81;
const MENU_AREA: u8 = 82;
const BAR_X: f32 = PAD;
const BAR_W: f32 = 1920.0 - 2.0 * PAD;
const BAR_Y: f32 = 880.0;

pub struct PlayerPage {
    queue: Vec<Card>,
    at: usize,
    key: u64,
    stream: Option<Stream>,
    engine: Option<Engine>,
    /// a seek (or a restart) on its way: the spinner shows until the picture is moving where it was sent
    seeking: Option<SeekWait>,
    /// a stream has been shown in the video window: the next one gets a fresh window (the TV shows a second
    /// pipeline's sound in a used window, but not its picture)
    window_used: bool,
    error: Option<Text>,
    /// the subtitle track shown (index into the stream's), and its cues once read (the TV draws them)
    subtitle: Option<usize>,
    cues: Option<Track>,
    /// libass, when it's here: the track drawn as written, the scale it was set to, and whether the layer
    /// needs wiping before it's drawn into
    ass: Option<kipper_player::ass::Ass>,
    ass_scale: f64,
    ass_fresh: bool,
    /// how far the dialogue is lifted (clear of the controls while they show)
    ass_lift: f64,
    /// where to start the next engine (a track change starts the stream again from here)
    start_at: Option<Duration>,
    controls_until: Instant,
    zone: Zone,
    menu: Option<Menu>,
    reported: Option<Instant>,
    last: kipper_player::Status,
    done: bool,
    /// the audio track asked for (kept when the stream starts again)
    audio: Option<i32>,
    /// the server streams it (copying what it can), once the TV couldn't seek in the file or switch its audio
    server_side: bool,
    quality: usize,
    /// a seek just sent (or a start part-way in), to hand to the server if the TV refuses it
    seek_retry: Option<(Instant, Duration)>,
    /// the server was told this stream started (and not yet that it stopped)
    started: bool,
    /// the server copies the file into a fresh stream from where it's wanted (the TV won't seek in it)
    remux: bool,
    /// when the episode after this one was asked for, until the answer comes
    next_asked: Option<Instant>,
    /// the key of this item's own answers (its skippable parts, its neighbours): one an item, kept through restarts
    /// of its stream, which each take a new `key`
    item_key: u64,
    /// this item's own answers were asked for
    item_asked: bool,
    /// the last scrub step, to speed up held arrows
    scrub_step: Option<(Instant, f64)>,
    segments: Vec<Segment>,
    /// the episode after this one, once the server said
    next_card: Option<Card>,
    /// the episode before this one, once known
    prev_card: Option<Card>,
    /// the "Up next" countdown, once the episode ended
    up_next_until: Option<Instant>,
    /// from Settings: preview thumbnails, skipping intros by itself, counting down to the next episode, mpv
    /// fullscreen
    previews: bool,
    auto_skip: bool,
    auto_next: bool,
    fullscreen: bool,
    /// segments skipped by themselves already (by their end), so seeking back into one doesn't skip it again
    skipped: Vec<f64>,
}

const CONTROLS_FOR: Duration = Duration::from_secs(5);
const REPORT_EVERY: Duration = Duration::from_secs(10);

impl PlayerPage {
    pub fn new(queue: Vec<Card>, at: usize) -> PlayerPage {
        PlayerPage {
            queue,
            at,
            key: next_key(),
            stream: None,
            engine: None,
            seeking: None,
            window_used: false,
            error: None,
            subtitle: None,
            cues: None,
            ass: None,
            ass_scale: 1.0,
            ass_fresh: false,
            ass_lift: 0.0,
            start_at: None,
            controls_until: Instant::now() + CONTROLS_FOR,
            zone: Zone::Controls(1),
            menu: None,
            reported: None,
            last: kipper_player::Status { state: PlayState::Loading, position: Duration::ZERO, seeks_done: 0 },
            done: false,
            audio: None,
            server_side: false,
            quality: 0,
            seek_retry: None,
            started: false,
            remux: false,
            next_asked: None,
            item_key: next_key(),
            item_asked: false,
            scrub_step: None,
            segments: Vec::new(),
            next_card: None,
            prev_card: None,
            up_next_until: None,
            previews: true,
            auto_skip: false,
            auto_next: true,
            fullscreen: true,
            skipped: Vec::new(),
        }
    }

    fn card(&self) -> &Card {
        &self.queue[self.at.min(self.queue.len() - 1)]
    }

    fn ask(&mut self, worker: &super::worker::Worker, start: Option<f64>) {
        self.key = next_key();
        let options = kipper_jf::playback::StreamOptions { audio: self.audio, start, server_side: self.server_side, max_bitrate: QUALITIES[self.quality].1, remux: self.remux };
        worker.send(Command::Stream { key: self.key, item_id: self.card().id.clone(), options });
    }

    fn transcoded(&self) -> bool {
        self.stream.as_ref().is_some_and(|s| s.method == PlayMethod::Transcode)
    }

    /// The row, left to right: the title's own (favourite, watched) on the left, playing in the middle, the
    /// settings on the right.
    fn buttons(&self) -> Vec<Button> {
        let mut out = vec![Button::Favourite];
        if self.card().kind != Kind::Song {
            out.push(Button::Watched);
        }
        if self.prev_card.is_some() {
            out.push(Button::PrevEpisode);
        }
        out.extend([Button::Back, Button::PlayPause, Button::Forward]);
        if self.next_card.is_some() {
            out.push(Button::NextEpisode);
        }
        let stream = self.stream.as_ref();
        if stream.is_some_and(|s| !s.subtitles.is_empty()) {
            out.extend([Button::Subtitles, Button::SubtitleStyle]);
        }
        if stream.is_some_and(|s| s.audio.len() > 1) {
            out.push(Button::Audio);
        }
        out.push(Button::Quality);
        out
    }

    fn show_controls(&mut self) {
        self.controls_until = Instant::now() + CONTROLS_FOR;
        if self.zone == Zone::Hidden {
            let play = self.buttons().iter().position(|b| *b == Button::PlayPause).unwrap_or(0);
            self.zone = Zone::Controls(play);
        }
    }

    fn report(&mut self, worker: &super::worker::Worker, phase: Phase) {
        if let Some(stream) = &self.stream {
            let paused = self.last.state == PlayState::Paused;
            worker.send(Command::Report { stream: Box::new(stream.clone()), position: self.last.position.as_secs_f64(), paused, phase });
            self.reported = Some(Instant::now());
            match phase {
                Phase::Start => self.started = true,
                Phase::Stopped => self.started = false,
                Phase::Progress => {}
            }
        }
    }

    /// Stops what's playing (telling the server where it got to), and lets the video window go.
    fn stop(&mut self, env: &mut Env) {
        // a session the server heard start ends, whether or not the engine ever opened
        let played = self.engine.take().is_some();
        if played || self.started {
            self.report(env.worker, Phase::Stopped);
        }
        if played {
            env.state.watched += 1;
        }
        crate::platform::want_video_window(false);
    }

    /// Starts the stream again at `at`, as the server sends it now (another audio track, quality, or server-side
    /// after the TV refused a seek). The video window stays for the new one.
    fn restart(&mut self, at: Duration, worker: &super::worker::Worker) {
        eprintln!("player: restart at {:.1} s (server-side {}, audio {:?}, quality {})", at.as_secs_f64(), self.server_side, self.audio, QUALITIES[self.quality].0);
        if self.engine.take().is_some() || self.started {
            self.report(worker, Phase::Stopped);
        }
        self.stream = None;
        self.error = None;
        self.seek_retry = None;
        // remembered so the answer isn't taken for a fresh start (which would go to the resume point)
        self.start_at = Some(at);
        self.last.position = at;
        self.last.state = PlayState::Loading;
        self.seeking = Some(SeekWait { since: Instant::now(), to: at, done_before: None });
        self.ask(worker, Some(at.as_secs_f64()));
    }

    /// The server streams it from here on: a copy where the video can be copied, else converted.
    fn to_server(&mut self, copyable: bool) {
        if copyable {
            self.remux = true;
        } else {
            self.remux = false;
            self.server_side = true;
        }
    }

    /// Goes to `to`: a seek, or for a stream the server makes as it goes, that stream started again there.
    fn seek_to(&mut self, to: Duration, worker: &super::worker::Worker) {
        let to = Duration::from_secs_f64(to.as_secs_f64().clamp(0.0, (self.duration() - 1.0).max(0.0)));
        // a file the TV won't seek in (refused already, or AV1/VP9): the server streams it from there straight away
        if !self.transcoded() && self.stream.as_ref().is_some_and(seeks_on_server) {
            eprintln!("player: seek to {:.1} s: the TV won't seek in this file, so the server streams it from there", to.as_secs_f64());
            self.to_server(self.stream.as_ref().is_some_and(|s| s.copyable));
            self.restart(to, worker);
            return;
        }
        eprintln!("player: seek to {:.1} s ({})", to.as_secs_f64(), if self.transcoded() { "restarting the server's stream there" } else { "in the file" });
        if self.transcoded() {
            self.restart(to, worker);
        } else if let Some(engine) = &self.engine {
            engine.seek(to);
            self.seeking = Some(SeekWait { since: Instant::now(), to, done_before: Some(self.last.seeks_done) });
            self.seek_retry = Some((Instant::now(), to));
            self.last.position = to;
        }
    }

    /// Where to go on from, server-side, when the engine fails at `position`: only for a file the TV was playing
    /// itself, once (server-side is the last resort). A seek asked for in the last half a minute is where the
    /// person wanted to be.
    fn fallback_from(&self, position: Duration) -> Option<(Duration, Fallback)> {
        let stream = self.stream.as_ref()?;
        // the TV playing the file itself → the server copies it; the copy failing → the server converts it. A file
        // whose video can't be copied cleanly (AV1) goes straight to the server converting it
        let next = if !self.remux && !self.server_side && stream.method != PlayMethod::Transcode && !stream.copyable {
            Fallback::Convert
        } else if !self.remux && !self.server_side && stream.method != PlayMethod::Transcode {
            Fallback::Remux
        } else if self.remux && !self.server_side {
            Fallback::Convert
        } else {
            return None;
        };
        let at = match self.seek_retry {
            Some((at, to)) if at.elapsed() < SEEK_PROBATION => to,
            _ => position,
        };
        Some((at, next))
    }

    /// Opens the engine once the stream is known (and on the TV, once the video window has an id).
    fn start_engine(&mut self) {
        let Some(stream) = &self.stream else { return };
        if self.engine.is_some() || self.error.is_some() {
            return;
        }
        // a transcode begins where it was asked to: from its own start
        let from = if stream.method == PlayMethod::Transcode { Some(Duration::ZERO) } else { self.start_at };
        let from = from.unwrap_or_else(|| {
            // near the end counts as watched: from the start again
            let resume = stream.resume_secs;
            Duration::from_secs_f64(if resume > 0.0 && resume < stream.duration_secs * 0.95 { resume } else { 0.0 })
        });
        let window = if cfg!(webos) && stream.video {
            if self.window_used {
                self.window_used = false;
                crate::platform::renew_video_window();
                return; // the new one comes a frame or two later
            }
            crate::platform::want_video_window(true);
            match crate::platform::video_window() {
                Some(id) => Some(id),
                None => return, // asked for; it comes a frame or two later
            }
        } else {
            None
        };
        // a transcode carries no subtitles of its own: the chosen one goes beside it (for mpv)
        let subs: Vec<String> = match stream.method {
            PlayMethod::Transcode => self.subtitle.and_then(|i| stream.subtitles.get(i)).and_then(|s| s.url.clone()).into_iter().collect(),
            _ => Vec::new(),
        };
        let (url, video, offset) = (stream.url.clone(), stream.video, stream.offset_secs);
        let title = self.title();
        eprintln!("player: opening from {:.1} s ({}; window {:?})", from.as_secs_f64(), if self.transcoded() { "the server's stream" } else { "the file" }, window);
        match Engine::open(&url, &title, from, video, window.as_deref(), &subs, self.fullscreen) {
            Ok(engine) => {
                self.engine = Some(engine);
                self.window_used = video;
                // a start part-way into a direct play is a seek the TV may refuse too
                if from > Duration::from_secs(1) && !self.transcoded() {
                    self.seek_retry = Some((Instant::now(), from));
                }
            }
            Err(error) => {
                eprintln!("player: couldn't open: {error}");
                self.error = Some(Text::Plain(error));
            }
        }
        self.last.position = from + Duration::from_secs_f64(offset);
    }

    fn title(&self) -> String {
        let card = self.card();
        match &card.episode {
            Some(ep) if card.kind == Kind::Episode && !ep.name.is_empty() && ep.name != card.title => format!("{} · {}", card.title, ep.name),
            _ => card.title.clone(),
        }
    }

    fn subtitle_line(&self) -> String {
        let card = self.card();
        match (card.episode.as_ref().filter(|_| card.kind == Kind::Episode), &card.artist) {
            (Some(ep), _) => tr!("S{} · E{}", ep.season, ep.number),
            (None, Some(artist)) => artist.clone(),
            _ => card.year.map(|y| y.to_string()).unwrap_or_default(),
        }
    }

    /// Picks the subtitle track `index` (or none) and, on the TV, reads its cues.
    fn choose_subtitle(&mut self, index: Option<usize>, worker: &super::worker::Worker) {
        self.subtitle = index;
        self.cues = None;
        self.ass = None;
        let Some(stream) = &self.stream else { return };
        let Some(track) = index.and_then(|i| stream.subtitles.get(i)) else { return };
        if draws_subtitles()
            && let Some(url) = &track.url
        {
            // as ASS whatever it is: libass draws it as written, and the plain fallback reads ASS too
            worker.send(Command::Subtitle { key: self.key, url: as_ass(url), format: "ass".into(), fonts: stream.fonts.clone() });
        }
    }

    /// The segment on now worth a skip button, and what the button says.
    fn skippable(&self) -> Option<(&'static str, f64)> {
        let at = self.last.position.as_secs_f64();
        let segment = self.segments.iter().find(|s| at >= s.start_secs && at < s.end_secs - 1.0)?;
        let label = match segment.kind.as_str() {
            "Intro" => t("Skip intro"),
            "Recap" => t("Skip recap"),
            "Preview" => t("Skip preview"),
            "Outro" if self.next_card.is_some() => t("Next episode"),
            "Outro" => t("Skip credits"),
            _ => return None,
        };
        Some((label, segment.end_secs))
    }

    fn next(&mut self, env: &mut Env) {
        self.stop(env);
        if self.at + 1 < self.queue.len() {
            self.at += 1;
            self.load_current(env);
        } else {
            self.done = true;
        }
    }

    /// Starts the item at `at` afresh: nothing of the last one's stream, tracks or neighbours carries over (its
    /// audio track's number may not even exist in this file).
    fn load_current(&mut self, env: &mut Env) {
        self.stream = None;
        self.start_at = None;
        self.error = None;
        self.segments.clear();
        self.next_card = None;
        self.prev_card = None;
        self.up_next_until = None;
        self.seek_retry = None;
        self.next_asked = None;
        self.item_key = next_key();
        self.item_asked = false;
        self.seeking = None;
        self.cues = None;
        self.ass = None;
        self.subtitle = None;
        self.audio = None;
        self.server_side = false;
        self.remux = false;
        self.skipped.clear();
        self.ask(env.worker, None);
    }

    /// Goes back to the episode before this one (in this one's place in the queue).
    fn play_previous_episode(&mut self, env: &mut Env) {
        if let Some(card) = self.prev_card.take() {
            self.stop(env);
            self.queue.truncate(self.at);
            self.queue.push(card);
            self.load_current(env);
        }
    }

    /// Moves on to the episode after this one.
    fn play_next_episode(&mut self, env: &mut Env) {
        if let Some(card) = self.next_card.take() {
            self.queue.truncate(self.at + 1);
            self.queue.push(card);
            self.next(env);
        }
    }

    fn duration(&self) -> f64 {
        self.stream.as_ref().map_or(0.0, |s| s.duration_secs)
    }

    fn toggle_pause(&mut self) {
        if let Some(engine) = &self.engine {
            if self.last.state == PlayState::Paused {
                engine.resume();
            } else {
                engine.pause();
            }
        }
    }

    fn press(&mut self, button: Button, env: &mut Env) {
        let now = self.last.position.as_secs_f64();
        match button {
            Button::Favourite => {
                let at = self.at.min(self.queue.len() - 1);
                let card = &mut self.queue[at];
                card.favourite = !card.favourite;
                env.worker.send(Command::SetFavourite(card.id.clone(), card.favourite));
            }
            Button::Watched => {
                let at = self.at.min(self.queue.len() - 1);
                let card = &mut self.queue[at];
                card.watched = !card.watched;
                env.worker.send(Command::SetPlayed(card.id.clone(), card.watched));
                env.state.watched += 1;
            }
            Button::Back => self.seek_to(Duration::from_secs_f64((now - 10.0).max(0.0)), env.worker),
            Button::Forward => self.seek_to(Duration::from_secs_f64(now + 30.0), env.worker),
            Button::PlayPause => self.toggle_pause(),
            Button::NextEpisode => self.play_next_episode(env),
            Button::PrevEpisode => self.play_previous_episode(env),
            Button::Subtitles => self.menu = Some(Menu::Subtitles(self.subtitle.map_or(0, |i| i + 1))),
            Button::SubtitleStyle => self.menu = Some(Menu::SubtitleStyle(0)),
            Button::Audio => {
                let current = self.stream.as_ref().and_then(|s| s.audio.iter().position(|a| Some(a.index) == self.audio).or(s.audio.iter().position(|a| a.default)));
                self.menu = Some(Menu::Audio(current.unwrap_or(0)));
            }
            Button::Quality => self.menu = Some(Menu::Quality(self.quality)),
        }
    }

    /// The open menu's title and lines (the chosen one ticked).
    fn menu_lines(&self, menu: Menu, state: &State) -> (&'static str, Vec<(String, bool)>) {
        let Some(stream) = &self.stream else { return ("", Vec::new()) };
        match menu {
            Menu::Subtitles(_) => {
                let mut lines = vec![(t("Off").to_string(), self.subtitle.is_none())];
                lines.extend(stream.subtitles.iter().enumerate().map(|(i, s)| (s.title.clone(), self.subtitle == Some(i))));
                (t("Subtitles"), lines)
            }
            Menu::SubtitleStyle(_) => {
                let settings = &state.settings;
                let mut lines: Vec<(String, bool)> = super::settings::subtitle_sizes()
                    .into_iter()
                    .map(|(value, label)| (tr!("Size · {}", label), settings.subtitle_size == value))
                    .collect();
                lines.extend(
                    super::settings::subtitle_delays()
                        .into_iter()
                        .map(|(value, label)| (tr!("Timing · {}", label), settings.subtitle_delay_ms.to_string() == value)),
                );
                (t("Subtitle style"), lines)
            }
            Menu::Audio(_) => {
                let chosen = |i: usize, a: &kipper_jf::playback::AudioTrack| self.audio.map_or(a.default, |c| c == a.index) || (self.audio.is_none() && i == 0 && !stream.audio.iter().any(|a| a.default));
                (t("Audio"), stream.audio.iter().enumerate().map(|(i, a)| (a.title.clone(), chosen(i, a))).collect())
            }
            Menu::Quality(_) => {
                let lines = QUALITIES.iter().enumerate().map(|(i, (label, _))| (if i == 0 { t("Original").to_string() } else { label.to_string() }, self.quality == i)).collect();
                (t("Quality"), lines)
            }
        }
    }

    /// OK on line `i` of the open menu.
    fn choose(&mut self, menu: Menu, i: usize, env: &mut Env) -> Nav {
        self.menu = None;
        let Some(stream) = self.stream.clone() else { return Nav::Stay };
        let at = self.last.position;
        match menu {
            Menu::Subtitles(_) => {
                let index = i.checked_sub(1);
                self.choose_subtitle(index, env.worker);
                #[cfg(not(webos))]
                match &self.engine {
                    // mpv shows the file's own subtitles: it's told which, counting the file's subtitle tracks
                    Some(Engine::Mpv(mpv)) if stream.method != PlayMethod::Transcode => mpv.subtitle(index.map(|i| i + 1)),
                    // a transcode's subtitles go beside it: start again from here with the new one
                    Some(_) => self.restart(at, env.worker),
                    None => {}
                }
                let _ = (&stream, at);
            }
            Menu::SubtitleStyle(_) => {
                let sizes = super::settings::subtitle_sizes();
                let settings = &mut env.state.settings;
                match sizes.get(i) {
                    Some((value, _)) => settings.subtitle_size = value.clone(),
                    None => {
                        if let Some((value, _)) = super::settings::subtitle_delays().get(i - sizes.len()) {
                            settings.subtitle_delay_ms = value.parse().unwrap_or(0);
                        }
                    }
                }
                settings.save();
                #[cfg(not(webos))]
                if let Some(Engine::Mpv(mpv)) = &self.engine {
                    mpv.style(settings.subtitle_scale(), settings.subtitle_delay_ms);
                }
            }
            Menu::Audio(_) => {
                let Some(track) = stream.audio.get(i) else { return Nav::Stay };
                self.audio = Some(track.index);
                // mpv switches by itself; the TV gets the stream with that track from the server
                #[cfg(not(webos))]
                if let Some(Engine::Mpv(mpv)) = &self.engine
                    && stream.method != PlayMethod::Transcode
                {
                    mpv.audio(i + 1);
                    return Nav::Stay;
                }
                self.server_side = true;
                self.restart(at, env.worker);
            }
            Menu::Quality(_) => {
                if i != self.quality {
                    self.quality = i.min(QUALITIES.len() - 1);
                    self.restart(at, env.worker);
                }
            }
        }
        Nav::Stay
    }
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

fn button_icon(button: Button, paused: bool) -> Icon {
    match button {
        Button::Favourite => Icon::Heart,
        Button::Watched => Icon::Check,
        Button::Back => Icon::Rewind,
        Button::PlayPause if paused => Icon::Play,
        Button::PlayPause => Icon::Pause,
        Button::Forward => Icon::Skip,
        Button::NextEpisode => Icon::NextEpisode,
        Button::PrevEpisode => Icon::PrevEpisode,
        Button::Subtitles => Icon::Bubble,
        Button::SubtitleStyle => Icon::TextSize,
        Button::Audio => Icon::Speaker,
        Button::Quality => Icon::Gear,
    }
}

impl Page for PlayerPage {
    fn shown(&mut self, env: &mut Env) {
        let s = &env.state.settings;
        (self.previews, self.auto_skip, self.auto_next, self.fullscreen) = (s.previews, s.auto_skip, s.auto_next, s.mpv_fullscreen);
        if self.stream.is_none() {
            // the default quality from Settings
            let cap = match s.video_quality.as_str() {
                "20" => 1,
                "10" => 2,
                "4" => 3,
                "1.5" => 4,
                _ => 0,
            };
            self.quality = cap;
            self.ask(env.worker, None);
        }
    }

    fn is_player(&self) -> bool {
        true
    }

    fn transparent(&self) -> bool {
        cfg!(webos) && self.engine.is_some() && self.stream.as_ref().is_some_and(|s| s.video) && self.error.is_none()
    }

    fn finished(&self) -> bool {
        self.done
    }

    fn closing(&mut self, env: &mut Env) {
        self.stop(env);
    }

    fn event(&mut self, event: &Event, env: &mut Env) {
        match event {
            Event::Stream { key, stream } if *key == self.key => match stream {
                Ok(stream) => {
                    eprintln!(
                        "player: stream for {}: {:?}, {} s long, resume at {:.0} s, starts {:.1} s in, wanted from {:?}, server-side {}",
                        stream.item_id, stream.method, stream.duration_secs as u32, stream.resume_secs, stream.offset_secs, self.start_at, self.server_side
                    );
                    // resuming a file the TV has refused to resume or seek in: the server copies it from there
                    let resume = self.start_at.map(|d| d.as_secs_f64()).unwrap_or(
                        if stream.resume_secs > 0.0 && stream.resume_secs < stream.duration_secs * 0.95 { stream.resume_secs } else { 0.0 },
                    );
                    if stream.method != PlayMethod::Transcode && !self.remux && !self.server_side && resume > 1.0 && seeks_on_server(stream) {
                        eprintln!("player: the TV won't resume this file: the server streams it from {resume:.1} s");
                        self.to_server(stream.copyable);
                        self.ask(env.worker, Some(resume));
                        return;
                    }
                    // a transcode starts where it's wanted rather than seeking there: ask again from that time
                    let wanted = self.start_at.map(|d| d.as_secs_f64()).unwrap_or(if stream.resume_secs < stream.duration_secs * 0.95 { stream.resume_secs } else { 0.0 });
                    if stream.method == PlayMethod::Transcode && stream.offset_secs == 0.0 && wanted > 1.0 {
                        self.ask(env.worker, Some(wanted));
                        return;
                    }
                    if !self.item_asked {
                        self.item_asked = true;
                        env.worker.send(Command::Segments { key: self.item_key, item_id: stream.item_id.clone() });
                        if let (Kind::Episode, Some(series)) = (self.card().kind, self.card().series_id.clone()) {
                            env.worker.send(Command::NextEpisode { key: self.item_key, series_id: series, item_id: stream.item_id.clone() });
                            self.next_asked = Some(Instant::now());
                        }
                    }
                    let had = self.stream.is_some() || self.subtitle.is_some();
                    self.stream = Some((**stream).clone());
                    // default subtitles (forced, else the one marked default), or the one already chosen
                    let pick = if had || self.start_at.is_some() {
                        self.subtitle
                    } else {
                        // the track the user's Jellyfin preferences pick, else forced, else marked default
                        stream.default_subtitle.unwrap_or_else(|| {
                            stream.subtitles.iter().position(|s| s.forced).or_else(|| stream.subtitles.iter().position(|s| s.default))
                        })
                    };
                    self.choose_subtitle(pick, env.worker);
                    self.start_engine();
                    self.report(env.worker, Phase::Start);
                }
                Err(message) => {
                    eprintln!("player: no stream: {message}");
                    self.error = Some(message.clone());
                }
            },
            Event::Subtitle { key, track, raw, fonts } if *key == self.key => {
                self.cues = track.clone();
                self.ass = None;
                if let Some(raw) = raw.as_ref().filter(|_| kipper_player::ass::available()) {
                    // the file's fonts, then Inter (the app's own), then a CJK font for anything else
                    let mut all: Vec<(String, Vec<u8>)> = fonts.as_ref().clone();
                    all.push(("Inter-Regular.ttf".into(), include_bytes!("../../../../assets/fonts/Inter-Regular.ttf").to_vec()));
                    all.push(("Inter-SemiBold.ttf".into(), include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf").to_vec()));
                    match kipper_player::ass::Ass::new(raw, SUBTITLE_W, SUBTITLE_H, &all, default_font(), !cfg!(webos)) {
                        Ok(ass) => {
                            self.ass = Some(ass);
                            self.ass_scale = 0.0;
                            self.ass_lift = -1.0;
                            self.ass_fresh = true;
                        }
                        Err(error) => eprintln!("subtitles: {error:#}; drawn plainly"),
                    }
                }
            }
            Event::Segments { key, segments } if *key == self.item_key => {
                eprintln!("player: {} skippable part(s): {:?}", segments.len(), segments.iter().map(|s| s.kind.as_str()).collect::<Vec<_>>());
                self.segments = segments.clone();
            }
            Event::NextEpisode { key, card, previous } if *key == self.item_key => {
                self.next_card = card.as_deref().cloned();
                self.prev_card = previous.as_deref().cloned();
                self.next_asked = None;
            }
            _ => {}
        }
    }

    fn hover(&mut self, spot: Spot) {
        self.controls_until = Instant::now() + CONTROLS_FOR;
        match (spot.area, self.menu) {
            (MENU_AREA, Some(menu)) => {
                self.menu = Some(match menu {
                    Menu::Subtitles(_) => Menu::Subtitles(spot.index),
                    Menu::SubtitleStyle(_) => Menu::SubtitleStyle(spot.index),
                    Menu::Audio(_) => Menu::Audio(spot.index),
                    Menu::Quality(_) => Menu::Quality(spot.index),
                })
            }
            (BUTTON_AREA, None) => self.zone = Zone::Controls(spot.index),
            _ => {}
        }
    }

    fn click(&mut self, spot: Spot, at: (f32, f32), env: &mut Env) -> Option<Nav> {
        self.controls_until = Instant::now() + CONTROLS_FOR;
        if spot.area == PLAYHEAD_AREA && self.menu.is_none() {
            let fraction = ((at.0 - BAR_X) / BAR_W).clamp(0.0, 1.0) as f64;
            self.seek_to(Duration::from_secs_f64(fraction * self.duration()), env.worker);
            return Some(Nav::Stay);
        }
        None
    }

    fn key(&mut self, key: Key, env: &mut Env) -> Nav {
        if self.up_next_until.is_some() {
            match key {
                Key::Ok => self.play_next_episode(env),
                Key::Back => self.done = true,
                _ => {}
            }
            return Nav::Stay;
        }
        if self.error.is_some() {
            if matches!(key, Key::Ok | Key::Back) {
                self.stop(env);
                return Nav::Back;
            }
            return Nav::Stay;
        }
        self.controls_until = Instant::now() + CONTROLS_FOR;
        if let Some(menu) = self.menu {
            let (_, lines) = self.menu_lines(menu, env.state);
            let count = lines.len().max(1);
            let at = match menu {
                Menu::Subtitles(i) | Menu::SubtitleStyle(i) | Menu::Audio(i) | Menu::Quality(i) => i,
            };
            let moved = match key {
                Key::Up => Some(at.saturating_sub(1)),
                Key::Down => Some((at + 1).min(count - 1)),
                _ => None,
            };
            if let Some(i) = moved {
                self.menu = Some(match menu {
                    Menu::Subtitles(_) => Menu::Subtitles(i),
                    Menu::SubtitleStyle(_) => Menu::SubtitleStyle(i),
                    Menu::Audio(_) => Menu::Audio(i),
                    Menu::Quality(_) => Menu::Quality(i),
                });
            }
            match key {
                Key::Back | Key::Left => self.menu = None,
                Key::Ok => return self.choose(menu, at, env),
                _ => {}
            }
            return Nav::Stay;
        }
        let buttons = self.buttons();
        match (self.zone, key) {
            (_, Key::Back) if self.zone != Zone::Hidden => self.zone = Zone::Hidden,
            (_, Key::Back) => {
                self.stop(env);
                return Nav::Back;
            }
            // nothing shown: OK takes a skip button or brings the controls, the arrows skip straight away
            (Zone::Hidden, Key::Ok) => match self.skippable() {
                Some((label, _)) if label == t("Next episode") => self.play_next_episode(env),
                Some((_, end)) => self.seek_to(Duration::from_secs_f64(end), env.worker),
                None => self.show_controls(),
            },
            (Zone::Hidden, Key::Left) => self.press(Button::Back, env),
            (Zone::Hidden, Key::Right) => self.press(Button::Forward, env),
            (Zone::Hidden, _) => self.show_controls(),
            (Zone::Controls(i), Key::Left) => self.zone = Zone::Controls(i.saturating_sub(1)),
            (Zone::Controls(i), Key::Right) => self.zone = Zone::Controls((i + 1).min(buttons.len() - 1)),
            (Zone::Controls(i), Key::Ok) => {
                if let Some(button) = buttons.get(i) {
                    self.press(*button, env);
                }
            }
            (Zone::Controls(_), Key::Up) => self.zone = Zone::Scrub { to: self.last.position.as_secs_f64() },
            (Zone::Controls(_), Key::Down) => self.zone = Zone::Hidden,
            // on the playhead: the arrows choose where (held, they speed up), OK goes there
            (Zone::Scrub { to }, Key::Left | Key::Right) => {
                let step = match self.scrub_step {
                    Some((at, step)) if at.elapsed() < Duration::from_millis(450) => (step * 1.5).min(120.0),
                    _ => 10.0,
                };
                self.scrub_step = Some((Instant::now(), step));
                let to = if key == Key::Left { to - step } else { to + step };
                self.zone = Zone::Scrub { to: to.clamp(0.0, (self.duration() - 1.0).max(0.0)) };
            }
            (Zone::Scrub { to }, Key::Ok) => {
                self.seek_to(Duration::from_secs_f64(to), env.worker);
                self.zone = Zone::Controls(buttons.iter().position(|b| *b == Button::PlayPause).unwrap_or(0));
            }
            (Zone::Scrub { .. }, Key::Down) => self.zone = Zone::Controls(buttons.iter().position(|b| *b == Button::PlayPause).unwrap_or(0)),
            _ => {}
        }
        Nav::Stay
    }

    fn draw(&mut self, ui: &mut Ui, state: &State, _focused: bool) {
        // the engine starts here too: on the TV it waits for the video window
        self.start_engine();
        let was = self.last.state.clone();
        if let Some(engine) = self.engine.as_mut() {
            let mut status = engine.status();
            status.position += Duration::from_secs_f64(self.stream.as_ref().map_or(0.0, |s| s.offset_secs));
            if status.state != self.last.state {
                eprintln!("player: {:?} → {:?} at {:.1} s", self.last.state, status.state, status.position.as_secs_f64());
            }
            if let (PlayState::Failed(message), None) = (&status.state, &self.error) {
                let message = message.clone();
                match self.fallback_from(status.position) {
                    Some((at, next)) => {
                        // the TV gave up on it (a refused seek or resume, or a part it can't decode): the server
                        // streams it from there instead, copying first, converting only if that fails too
                        // the TV playing the file itself refused: it's remembered, so its next resume goes to the server at once
                        if let Some(stream) = &self.stream
                            && !self.remux
                            && !self.server_side
                        {
                            remember_wont_seek(&stream.item_id);
                        }
                        eprintln!("player: the TV couldn't go on ({message}); next: the server {} it from {:.1} s", if next == Fallback::Remux { "copies" } else { "converts" }, at.as_secs_f64());
                        match next {
                            Fallback::Remux => self.remux = true,
                            Fallback::Convert => {
                                self.remux = false;
                                self.server_side = true;
                            }
                        }
                        self.restart(at, ui.worker);
                        return;
                    }
                    None => {
                        eprintln!("player: giving up ({message}): remux {}, server-side {}, transcoded {}", self.remux, self.server_side, self.transcoded());
                        self.error = Some(Text::Plain(message));
                    }
                }
            }
            if self.seek_retry.is_some_and(|(at, _)| at.elapsed() >= SEEK_PROBATION) {
                self.seek_retry = None;
            }
            self.last = status;
            if self.seeking.as_ref().is_some_and(|wait| wait.landed(&self.last)) {
                self.seeking = None;
            }
        }
        let video = self.stream.as_ref().is_some_and(|s| s.video);
        if !video || self.error.is_some() || !cfg!(webos) || self.engine.is_none() {
            // the art behind: while loading, on an error, or on the desktop (mpv has its own window)
            let card = self.card().clone();
            ui.gfx.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, BG);
            ui.picture_blurred(card.backdrop.as_deref().or(card.poster.as_deref()), card.blur.as_deref(), Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, 0.35, 1280);
            ui.gfx.gradient(Rect::new(0.0, 0.0, 1920.0, 1080.0), Color(0.0, 0.0, 0.0, 0.2), Color(0.0, 0.0, 0.0, 0.85), true);
        }
        if let Some(message) = &self.error {
            ui.text_centered(Font::SemiBold, 34.0, 960.0, 500.0, &message.get(), TEXT);
            ui.text_centered(Font::Regular, 24.0, 960.0, 560.0, t("Press OK or Back to go back."), MUTED);
            return;
        }
        // the controls' shading goes under the subtitles, so they stay bright with the controls up
        let will_show = self.zone != Zone::Hidden || self.menu.is_some() || self.last.state != PlayState::Playing || !video;
        if will_show {
            ui.gfx.gradient(Rect::new(0.0, 0.0, 1920.0, 220.0), Color(0.0, 0.0, 0.0, 0.7), Color(0.0, 0.0, 0.0, 0.0), true);
            ui.gfx.gradient(Rect::new(0.0, 640.0, 1920.0, 440.0), Color(0.0, 0.0, 0.0, 0.0), Color(0.0, 0.0, 0.0, 0.85), true);
        }
        // subtitles (the TV draws them; mpv draws its own), at the size and timing chosen: by libass when it's here
        let delay = state.settings.subtitle_delay_ms as i64;
        if let Some(ass) = self.ass.as_mut() {
            let scale = state.settings.subtitle_scale() as f64;
            if scale != self.ass_scale {
                ass.set_scale(scale);
                self.ass_scale = scale;
            }
            let lift = if will_show { 22.0 } else { 0.0 };
            if lift != self.ass_lift {
                ass.set_line_position(lift);
                self.ass_lift = lift;
            }
            let fresh = std::mem::take(&mut self.ass_fresh);
            if let Some(layer) = ui.images.subtitle_layer(ui.gfx, fresh) {
                let ms = self.last.position.as_millis() as i64 - delay;
                if let Some(region) = ass.render(ms) {
                    ui.gfx.upload_rows(&layer, region.y, region.height, crate::gfx::PixelFormat::Rgba, &region.pixels);
                }
                ui.gfx.image(&layer, Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, 1.0);
            }
        } else if let Some(cues) = &self.cues {
            let scale = state.settings.subtitle_scale();
            let size = 46.0 * scale;
            let at = self.last.position.saturating_sub(Duration::from_millis(delay.max(0) as u64)) + Duration::from_millis((-delay).max(0) as u64);
            let mut bottom = if self.zone == Zone::Hidden { 1000.0 } else { 760.0 };
            let mut top = 60.0;
            for cue in cues.at(at) {
                for line in cue.text.lines().rev().filter(|l| !l.trim().is_empty()) {
                    let y = if cue.top { top } else { bottom - size - 6.0 };
                    let w = ui.gfx.measure(Font::SemiBold, size, line);
                    let x = 960.0 - w / 2.0;
                    for (dx, dy) in [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0), (2.0, 2.0)] {
                        ui.gfx.text(Font::SemiBold, size, x + dx, y + dy, line, Color(0.0, 0.0, 0.0, 0.85), None);
                    }
                    ui.gfx.text(Font::SemiBold, size, x, y, line, TEXT, None);
                    if cue.top { top += size + 10.0 } else { bottom -= size + 10.0 }
                }
            }
        }
        // a seek on its way: a spinner in the middle (not for the first moments: most seeks land before it'd show)
        if let Some(wait) = &self.seeking
            && wait.since.elapsed() >= SPINNER_AFTER
            && self.error.is_none()
        {
            spinner(ui, 960.0, 540.0);
        }
        let state_now = self.last.state.clone();
        // the server hears where it's got to
        let due = self.reported.is_some_and(|at| at.elapsed() >= REPORT_EVERY) || (was != state_now && matches!(state_now, PlayState::Paused | PlayState::Playing));
        if due && let Some(stream) = &self.stream {
            self.reported = Some(Instant::now());
            ui.worker.send(Command::Report {
                stream: Box::new(stream.clone()),
                position: self.last.position.as_secs_f64(),
                paused: state_now == PlayState::Paused,
                phase: Phase::Progress,
            });
        }
        // the controls hide by themselves while it plays
        if self.zone != Zone::Hidden && self.menu.is_none() && state_now == PlayState::Playing && Instant::now() >= self.controls_until && video {
            self.zone = Zone::Hidden;
        }
        let show = self.zone != Zone::Hidden || self.menu.is_some() || state_now != PlayState::Playing || !video;
        if show {
            self.draw_controls(ui, &state_now);
        } else if Instant::now() < self.controls_until {
            // a skip with the controls hidden: just the playhead, thin, for a moment
            let (pos, dur) = (self.last.position.as_secs_f64(), self.duration());
            if dur > 0.0 {
                ui.gfx.rect(Rect::new(0.0, 1074.0, 1920.0, 6.0), 0.0, Color(1.0, 1.0, 1.0, 0.2));
                ui.gfx.rect(Rect::new(0.0, 1074.0, 1920.0 * (pos / dur).clamp(0.0, 1.0) as f32, 6.0), 0.0, ACCENT);
            }
        }
        // intros and recaps skipped by themselves, when Settings says so (once each)
        if self.auto_skip
            && self.last.state == PlayState::Playing
            && let Some((label, end)) = self.skippable()
            && [t("Skip intro"), t("Skip recap"), t("Skip preview")].contains(&label)
            && !self.skipped.contains(&end)
        {
            self.skipped.push(end);
            self.seek_to(Duration::from_secs_f64(end), ui.worker);
        }
        // the skip button, while an intro, recap or the credits are on
        if self.up_next_until.is_none()
            && let Some((label, _)) = self.skippable()
        {
            let w = ui.gfx.measure(Font::SemiBold, 28.0, label) + 64.0;
            let y = if show { 640.0 } else { 900.0 };
            let r = Rect::new(1920.0 - PAD - w, y, w, 64.0);
            ui.gfx.rect(r, 32.0, TEXT);
            ui.gfx.text(Font::SemiBold, 28.0, r.x + 32.0, r.y + 16.0, label, BG, None);
        }
        if let (Some(until), Some(next)) = (self.up_next_until, &self.next_card) {
            let left = until.saturating_duration_since(Instant::now()).as_secs() + 1;
            let hint = if self.auto_next { tr!("Starting in {} s · OK to play now · Back to stop", left) } else { t("OK to play · Back to stop").to_string() };
            let panel = Rect::new(1920.0 - PAD - 720.0, 620.0, 720.0, 300.0);
            ui.gfx.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, Color(0.0, 0.0, 0.0, 0.55));
            ui.gfx.rect(panel, RADIUS, Color(0.08, 0.08, 0.1, 0.94));
            ui.picture(next.image.as_deref(), Rect::new(panel.x + 24.0, panel.y + 24.0, 300.0, 169.0), 10.0, 1.0, 420);
            ui.gfx.text(Font::SemiBold, 22.0, panel.x + 348.0, panel.y + 28.0, t("UP NEXT"), ACCENT, None);
            let name = next.episode.as_ref().map_or(next.title.clone(), |ep| tr!("S{} · E{}", ep.season, ep.number) + " · " + &ep.name);
            ui.gfx.text(Font::Bold, 28.0, panel.x + 348.0, panel.y + 64.0, &name, TEXT, Some(350.0));
            ui.gfx.text(Font::Regular, 24.0, panel.x + 24.0, panel.y + 220.0, &hint, MUTED, Some(672.0));
        }
        if let Some(menu) = self.menu {
            let (title, lines) = self.menu_lines(menu, state);
            let focus = match menu {
                Menu::Subtitles(i) | Menu::SubtitleStyle(i) | Menu::Audio(i) | Menu::Quality(i) => i,
            };
            let shown = lines.len().min(10);
            let h = 76.0 + shown as f32 * 56.0;
            let panel = Rect::new(1920.0 - PAD - 620.0, BAR_Y - 40.0 - h, 620.0, h);
            ui.gfx.rect(panel, RADIUS, Color(0.08, 0.08, 0.1, 0.96));
            ui.gfx.text(Font::Bold, 28.0, panel.x + 28.0, panel.y + 20.0, title, TEXT, None);
            let first = focus.saturating_sub(9);
            for (row, (label, chosen)) in lines.iter().enumerate().skip(first).take(10) {
                let y = panel.y + 66.0 + (row - first) as f32 * 56.0;
                let r = Rect::new(panel.x + 12.0, y - 6.0, panel.w - 24.0, 50.0);
                ui.hit(r, Spot::new(MENU_AREA, 0, row));
                if row == focus {
                    ui.gfx.rect(r, 12.0, TEXT);
                }
                let ink = if row == focus { BG } else { TEXT };
                ui.gfx.text(Font::Regular, 26.0, panel.x + 28.0, y + 4.0, label, ink, Some(panel.w - 110.0));
                if *chosen {
                    ui.gfx.icon(Icon::Check, panel.x + panel.w - 64.0, y + 6.0, 26.0, if row == focus { BG } else { ACCENT });
                }
            }
        }
    }

    fn tick(&mut self, env: &mut Env) {
        // ended with the next episode still being asked for: it waits a little for the answer
        let next_coming = self.next_card.is_none() && self.next_asked.is_some_and(|at| at.elapsed() < NEXT_WAIT);
        if self.last.state == PlayState::Ended && self.engine.is_some() && !next_coming {
            if self.next_card.is_some() {
                self.stop(env);
                // without the countdown it waits (a day stands for "until OK")
                let wait = if self.auto_next { 10 } else { 86_400 };
                self.up_next_until = Some(Instant::now() + Duration::from_secs(wait));
            } else if self.at + 1 < self.queue.len() {
                self.next(env);
            } else {
                self.stop(env);
                self.done = true;
            }
        }
        if self.up_next_until.is_some_and(|until| Instant::now() >= until) {
            self.play_next_episode(env);
        }
    }
}

impl PlayerPage {
    fn draw_controls(&mut self, ui: &mut Ui, state_now: &PlayState) {
        // what's playing, top left
        ui.gfx.text(Font::Bold, 40.0, PAD, 56.0, &self.title(), TEXT, Some(1400.0));
        ui.gfx.text(Font::Regular, 26.0, PAD, 110.0, &self.subtitle_line(), MUTED, None);
        if let Some(stream) = &self.stream {
            let method = match stream.method {
                PlayMethod::DirectPlay => t("Direct play"),
                PlayMethod::DirectStream => t("Direct stream"),
                PlayMethod::Transcode => t("Transcoded"),
            };
            let w = ui.gfx.measure(Font::SemiBold, 18.0, method) + 28.0;
            let r = Rect::new(1920.0 - PAD - w, 60.0, w, 34.0);
            ui.gfx.rect(r, 17.0, Color(1.0, 1.0, 1.0, 0.14));
            ui.gfx.text(Font::SemiBold, 18.0, r.x + 14.0, r.y + 6.0, method, TEXT, None);
        }
        // the playhead
        let (pos, dur) = (self.last.position.as_secs_f64(), self.duration());
        let bar = Rect::new(BAR_X, BAR_Y, BAR_W, 8.0);
        ui.hit(Rect::new(bar.x, bar.y - 20.0, bar.w, 48.0), Spot::new(PLAYHEAD_AREA, 0, 0));
        ui.gfx.rect(bar, 4.0, Color(1.0, 1.0, 1.0, 0.25));
        let frac = |secs: f64| if dur > 0.0 { (secs / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        ui.gfx.rect(Rect::new(bar.x, bar.y, bar.w * frac(pos), bar.h), 4.0, ACCENT);
        // where the segments are, marked on the bar
        for segment in &self.segments {
            let r = Rect::new(bar.x + bar.w * frac(segment.start_secs), bar.y + 10.0, (bar.w * (frac(segment.end_secs) - frac(segment.start_secs))).max(4.0), 4.0);
            ui.gfx.rect(r, 2.0, Color(1.0, 1.0, 1.0, 0.35));
        }
        let scrubbing = if let Zone::Scrub { to } = self.zone { Some(to) } else { None };
        let knob_x = bar.x + bar.w * frac(pos);
        let knob = if scrubbing.is_some() { 14.0 } else { 11.0 };
        ui.gfx.rect(Rect::new(knob_x - knob, bar.y + 4.0 - knob, knob * 2.0, knob * 2.0), knob, TEXT);
        if let Some(to) = scrubbing {
            // where OK would go: a ring on the bar and the time above it
            let x = bar.x + bar.w * frac(to);
            ui.gfx.rect(Rect::new(x - 18.0, bar.y + 4.0 - 18.0, 36.0, 36.0), 18.0, TEXT);
            ui.gfx.rect(Rect::new(x - 13.0, bar.y + 4.0 - 13.0, 26.0, 26.0), 13.0, ACCENT);
            let label = clock(to);
            let w = ui.gfx.measure(Font::SemiBold, 26.0, &label) + 32.0;
            let r = Rect::new((x - w / 2.0).clamp(PAD, 1920.0 - PAD - w), bar.y - 74.0, w, 48.0);
            // the frame there, from the server's trickplay sheets
            if let Some((url, uv)) = self.stream.as_ref().and_then(|s| s.trickplay.as_ref()).filter(|_| self.previews).and_then(|t| t.at(to)) {
                let ratio = self.stream.as_ref().and_then(|s| s.trickplay.as_ref()).map_or(0.5625, |t| t.height as f32 / t.width.max(1) as f32);
                let (tw, th) = (360.0, 360.0 * ratio);
                let frame = Rect::new((x - tw / 2.0).clamp(PAD, 1920.0 - PAD - tw), r.y - th - 14.0, tw, th);
                ui.gfx.rect(frame.inset(-4.0), 14.0, TEXT);
                match ui.images.get(ui.worker, &url, 3200) {
                    Some(sheet) => ui.gfx.image_part(&sheet, frame, uv, 10.0, 1.0),
                    None => ui.gfx.rect(frame, 10.0, Color(0.1, 0.1, 0.12, 1.0)),
                }
            }
            ui.gfx.rect(r, 24.0, TEXT);
            ui.gfx.text(Font::SemiBold, 26.0, r.x + 16.0, r.y + 10.0, &label, BG, None);
        }
        ui.gfx.text(Font::Regular, 24.0, bar.x, bar.y + 24.0, &clock(pos), MUTED, None);
        let left = format!("-{}", clock((dur - pos).max(0.0)));
        let lw = ui.gfx.measure(Font::Regular, 24.0, &left);
        ui.gfx.text(Font::Regular, 24.0, bar.x + bar.w - lw, bar.y + 24.0, &left, MUTED, None);
        let status = match state_now {
            PlayState::Loading => t("Loading…"),
            PlayState::Paused => t("Paused"),
            _ => "",
        };
        if !status.is_empty() {
            ui.text_centered(Font::SemiBold, 26.0, 960.0, bar.y + 22.0, status, TEXT);
        }
        // the control row: the title's own on the left, playing in the middle, settings on the right
        let buttons = self.buttons();
        let paused = *state_now == PlayState::Paused;
        let card = self.card().clone();
        let size = |b: Button| match b {
            Button::PlayPause => 96.0,
            Button::Back | Button::Forward => 76.0,
            _ => 64.0,
        };
        let group = |b: Button| match b {
            Button::Favourite | Button::Watched => 0,
            Button::PrevEpisode | Button::Back | Button::PlayPause | Button::Forward | Button::NextEpisode => 1,
            _ => 2,
        };
        let gap = 20.0;
        let width = |g: usize| -> f32 {
            let sizes: Vec<f32> = buttons.iter().filter(|b| group(**b) == g).map(|b| size(*b)).collect();
            sizes.iter().sum::<f32>() + gap * sizes.len().saturating_sub(1) as f32
        };
        let starts = [PAD, 960.0 - width(1) / 2.0, 1920.0 - PAD - width(2)];
        let mut xs = starts;
        let mid = 1010.0;
        for (index, button) in buttons.iter().enumerate() {
            let g = group(*button);
            let d = size(*button);
            let x = xs[g];
            xs[g] += d + gap;
            let focused = self.menu.is_none() && self.zone == Zone::Controls(index);
            let on = match button {
                Button::Favourite => card.favourite,
                Button::Watched => card.watched,
                _ => false,
            };
            let r = Rect::new(x, mid - d / 2.0, d, d);
            let r = if focused { r.scaled(1.1) } else { r };
            let (fill, ink) = if focused {
                (TEXT, BG)
            } else if *button == Button::PlayPause {
                (Color(1.0, 1.0, 1.0, 0.92), BG)
            } else {
                (Color(1.0, 1.0, 1.0, 0.14), if on { ACCENT } else { TEXT })
            };
            ui.gfx.rect(r, r.w / 2.0, fill);
            let icon = d * if *button == Button::PlayPause { 0.38 } else { 0.42 };
            ui.gfx.icon_centered(button_icon(*button, paused), x + d / 2.0, mid, icon, ink);
            ui.hit(Rect::new(x, mid - d / 2.0, d, d), Spot::new(BUTTON_AREA, 0, index));
        }
        if !cfg!(webos) && self.stream.as_ref().is_some_and(|s| s.video) {
            ui.text_centered(Font::Regular, 22.0, 960.0, 180.0, t("Playing in mpv. Back stops it."), MUTED);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::worker::Worker;

    fn stream(method: PlayMethod) -> Stream {
        Stream {
            copyable: true,
            trickplay: None,
            default_subtitle: None,
            fonts: Vec::new(),
            offset_secs: 0.0,
            item_id: "e1".into(),
            media_source_id: "m".into(),
            play_session_id: "p".into(),
            url: "http://x".into(),
            method,
            duration_secs: 1400.0,
            resume_secs: 0.0,
            subtitles: Vec::new(),
            audio: Vec::new(),
            video: true,
        }
    }

    #[test]
    fn the_skip_button_follows_the_segments() {
        let mut page = PlayerPage::new(vec![Card { id: "e1".into(), kind: Kind::Episode, ..Default::default() }], 0);
        page.segments = vec![
            Segment { kind: "Intro".into(), start_secs: 60.0, end_secs: 150.0 },
            Segment { kind: "Outro".into(), start_secs: 1320.0, end_secs: 1400.0 },
        ];
        page.last.position = Duration::from_secs(90);
        assert_eq!(page.skippable(), Some((t("Skip intro"), 150.0)));
        page.last.position = Duration::from_secs(200);
        assert_eq!(page.skippable(), None);
        page.last.position = Duration::from_secs(1330);
        assert_eq!(page.skippable().map(|s| s.0), Some(t("Skip credits")));
        page.next_card = Some(Card { id: "e2".into(), kind: Kind::Episode, ..Default::default() });
        assert_eq!(page.skippable().map(|s| s.0), Some(t("Next episode")));
    }

    #[test]
    fn seeking_a_transcode_starts_it_again_there() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut page = PlayerPage::new(vec![Card { id: "e1".into(), kind: Kind::Episode, ..Default::default() }], 0);
        page.stream = Some(stream(PlayMethod::Transcode));
        page.seek_to(Duration::from_secs(300), &worker);
        let mut sent = Vec::new();
        while let Ok(command) = commands.try_recv() {
            sent.push(command);
        }
        assert!(sent.iter().any(|c| matches!(c, Command::Stream { options, .. } if options.start.is_some_and(|s| (s - 300.0).abs() < 0.01))), "a new stream from 300 s");
        assert!(page.stream.is_none());
        assert_eq!(page.start_at, Some(Duration::from_secs(300)));
    }

    fn reports(commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>) -> Vec<Phase> {
        crate::app::testing::sent(commands)
            .into_iter()
            .filter_map(|c| match c {
                Command::Report { phase, .. } => Some(phase),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_stream_that_wont_play_still_ends_its_session() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        let mut page = PlayerPage::new(vec![Card { id: "f".into(), kind: Kind::Movie, ..Default::default() }], 0);
        page.shown(&mut env);
        let key = page.key;
        let mut bad = stream(PlayMethod::DirectPlay);
        bad.url = "http://x/fail".into();
        page.event(&Event::Stream { key, stream: Ok(Box::new(bad)) }, &mut env);
        assert!(page.error.is_some());
        let started = reports(&mut commands);
        page.key(Key::Back, &mut env);
        let stopped = reports(&mut commands);
        assert_eq!(started.iter().filter(|p| **p == Phase::Start).count(), stopped.iter().filter(|p| **p == Phase::Stopped).count(), "every start the server heard of is stopped: {started:?} then {stopped:?}");
    }

    #[test]
    fn a_restart_before_the_engine_opened_stops_the_session_it_started() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        let mut page = PlayerPage::new(vec![Card { id: "f".into(), kind: Kind::Movie, ..Default::default() }], 0);
        page.shown(&mut env);
        let key = page.key;
        let mut bad = stream(PlayMethod::DirectPlay);
        bad.url = "http://x/fail".into();
        page.event(&Event::Stream { key, stream: Ok(Box::new(bad)) }, &mut env);
        page.restart(Duration::from_secs(30), &worker);
        assert_eq!(reports(&mut commands), vec![Phase::Start, Phase::Stopped]);
    }

    /// The episode's own answers (skippable parts, its neighbours) belong to the episode, not to one stream of it:
    /// a restart while they're on their way (a seek in a server stream, the TV refusing a resume) mustn't lose them.
    #[test]
    fn a_restart_doesnt_lose_the_episodes_segments_or_neighbours() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        let episode = Card { id: "e1".into(), kind: Kind::Episode, series_id: Some("s".into()), ..Default::default() };
        let mut page = PlayerPage::new(vec![episode], 0);
        page.shown(&mut env);
        let key = page.key;
        page.event(&Event::Stream { key, stream: Ok(Box::new(stream(PlayMethod::Transcode))) }, &mut env);
        let (mut seg_key, mut next_key) = (None, None);
        for command in crate::app::testing::sent(&mut commands) {
            match command {
                Command::Segments { key, .. } => seg_key = Some(key),
                Command::NextEpisode { key, .. } => next_key = Some(key),
                _ => {}
            }
        }
        let (seg_key, next_key) = (seg_key.expect("segments asked"), next_key.expect("next episode asked"));
        page.event(&Event::Segments { key: seg_key, segments: vec![Segment { kind: "Intro".into(), start_secs: 60.0, end_secs: 150.0 }] }, &mut env);
        // a seek in the server's stream: it starts again, and the next episode's answer comes after
        page.seek_to(Duration::from_secs(300), &worker);
        let next = Card { id: "e2".into(), kind: Kind::Episode, series_id: Some("s".into()), ..Default::default() };
        page.event(&Event::NextEpisode { key: next_key, card: Some(Box::new(next)), previous: None }, &mut env);
        let key = page.key;
        page.event(&Event::Stream { key, stream: Ok(Box::new(Stream { offset_secs: 300.0, ..stream(PlayMethod::Transcode) })) }, &mut env);
        assert_eq!(page.next_card.as_ref().map(|c| c.id.as_str()), Some("e2"), "the next episode is still known after the restart");
        assert_eq!(page.segments.len(), 1, "the intro is still known");
        let again = crate::app::testing::sent(&mut commands).into_iter().filter(|c| matches!(c, Command::Segments { .. } | Command::NextEpisode { .. })).count();
        assert_eq!(again, 0, "asked once an episode");
    }

    /// A seek's spinner is for that stream: the next item doesn't start under it.
    #[test]
    fn the_next_item_doesnt_inherit_a_seek_spinner() {
        let (worker, _commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        let cards = vec![Card { id: "e1".into(), ..Default::default() }, Card { id: "e2".into(), ..Default::default() }];
        let mut page = PlayerPage::new(cards, 0);
        page.shown(&mut env);
        let key = page.key;
        page.event(&Event::Stream { key, stream: Ok(Box::new(stream(PlayMethod::Transcode))) }, &mut env);
        page.seek_to(Duration::from_secs(600), &worker);
        assert!(page.seeking.is_some());
        page.next(&mut env);
        assert!(page.seeking.is_none(), "the spinner went with the item it was for");
    }

    #[test]
    fn an_episode_that_ends_before_the_next_is_known_waits_for_it() {
        let (worker, _commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        let episode = Card { id: "e1".into(), kind: Kind::Episode, series_id: Some("s".into()), ..Default::default() };
        let mut page = PlayerPage::new(vec![episode], 0);
        page.shown(&mut env);
        let key = page.key;
        page.event(&Event::Stream { key, stream: Ok(Box::new(stream(PlayMethod::DirectPlay))) }, &mut env);
        // a short episode, or a slow server: it ends with the next one still being asked for
        page.last.state = PlayState::Ended;
        page.tick(&mut env);
        assert!(!page.finished(), "the player doesn't close while the next episode may be on its way");
        let next = Card { id: "e2".into(), kind: Kind::Episode, series_id: Some("s".into()), ..Default::default() };
        page.event(&Event::NextEpisode { key: page.item_key, card: Some(Box::new(next)), previous: None }, &mut env);
        page.tick(&mut env);
        assert!(page.up_next_until.is_some(), "Up next counts down");
    }

    #[test]
    fn a_stream_the_tv_gives_up_on_is_copied_by_the_server_then_converted() {
        let mut page = PlayerPage::new(vec![Card { id: "e1".into(), kind: Kind::Episode, ..Default::default() }], 0);
        page.stream = Some(stream(PlayMethod::DirectPlay));
        // refused 20 s after the seek: from where it was sent
        page.seek_retry = Some((Instant::now() - Duration::from_secs(20), Duration::from_secs(600)));
        assert_eq!(page.fallback_from(Duration::from_secs(5)), Some((Duration::from_secs(600), Fallback::Remux)), "first the server copies it");
        // the copy (a server stream) failing: converted
        page.remux = true;
        page.stream = Some(stream(PlayMethod::Transcode));
        page.seek_retry = None;
        assert_eq!(page.fallback_from(Duration::from_secs(42)), Some((Duration::from_secs(42), Fallback::Convert)));
        // converted and failing: an error is an error
        page.remux = false;
        page.server_side = true;
        assert_eq!(page.fallback_from(Duration::from_secs(42)), None);
        // a transcode from the start (a quality cap) isn't second-guessed
        page.server_side = false;
        assert_eq!(page.fallback_from(Duration::from_secs(42)), None);
    }

    #[test]
    fn av1_the_tv_gives_up_on_is_converted_by_the_server_not_copied() {
        let mut page = PlayerPage::new(vec![Card { id: "e1".into(), kind: Kind::Episode, ..Default::default() }], 0);
        let mut av1 = stream(PlayMethod::DirectPlay);
        av1.copyable = false;
        page.stream = Some(av1);
        assert_eq!(page.fallback_from(Duration::from_secs(5)), Some((Duration::from_secs(5), Fallback::Convert)), "copies of it played sound over black");
    }

    #[test]
    fn a_seek_has_landed_when_the_tv_says_or_the_picture_moves_there() {
        let status = |state: PlayState, secs: u64, done: u32| kipper_player::Status { state, position: Duration::from_secs(secs), seeks_done: done };
        let sent = SeekWait { since: Instant::now() - Duration::from_secs(1), to: Duration::from_secs(300), done_before: Some(2) };
        assert!(!sent.landed(&status(PlayState::Playing, 40, 2)), "still where it was");
        assert!(sent.landed(&status(PlayState::Playing, 40, 3)), "the TV's seekDone");
        assert!(sent.landed(&status(PlayState::Playing, 301, 2)), "playing there");
        let restart = SeekWait { since: Instant::now() - Duration::from_secs(1), to: Duration::from_secs(300), done_before: None };
        assert!(!restart.landed(&status(PlayState::Loading, 300, 0)), "the new stream still loading");
        assert!(restart.landed(&status(PlayState::Playing, 300, 0)));
        let stuck = SeekWait { since: Instant::now() - SPINNER_MAX, to: Duration::from_secs(300), done_before: Some(0) };
        assert!(stuck.landed(&status(PlayState::Loading, 0, 0)), "never for ever");
    }

    #[test]
    fn a_seek_in_av1_goes_to_the_server_converting_it_never_a_copy() {
        let (worker, _commands, _events) = Worker::detached();
        let mut page = PlayerPage::new(vec![Card { id: "e1".into(), kind: Kind::Episode, ..Default::default() }], 0);
        let mut av1 = stream(PlayMethod::DirectPlay);
        av1.copyable = false;
        page.stream = Some(av1);
        page.seek_to(Duration::from_secs(300), &worker);
        assert!(page.server_side && !page.remux, "TS carries no AV1: a copy of it can't play");
    }

    #[test]
    fn av1_the_tv_wont_resume_is_converted_from_where_it_was_left() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        remember_wont_seek("stubborn-av1");
        let mut page = PlayerPage::new(vec![Card { id: "stubborn-av1".into(), kind: Kind::Episode, ..Default::default() }], 0);
        page.shown(&mut env);
        let key = page.key;
        let mut direct = stream(PlayMethod::DirectPlay);
        direct.item_id = "stubborn-av1".into();
        direct.copyable = false;
        direct.resume_secs = 455.0;
        direct.duration_secs = 1600.0;
        crate::app::testing::sent(&mut commands);
        page.event(&Event::Stream { key, stream: Ok(Box::new(direct)) }, &mut env);
        assert!(page.server_side && !page.remux);
        let asked = crate::app::testing::sent(&mut commands);
        assert!(asked.iter().any(|c| matches!(c, Command::Stream { options, .. } if options.server_side && !options.remux && options.start == Some(455.0))), "{asked:?}");
    }

    #[test]
    fn a_file_the_tv_wont_seek_in_resumes_and_seeks_through_the_server_from_then_on() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        remember_wont_seek("stubborn");
        let mut page = PlayerPage::new(vec![Card { id: "stubborn".into(), kind: Kind::Episode, ..Default::default() }], 0);
        page.shown(&mut env);
        let key = page.key;
        let mut direct = stream(PlayMethod::DirectPlay);
        direct.item_id = "stubborn".into();
        direct.resume_secs = 455.0;
        direct.duration_secs = 1600.0;
        crate::app::testing::sent(&mut commands);
        page.event(&Event::Stream { key, stream: Ok(Box::new(direct)) }, &mut env);
        assert!(page.remux);
        let asked = crate::app::testing::sent(&mut commands);
        assert!(
            asked.iter().any(|c| matches!(c, Command::Stream { options, .. } if options.remux && options.start == Some(455.0))),
            "asked for the server's copy from where it was left: {asked:?}"
        );
    }

    #[test]
    fn the_previous_episode_plays_in_this_ones_place_with_nothing_carried_over() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        let episode = Card { id: "e2".into(), kind: Kind::Episode, series_id: Some("s".into()), ..Default::default() };
        let mut page = PlayerPage::new(vec![episode], 0);
        page.shown(&mut env);
        let key = page.key;
        page.event(&Event::Stream { key, stream: Ok(Box::new(stream(PlayMethod::DirectPlay))) }, &mut env);
        page.audio = Some(3);
        let before = Card { id: "e1".into(), kind: Kind::Episode, series_id: Some("s".into()), ..Default::default() };
        page.event(&Event::NextEpisode { key: page.item_key, card: None, previous: Some(Box::new(before)) }, &mut env);
        assert!(page.buttons().contains(&Button::PrevEpisode));
        crate::app::testing::sent(&mut commands);
        page.play_previous_episode(&mut env);
        assert_eq!(page.card().id, "e1");
        assert_eq!(page.audio, None, "the last file's audio track isn't asked of this one");
        assert!(crate::app::testing::sent(&mut commands).iter().any(|c| matches!(c, Command::Stream { item_id, options, .. } if item_id == "e1" && options.audio.is_none())));
    }
}

