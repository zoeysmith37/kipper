//! Playing: a video, or a queue of songs. The server picks how ([`kipper_jf::playback`]); the TV plays through its
//! own media pipeline into the video window under the UI (the page draws transparent there, with the subtitles and
//! controls on top), and the desktop through mpv. Where playback is goes back to the server as it goes, so Continue
//! Watching and watched marks follow.
//!
//! Keys: OK plays and pauses, Left and Right skip back 10 s and on 30 s, Up picks subtitles, Down picks the audio
//! track, Back stops. Songs move on to the next by themselves.

use std::time::{Duration, Instant};

use kipper_jf::model::{Card, Kind};
use kipper_jf::playback::Stream;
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
enum Engine {
    #[cfg(webos)]
    Tv(kipper_player::uri::UriPlayer),
    #[cfg(not(webos))]
    Mpv(super::mpv::Mpv),
}

impl Engine {
    fn status(&mut self) -> kipper_player::Status {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.status(),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.status(),
        }
    }
    fn pause(&self) {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.pause(),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.pause(),
        }
    }
    fn resume(&self) {
        match self {
            #[cfg(webos)]
            Engine::Tv(player) => player.resume(),
            #[cfg(not(webos))]
            Engine::Mpv(mpv) => mpv.resume(),
        }
    }
    fn seek(&self, to: Duration) {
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
        }
    }

    fn card(&self) -> &Card {
        &self.queue[self.at.min(self.queue.len() - 1)]
    }

    fn music(&self) -> bool {
        self.card().kind == Kind::Song
    }

    fn ask(&mut self, env: &mut Env, audio: Option<i32>) {
        self.key = next_key();
        env.worker.send(Command::Stream { key: self.key, item_id: self.card().id.clone(), audio });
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
        let from = self.start_at.unwrap_or_else(|| {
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
        self.last.position = from;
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

    fn transparent(&self) -> bool {
        cfg!(webos) && self.stream.as_ref().is_some_and(|s| s.video) && self.error.is_none()
    }

    fn finished(&self) -> bool {
        self.done
    }

    fn event(&mut self, event: &Event, env: &mut Env) {
        match event {
            Event::Stream { key, stream } if *key == self.key => match stream {
                Ok(stream) => {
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
            Key::Left | Key::Right => {
                if let Some(engine) = &self.engine {
                    let now = self.last.position.as_secs_f64();
                    let to = if key == Key::Left { now - 10.0 } else { now + 30.0 };
                    let to = to.clamp(0.0, (self.duration() - 1.0).max(0.0));
                    engine.seek(Duration::from_secs_f64(to));
                    self.last.position = Duration::from_secs_f64(to);
                }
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
            let status = engine.status();
            if let PlayState::Failed(message) = &status.state {
                self.error = Some(Text::Plain(message.clone()));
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
            } else {
                self.stop(env);
                self.done = true;
            }
        }
    }
}
