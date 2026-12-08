//! Playing: a video, or a queue of songs. The server picks how ([`kipper_jf::playback`]); the TV plays through its
//! own media pipeline into the video window under the UI (the page draws transparent there, with the subtitles and
//! controls on top), and the desktop through mpv. Where playback is goes back to the server as it goes, so Continue
//! Watching and watched marks follow.
//!
//! Keys: OK plays and pauses, Left and Right skip back 10 s and on 30 s, Up picks subtitles, Down picks the audio
//! track, Back stops. Songs move on to the next by themselves, and an episode to the next after a 10 s "Up next".
//! While the server's media segments say an intro, recap or credits are on, a skip button shows and OK takes it.
//!
//! A transcode can't be seeked in (the server makes it as it goes): it's started again at the new time, as
//! Jellyfin's own clients do. A seek the TV refuses in a direct play loads the file again at that time.

use std::time::{Duration, Instant};

use kipper_jf::model::{Card, Kind};
use kipper_jf::playback::{PlayMethod, Segment, Stream};
use kipper_jf::subtitles::Track;
use kipper_player::State as PlayState;

use crate::gfx::{Color, Font, Rect};
use crate::platform::Key;

use super::i18n::{Text, t, tr};
use super::theme::*;
use super::ui::Ui;
use super::worker::{Command, Event, Phase, next_key};
use super::{Env, Nav, Page, State};

/// The engine underneath.
pub(super) enum Engine {
    #[cfg(webos)]
    Tv(kipper_player::uri::UriPlayer),
    #[cfg(not(webos))]
    Mpv(super::mpv::Mpv),
}

impl Engine {
    /// Opens `url` from `from`: on the TV through its media service (into `window` for video), on the desktop in
    /// mpv (with `subs` beside it).
    #[allow(unused_variables)]
    pub(super) fn open(url: &str, title: &str, from: Duration, video: bool, window: Option<&str>, subs: &[String]) -> Result<Engine, String> {
        #[cfg(webos)]
        {
            kipper_player::uri::UriPlayer::start(url, &crate::platform::app_id(), window, from).map(Engine::Tv).map_err(|e| format!("{e:#}"))
        }
        #[cfg(not(webos))]
        {
            let options = super::mpv::Options { url, title, from, video, subtitles: subs };
            super::mpv::Mpv::start(options).map(Engine::Mpv).map_err(|e| format!("{e:#}"))
        }
    }

    pub(super) fn status(&mut self) -> kipper_player::Status {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.status(),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.status(),
        }
    }
    pub(super) fn pause(&self) {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.pause(),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.pause(),
        }
    }
    pub(super) fn resume(&self) {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.resume(),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.resume(),
        }
    }
    pub(super) fn seek(&self, to: Duration) {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.seek(to),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.seek(to),
        }
    }
}

/// A list open over the picture: subtitles or audio tracks.
#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Subtitles(usize),
    Audio(usize),
}

pub struct PlayerPage {
    queue: Vec<Card>,
    at: usize,
    key: u64,
    stream: Option<Stream>,
    engine: Option<Engine>,
    error: Option<Text>,
    /// the subtitle track shown (index into the stream's), and its cues once read (the TV draws them)
    subtitle: Option<usize>,
    cues: Option<Track>,
    /// where to start the next engine (a track change starts the stream again from here)
    start_at: Option<Duration>,
    controls_until: Instant,
    menu: Option<Menu>,
    reported: Option<Instant>,
    last: kipper_player::Status,
    done: bool,
    /// the audio track asked for (kept when the stream starts again)
    audio: Option<i32>,
    /// a seek just sent, to load again at if the TV refuses it
    seek_retry: Option<(Instant, Duration)>,
    segments: Vec<Segment>,
    /// the episode after this one, once the server said
    next_card: Option<Card>,
    /// the "Up next" countdown, once the episode ended
    up_next_until: Option<Instant>,
}

const CONTROLS_FOR: Duration = Duration::from_secs(4);
const REPORT_EVERY: Duration = Duration::from_secs(10);

impl PlayerPage {
    pub fn new(queue: Vec<Card>, at: usize) -> PlayerPage {
        PlayerPage {
            queue,
            at,
            key: next_key(),
            stream: None,
            engine: None,
            error: None,
            subtitle: None,
            cues: None,
            start_at: None,
            controls_until: Instant::now() + CONTROLS_FOR,
            menu: None,
            reported: None,
            last: kipper_player::Status { state: PlayState::Loading, position: Duration::ZERO },
            done: false,
            audio: None,
            seek_retry: None,
            segments: Vec::new(),
            next_card: None,
            up_next_until: None,
        }
    }

    fn card(&self) -> &Card {
        &self.queue[self.at.min(self.queue.len() - 1)]
    }

    fn music(&self) -> bool {
        self.card().kind == Kind::Song
    }

    fn ask(&mut self, env: &mut Env, audio: Option<i32>) {
        self.ask_from(env.worker, audio, None);
    }

    fn ask_from(&mut self, worker: &super::worker::Worker, audio: Option<i32>, start: Option<f64>) {
        self.key = next_key();
        self.audio = audio;
        worker.send(Command::Stream { key: self.key, item_id: self.card().id.clone(), audio, start });
    }

    fn transcoded(&self) -> bool {
        self.stream.as_ref().is_some_and(|s| s.method == PlayMethod::Transcode)
    }

    /// Goes to `to`: a seek, or for a transcode the stream started again there.
    fn seek_to(&mut self, to: Duration, worker: &super::worker::Worker) {
        let to = Duration::from_secs_f64(to.as_secs_f64().clamp(0.0, (self.duration() - 1.0).max(0.0)));
        if self.transcoded() {
            if let Some(stream) = &self.stream {
                worker.send(Command::Report { stream: Box::new(stream.clone()), position: self.last.position.as_secs_f64(), paused: false, phase: Phase::Stopped });
            }
            // the old engine unloads as it's dropped; the video window stays for the new one
            self.engine = None;
            self.stream = None;
            // remembered so the answer isn't taken for a fresh start (which would go to the resume point)
            self.start_at = Some(to);
            let audio = self.audio;
            self.ask_from(worker, audio, Some(to.as_secs_f64()));
        } else if let Some(engine) = &self.engine {
            engine.seek(to);
            self.seek_retry = Some((Instant::now(), to));
        }
        self.last.position = to;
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

    /// Moves on to the episode after this one.
    fn play_next_episode(&mut self, env: &mut Env) {
        if let Some(card) = self.next_card.take() {
            self.queue.truncate(self.at + 1);
            self.queue.push(card);
            self.next(env);
        }
    }

    fn report(&mut self, env: &mut Env, phase: Phase) {
        if let Some(stream) = &self.stream {
            let paused = self.last.state == PlayState::Paused;
            env.worker.send(Command::Report { stream: Box::new(stream.clone()), position: self.last.position.as_secs_f64(), paused, phase });
            self.reported = Some(Instant::now());
        }
    }

    /// Stops what's playing (telling the server where it got to).
    fn stop(&mut self, env: &mut Env) {
        if self.engine.take().is_some() {
            self.report(env, Phase::Stopped);
            env.state.watched += 1;
        }
        crate::platform::want_video_window(false);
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
        #[cfg(webos)]
        {
            let window = if stream.video {
                crate::platform::want_video_window(true);
                match crate::platform::video_window() {
                    Some(id) => Some(id),
                    None => return, // asked for; it comes a frame or two later
                }
            } else {
                None
            };
            match kipper_player::uri::UriPlayer::start(&stream.url, &crate::platform::app_id(), window.as_deref(), from) {
                Ok(player) => self.engine = Some(Engine::Tv(player)),
                Err(error) => self.error = Some(Text::Plain(format!("{error:#}"))),
            }
        }
        #[cfg(not(webos))]
        {
            let title = self.title();
            // a transcode carries no subtitles of its own: the chosen one goes beside it
            let subs: Vec<String> = match stream.method {
                kipper_jf::playback::PlayMethod::Transcode => {
                    self.subtitle.and_then(|i| stream.subtitles.get(i)).and_then(|s| s.url.clone()).into_iter().collect()
                }
                _ => Vec::new(),
            };
            let options = super::mpv::Options { url: &stream.url, title: &title, from, video: stream.video, subtitles: &subs };
            match super::mpv::Mpv::start(options) {
                Ok(mpv) => self.engine = Some(Engine::Mpv(mpv)),
                Err(error) => self.error = Some(Text::Plain(format!("{error:#}"))),
            }
        }
        self.last.position = from + Duration::from_secs_f64(stream.offset_secs);
    }

    fn title(&self) -> String {
        let card = self.card();
        match &card.episode {
            Some(ep) if !ep.name.is_empty() => format!("{} · {}", card.title, ep.name),
            _ => card.title.clone(),
        }
    }

    fn subtitle_line(&self) -> String {
        let card = self.card();
        match (&card.episode, &card.artist) {
            (Some(ep), _) => tr!("S{} · E{}", ep.season, ep.number),
            (None, Some(artist)) => artist.clone(),
            _ => card.year.map(|y| y.to_string()).unwrap_or_default(),
        }
    }

    /// Picks the subtitle track `index` (or none) and, on the TV, reads its cues.
    fn choose_subtitle(&mut self, index: Option<usize>, env: &mut Env) {
        self.subtitle = index;
        self.cues = None;
        let Some(stream) = &self.stream else { return };
        let Some(track) = index.and_then(|i| stream.subtitles.get(i)) else { return };
        if cfg!(webos) {
            if let Some(url) = &track.url {
                env.worker.send(Command::Subtitle { key: self.key, url: url.clone(), format: track.format.clone() });
            }
        }
    }

    fn next(&mut self, env: &mut Env) {
        self.stop(env);
        if self.at + 1 < self.queue.len() {
            self.at += 1;
            self.stream = None;
            self.start_at = None;
            self.error = None;
            self.segments.clear();
            self.next_card = None;
            self.up_next_until = None;
            self.seek_retry = None;
            self.cues = None;
            self.subtitle = None;
            self.ask(env, None);
        } else {
            self.done = true;
        }
    }

    fn duration(&self) -> f64 {
        self.stream.as_ref().map_or(0.0, |s| s.duration_secs)
    }
}

fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

impl Page for PlayerPage {
    fn shown(&mut self, env: &mut Env) {
        if self.stream.is_none() {
            self.ask(env, None);
        }
    }

    fn hides_music_bar(&self) -> bool {
        true
    }

    fn transparent(&self) -> bool {
        cfg!(webos) && self.engine.is_some() && self.stream.as_ref().is_some_and(|s| s.video) && self.error.is_none()
    }

    fn finished(&self) -> bool {
        self.done
    }

    fn event(&mut self, event: &Event, env: &mut Env) {
        match event {
            Event::Stream { key, stream } if *key == self.key => match stream {
                Ok(stream) => {
                    // a transcode starts where it's wanted rather than seeking there: ask again from that time
                    let wanted = self.start_at.map(|d| d.as_secs_f64()).unwrap_or(if stream.resume_secs < stream.duration_secs * 0.95 { stream.resume_secs } else { 0.0 });
                    if stream.method == PlayMethod::Transcode && stream.offset_secs == 0.0 && wanted > 1.0 {
                        self.ask_from(env.worker, self.audio, Some(wanted));
                        return;
                    }
                    let first = self.segments.is_empty() && self.next_card.is_none();
                    if first {
                        env.worker.send(Command::Segments { key: self.key, item_id: stream.item_id.clone() });
                        if let (Kind::Episode, Some(series)) = (self.card().kind, self.card().series_id.clone()) {
                            env.worker.send(Command::NextEpisode { key: self.key, series_id: series, item_id: stream.item_id.clone() });
                        }
                    }
                    // default subtitles: forced, else the one marked default (an anime's English track)
                    let pick = stream.subtitles.iter().position(|s| s.forced).or_else(|| stream.subtitles.iter().position(|s| s.default));
                    self.stream = Some((**stream).clone());
                    self.choose_subtitle(pick, env);
                    self.start_engine();
                    self.report(env, Phase::Start);
                }
                Err(message) => self.error = Some(message.clone()),
            },
            Event::Subtitle { key, track } if *key == self.key => self.cues = track.clone(),
            Event::Segments { key, segments } if *key == self.key => self.segments = segments.clone(),
            Event::NextEpisode { key, card } if *key == self.key => self.next_card = card.as_deref().cloned(),
            _ => {}
        }
    }

    fn key(&mut self, key: Key, env: &mut Env) -> Nav {
        self.controls_until = Instant::now() + CONTROLS_FOR;
        if let Some(menu) = self.menu {
            let Some(stream) = self.stream.clone() else { return Nav::Stay };
            let count = match menu {
                Menu::Subtitles(_) => stream.subtitles.len() + 1,
                Menu::Audio(_) => stream.audio.len(),
            };
            match (menu, key) {
                (_, Key::Back) => self.menu = None,
                (Menu::Subtitles(i), Key::Up) => self.menu = Some(Menu::Subtitles(i.saturating_sub(1))),
                (Menu::Subtitles(i), Key::Down) => self.menu = Some(Menu::Subtitles((i + 1).min(count - 1))),
                (Menu::Audio(i), Key::Up) => self.menu = Some(Menu::Audio(i.saturating_sub(1))),
                (Menu::Audio(i), Key::Down) => self.menu = Some(Menu::Audio((i + 1).min(count.saturating_sub(1)))),
                (Menu::Subtitles(i), Key::Ok) => {
                    self.menu = None;
                    let index = i.checked_sub(1);
                    self.choose_subtitle(index, env);
                    let transcoded = stream.method == kipper_jf::playback::PlayMethod::Transcode;
                    match &self.engine {
                        // mpv shows the file's own subtitles: it's told which, counting the file's subtitle tracks
                        #[cfg(not(webos))]
                        Some(Engine::Mpv(mpv)) if !transcoded => mpv.subtitle(index.map(|i| i + 1)),
                        // a transcode's subtitles go beside it: start again from here with the new one
                        #[cfg(not(webos))]
                        Some(_) => {
                            self.start_at = Some(self.last.position);
                            self.engine = None;
                            self.start_engine();
                        }
                        _ => {}
                    }
                    let _ = transcoded;
                }
                (Menu::Audio(i), Key::Ok) => {
                    self.menu = None;
                    if let Some(track) = stream.audio.get(i) {
                        // another audio track is another stream: start again from here
                        self.start_at = Some(self.last.position);
                        self.stop(env);
                        self.stream = None;
                        self.ask(env, Some(track.index));
                    }
                }
                _ => {}
            }
            return Nav::Stay;
        }
        if self.up_next_until.is_some() {
            match key {
                Key::Ok => self.play_next_episode(env),
                Key::Back => self.done = true,
                _ => {}
            }
            return Nav::Stay;
        }
        if key == Key::Ok
            && self.error.is_none()
            && let Some((_, end)) = self.skippable()
        {
            if self.skippable().is_some_and(|(label, _)| label == t("Next episode")) {
                self.play_next_episode(env);
            } else {
                self.seek_to(Duration::from_secs_f64(end), env.worker);
            }
            return Nav::Stay;
        }
        match key {
            Key::Back => {
                self.stop(env);
                return Nav::Back;
            }
            Key::Ok if self.error.is_some() => {
                self.stop(env);
                return Nav::Back;
            }
            Key::Ok => {
                if let Some(engine) = &self.engine {
                    if self.last.state == PlayState::Paused {
                        engine.resume();
                    } else {
                        engine.pause();
                    }
                }
            }
            Key::Left | Key::Right if self.engine.is_some() => {
                let now = self.last.position.as_secs_f64();
                let to = if key == Key::Left { now - 10.0 } else { now + 30.0 };
                self.seek_to(Duration::from_secs_f64(to.max(0.0)), env.worker);
            }
            Key::Up if self.stream.as_ref().is_some_and(|s| !s.subtitles.is_empty()) => {
                self.menu = Some(Menu::Subtitles(self.subtitle.map_or(0, |i| i + 1)));
            }
            Key::Down if self.stream.as_ref().is_some_and(|s| s.audio.len() > 1) => {
                self.menu = Some(Menu::Audio(0));
            }
            _ => {}
        }
        Nav::Stay
    }

    fn draw(&mut self, ui: &mut Ui, _state: &State, _focused: bool) {
        // the engine starts here too: on the TV it waits for the video window
        self.start_engine();
        let was = self.last.state.clone();
        if let Some(engine) = self.engine.as_mut() {
            let mut status = engine.status();
            status.position += Duration::from_secs_f64(self.stream.as_ref().map_or(0.0, |s| s.offset_secs));
            match (&status.state, self.seek_retry) {
                // the TV refused a seek: load the file again at that time, once
                (PlayState::Failed(message), Some((at, to))) if at.elapsed() < Duration::from_secs(8) => {
                    eprintln!("player: the seek failed ({message}); loading again at {to:?}");
                    self.seek_retry = None;
                    self.engine = None;
                    self.start_at = Some(to);
                    self.start_engine();
                    status.state = PlayState::Loading;
                    status.position = to;
                }
                (PlayState::Failed(message), _) => self.error = Some(Text::Plain(message.clone())),
                _ => {}
            }
            self.last = status;
        }
        let video = self.stream.as_ref().is_some_and(|s| s.video);
        if !video || self.error.is_some() || !cfg!(webos) {
            // music, an error, or the desktop (mpv has its own window): the art behind
            let card = self.card().clone();
            ui.gfx.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, BG);
            ui.picture_blurred(card.backdrop.as_deref().or(card.poster.as_deref()), card.blur.as_deref(), Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, 0.35, 1280);
            ui.gfx.gradient(Rect::new(0.0, 0.0, 1920.0, 1080.0), Color(0.0, 0.0, 0.0, 0.2), Color(0.0, 0.0, 0.0, 0.85), true);
            if let Some(poster) = card.poster.as_deref().or(card.image.as_deref()) {
                let side = if card.kind == Kind::Song { 520.0 } else { 440.0 };
                let h = if card.kind == Kind::Song { side } else { side * 1.5 };
                ui.picture(Some(poster), Rect::new(960.0 - side / 2.0, 420.0 - h / 2.0, side, h), RADIUS, 1.0, 640);
            }
        }
        if let Some(message) = &self.error {
            ui.text_centered(Font::SemiBold, 34.0, 960.0, 820.0, &message.get(), TEXT);
            ui.text_centered(Font::Regular, 24.0, 960.0, 880.0, t("Press OK or Back to go back."), MUTED);
            return;
        }
        // subtitles (the TV draws them; mpv draws its own)
        if let Some(cues) = &self.cues {
            let mut bottom = 1000.0;
            let mut top = 60.0;
            for cue in cues.at(self.last.position) {
                for line in cue.text.lines().rev().filter(|l| !l.trim().is_empty()) {
                    let y = if cue.top { top } else { bottom - 52.0 };
                    let w = ui.gfx.measure(Font::SemiBold, 46.0, line);
                    let x = 960.0 - w / 2.0;
                    for (dx, dy) in [(-2.0, 0.0), (2.0, 0.0), (0.0, -2.0), (0.0, 2.0), (2.0, 2.0)] {
                        ui.gfx.text(Font::SemiBold, 46.0, x + dx, y + dy, line, Color(0.0, 0.0, 0.0, 0.85), None);
                    }
                    ui.gfx.text(Font::SemiBold, 46.0, x, y, line, TEXT, None);
                    if cue.top { top += 56.0 } else { bottom -= 56.0 }
                }
            }
        }
        let state = self.last.state.clone();
        // the server hears where it's got to
        let due = self.reported.is_some_and(|at| at.elapsed() >= REPORT_EVERY) || (was != state && matches!(state, PlayState::Paused | PlayState::Playing));
        if due && let Some(stream) = &self.stream {
            self.reported = Some(Instant::now());
            ui.worker.send(Command::Report {
                stream: Box::new(stream.clone()),
                position: self.last.position.as_secs_f64(),
                paused: state == PlayState::Paused,
                phase: Phase::Progress,
            });
        }
        let show = self.menu.is_some() || state != PlayState::Playing || Instant::now() < self.controls_until || !video || !cfg!(webos);
        if show {
            ui.gfx.gradient(Rect::new(0.0, 700.0, 1920.0, 380.0), Color(0.0, 0.0, 0.0, 0.0), Color(0.0, 0.0, 0.0, 0.8), true);
            ui.gfx.text(Font::Bold, 44.0, PAD, 850.0, &self.title(), TEXT, Some(1500.0));
            ui.gfx.text(Font::Regular, 26.0, PAD, 908.0, &self.subtitle_line(), MUTED, None);
            let (pos, dur) = (self.last.position.as_secs_f64(), self.duration());
            let bar = Rect::new(PAD, 970.0, 1920.0 - 2.0 * PAD, 8.0);
            ui.gfx.rect(bar, 4.0, VEIL_STRONG);
            if dur > 0.0 {
                ui.gfx.rect(Rect::new(bar.x, bar.y, bar.w * (pos / dur).clamp(0.0, 1.0) as f32, bar.h), 4.0, ACCENT);
            }
            ui.gfx.text(Font::Regular, 24.0, PAD, 994.0, &clock(pos), MUTED, None);
            let total = clock(dur);
            let w = ui.gfx.measure(Font::Regular, 24.0, &total);
            ui.gfx.text(Font::Regular, 24.0, 1920.0 - PAD - w, 994.0, &total, MUTED, None);
            let status = match state {
                PlayState::Loading => t("Loading…"),
                PlayState::Paused => t("Paused"),
                PlayState::Ended => t("Finished"),
                _ => "",
            };
            if !status.is_empty() {
                ui.text_centered(Font::SemiBold, 28.0, 960.0, 994.0, status, TEXT);
            }
            if !cfg!(webos) && video {
                ui.text_centered(Font::Regular, 24.0, 960.0, 760.0, t("Playing in mpv. Back stops it."), MUTED);
            }
        }
        // the skip button, while an intro, recap or the credits are on
        if self.up_next_until.is_none()
            && let Some((label, _)) = self.skippable()
        {
            let w = ui.gfx.measure(Font::SemiBold, 28.0, label) + 64.0;
            let r = Rect::new(1920.0 - PAD - w, 860.0, w, 64.0);
            ui.gfx.rect(r, 32.0, TEXT);
            ui.gfx.text(Font::SemiBold, 28.0, r.x + 32.0, r.y + 16.0, label, BG, None);
        }
        if let (Some(until), Some(next)) = (self.up_next_until, &self.next_card) {
            let left = until.saturating_duration_since(Instant::now()).as_secs() + 1;
            let panel = Rect::new(1920.0 - PAD - 720.0, 620.0, 720.0, 300.0);
            ui.gfx.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, Color(0.0, 0.0, 0.0, 0.55));
            ui.gfx.rect(panel, RADIUS, Color(0.08, 0.08, 0.1, 0.94));
            ui.picture(next.image.as_deref(), Rect::new(panel.x + 24.0, panel.y + 24.0, 300.0, 169.0), 10.0, 1.0, 420);
            ui.gfx.text(Font::SemiBold, 22.0, panel.x + 348.0, panel.y + 28.0, &t("UP NEXT").to_string(), ACCENT, None);
            let name = next.episode.as_ref().map_or(next.title.clone(), |ep| tr!("S{} · E{}", ep.season, ep.number) + " · " + &ep.name);
            ui.gfx.text(Font::Bold, 28.0, panel.x + 348.0, panel.y + 64.0, &name, TEXT, Some(350.0));
            ui.gfx.text(Font::Regular, 24.0, panel.x + 24.0, panel.y + 220.0, &tr!("Starting in {} s · OK to play now · Back to stop", left), MUTED, Some(672.0));
        }
        if let (Some(menu), Some(stream)) = (self.menu, &self.stream) {
            let (title, items, focus): (&str, Vec<String>, usize) = match menu {
                Menu::Subtitles(i) => {
                    let mut items = vec![t("Off").to_string()];
                    items.extend(stream.subtitles.iter().map(|s| s.title.clone()));
                    (t("Subtitles"), items, i)
                }
                Menu::Audio(i) => (t("Audio"), stream.audio.iter().map(|a| a.title.clone()).collect(), i),
            };
            let h = 70.0 + items.len().min(10) as f32 * 56.0;
            let panel = Rect::new(1920.0 - PAD - 620.0, 820.0 - h, 620.0, h);
            ui.gfx.rect(panel, RADIUS, Color(0.08, 0.08, 0.1, 0.94));
            ui.gfx.text(Font::Bold, 28.0, panel.x + 28.0, panel.y + 20.0, title, TEXT, None);
            let first = focus.saturating_sub(9);
            for (row, item) in items.iter().enumerate().skip(first).take(10) {
                let y = panel.y + 66.0 + (row - first) as f32 * 56.0;
                if row == focus {
                    ui.gfx.rect(Rect::new(panel.x + 12.0, y - 6.0, panel.w - 24.0, 50.0), 12.0, VEIL_STRONG);
                }
                ui.gfx.text(Font::Regular, 26.0, panel.x + 28.0, y + 4.0, item, TEXT, Some(panel.w - 56.0));
            }
        }
    }

    fn tick(&mut self, env: &mut Env) {
        if self.last.state == PlayState::Ended && self.engine.is_some() {
            if self.music() {
                self.next(env);
            } else if self.next_card.is_some() {
                self.stop(env);
                self.up_next_until = Some(Instant::now() + Duration::from_secs(10));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::worker::Worker;

    fn stream(method: PlayMethod) -> Stream {
        Stream {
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
        assert!(sent.iter().any(|c| matches!(c, Command::Stream { start: Some(s), .. } if (s - 300.0).abs() < 0.01)), "a new stream from 300 s");
        assert!(page.stream.is_none());
        assert_eq!(page.start_at, Some(Duration::from_secs(300)));
    }
}
