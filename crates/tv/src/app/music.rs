//! Music that keeps playing while you browse, as the music mockup has it. The app owns the queue and its engine
//! (not a page), moves on to the next song by itself, and tells the server where it got to. Every page gets a
//! snapshot ([`NowPlaying`]) to draw from: the now-playing pill in the top bar (cover, waveform, song; OK opens Now
//! Playing), the playing track marked on its album, and the Now Playing page (big cover, controls, then the queue
//! or the lyrics).

use std::time::{Duration, Instant};

use kipper_jf::model::Card;
use kipper_jf::playback::{PlayMethod, Stream};
use kipper_player::State as PlayState;

use crate::gfx::{Color, Font, Icon, Rect};
use crate::platform::Key;

use super::i18n::t;
use super::player::Engine;
use super::pointer::{self, Spot};
use super::theme::*;
use super::ui::{Look, Ui, track_time};
use super::worker::{Command, Event, Phase, Worker, next_key};
use super::{Env, Nav, Page, State};

const PAGE_CONTROLS: u8 = 91;
const PAGE_LIST: u8 = 92;
const REPORT_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq)]
pub enum MusicAction {
    Toggle,
    Next,
    Previous,
    /// to this many seconds into the song
    Seek(f64),
    /// to this song in the queue
    Jump(usize),
    Stop,
}

/// What's playing, as pages see it.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub queue: Vec<Card>,
    pub at: usize,
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub loading: bool,
    /// "Direct play · FLAC", once the server said
    pub quality: Option<String>,
    pub failed: Option<String>,
}

impl NowPlaying {
    pub fn card(&self) -> &Card {
        &self.queue[self.at]
    }
}

#[derive(Default)]
pub struct Music {
    queue: Vec<Card>,
    at: usize,
    key: u64,
    stream: Option<Stream>,
    engine: Option<Engine>,
    position: f64,
    state: Option<PlayState>,
    reported: Option<Instant>,
    failed: Option<String>,
    /// set aside for a video: the queue kept, to go on from here (seconds) when the video's done
    suspended: Option<f64>,
    /// where the next song to load starts (a resumed one part-way in)
    start_from: f64,
    /// the next song's stream, asked for near the end of this one so it starts the moment this one ends:
    /// its key, its place in the queue, and the stream once it's here
    next: Option<(u64, usize, Option<Stream>)>,
    /// the listener wants it paused: held while a song loads and across a video, so a song that opens late
    /// opens paused
    paused: bool,
}

/// How long before a song ends the next one's stream is asked for.
const PREFETCH_SECS: f64 = 20.0;

impl Music {
    pub fn playing(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Plays `queue` from `at`, in place of anything playing.
    pub fn play(&mut self, queue: Vec<Card>, at: usize, worker: &Worker) {
        self.stop(worker);
        self.start_from = 0.0;
        self.paused = false;
        if queue.is_empty() {
            return;
        }
        self.at = at.min(queue.len() - 1);
        self.queue = queue;
        self.load(worker);
    }

    fn load(&mut self, worker: &Worker) {
        // the next song, already here: it starts at once
        if self.start_from == 0.0
            && let Some((_, at, Some(stream))) = self.next.take().filter(|(_, at, s)| *at == self.at && s.is_some())
        {
            debug_assert_eq!(at, self.at);
            self.position = 0.0;
            self.failed = None;
            self.key = next_key();
            self.state = Some(PlayState::Loading);
            self.start(Box::new(stream), worker);
            return;
        }
        self.next = None;
        self.engine = None;
        self.stream = None;
        self.position = 0.0;
        self.state = Some(PlayState::Loading);
        self.failed = None;
        self.key = next_key();
        worker.send(Command::Stream { key: self.key, item_id: self.queue[self.at].id.clone(), options: Default::default() });
    }

    fn report(&mut self, worker: &Worker, phase: Phase) {
        if let Some(stream) = &self.stream {
            let paused = self.state == Some(PlayState::Paused);
            worker.send(Command::Report { stream: Box::new(stream.clone()), position: self.position, paused, phase });
            self.reported = Some(Instant::now());
        }
    }

    /// Sets the music aside for a video, keeping the queue and where it was. A song still loading is set aside
    /// too: its stream, when it comes, is for nothing (it would play over the video).
    pub fn suspend(&mut self, worker: &Worker) {
        if !self.playing() || self.suspended.is_some() {
            return;
        }
        if self.engine.take().is_some() {
            self.report(worker, Phase::Stopped);
        }
        let at = if self.stream.is_none() { self.start_from.max(self.position) } else { self.position };
        self.suspended = Some(at);
        self.key = next_key();
        self.next = None;
        self.state = Some(PlayState::Loading);
    }

    pub fn suspended(&self) -> bool {
        self.suspended.is_some()
    }

    /// Goes on with the music set aside, from where it was.
    pub fn resume(&mut self, worker: &Worker) {
        if let Some(at) = self.suspended.take()
            && self.playing()
        {
            self.start_from = at;
            self.load(worker);
            self.position = at;
        }
    }

    /// Stops and forgets the queue.
    pub fn stop(&mut self, worker: &Worker) {
        self.suspended = None;
        self.next = None;
        if self.engine.take().is_some() {
            self.report(worker, Phase::Stopped);
        }
        self.queue.clear();
        self.stream = None;
        self.state = None;
    }

    fn go_to(&mut self, at: usize, worker: &Worker) {
        if self.engine.take().is_some() {
            self.report(worker, Phase::Stopped);
        }
        self.at = at;
        self.load(worker);
    }

    pub fn act(&mut self, action: MusicAction, worker: &Worker) {
        if !self.playing() {
            return;
        }
        match action {
            MusicAction::Toggle => {
                self.paused = !self.paused;
                if let Some(engine) = &self.engine {
                    if self.paused {
                        engine.pause();
                        self.state = Some(PlayState::Paused);
                    } else {
                        engine.resume();
                        self.state = Some(PlayState::Playing);
                    }
                    self.report(worker, Phase::Progress);
                }
            }
            MusicAction::Next if self.at + 1 < self.queue.len() => self.go_to(self.at + 1, worker),
            MusicAction::Next => {}
            // early in a song, Previous is the song before; later, the start of this one
            MusicAction::Previous if self.position < 3.0 && self.at > 0 => self.go_to(self.at - 1, worker),
            MusicAction::Previous => self.act(MusicAction::Seek(0.0), worker),
            MusicAction::Seek(to) => {
                if let Some(engine) = &self.engine {
                    engine.seek(Duration::from_secs_f64(to.max(0.0)));
                    self.position = to.max(0.0);
                }
            }
            MusicAction::Jump(at) if at < self.queue.len() => self.go_to(at, worker),
            MusicAction::Jump(_) => {}
            MusicAction::Stop => self.stop(worker),
        }
    }

    /// Takes the worker's answers meant for music. Returns whether it took this one.
    pub fn event(&mut self, event: &Event, worker: &Worker) -> bool {
        match event {
            Event::Stream { key, stream } if *key == self.key && self.playing() => {
                match stream {
                    Ok(stream) => self.start(stream.clone(), worker),
                    Err(message) => self.failed = Some(message.get().into_owned()),
                }
                true
            }
            Event::Stream { key, stream } if self.next.as_ref().is_some_and(|(k, ..)| k == key) => {
                match (stream, self.next.as_mut()) {
                    (Ok(stream), Some(next)) => next.2 = Some((**stream).clone()),
                    // it's asked for again the usual way when its turn comes
                    _ => self.next = None,
                }
                true
            }
            Event::InstantMix(cards) => {
                self.play(cards.clone(), 0, worker);
                true
            }
            _ => false,
        }
    }

    fn start(&mut self, stream: Box<Stream>, worker: &Worker) {
        let card = &self.queue[self.at];
        let from = Duration::from_secs_f64(std::mem::take(&mut self.start_from));
        match Engine::open(&stream.url, &card.title, from, false, None, &[], false) {
            Ok(engine) => {
                if self.paused {
                    engine.pause();
                    self.state = Some(PlayState::Paused);
                }
                self.engine = Some(engine);
                self.stream = Some(*stream);
                self.report(worker, Phase::Start);
            }
            Err(error) => self.failed = Some(error),
        }
    }

    /// Each frame: where the song is, the next one when it ends, reports to the server.
    pub fn tick(&mut self, worker: &Worker) {
        let Some(engine) = self.engine.as_mut() else { return };
        let status = engine.status();
        self.position = status.position.as_secs_f64();
        // near the end: the next song's stream is fetched now, so there's next to no gap
        let left = self.stream.as_ref().map_or(f64::MAX, |s| s.duration_secs - self.position);
        if left < PREFETCH_SECS && self.next.is_none() && self.at + 1 < self.queue.len() {
            let key = next_key();
            worker.send(Command::Stream { key, item_id: self.queue[self.at + 1].id.clone(), options: Default::default() });
            self.next = Some((key, self.at + 1, None));
        }
        match status.state {
            PlayState::Ended => {
                self.report(worker, Phase::Stopped);
                self.engine = None;
                if self.at + 1 < self.queue.len() {
                    self.at += 1;
                    self.load(worker);
                } else {
                    self.stop(worker);
                }
                return;
            }
            PlayState::Failed(message) => {
                self.failed = Some(message);
                self.engine = None;
                return;
            }
            // pause and play are ours to say (the engine may report them late)
            PlayState::Playing if self.state == Some(PlayState::Loading) => self.state = Some(PlayState::Playing),
            _ => {}
        }
        if self.reported.is_some_and(|at| at.elapsed() >= REPORT_EVERY) {
            self.report(worker, Phase::Progress);
        }
    }

    pub fn snapshot(&self) -> Option<NowPlaying> {
        if self.queue.is_empty() {
            return None;
        }
        let quality = self.stream.as_ref().map(|stream| {
            let method = match stream.method {
                PlayMethod::DirectPlay => t("Direct play"),
                PlayMethod::DirectStream => t("Direct stream"),
                PlayMethod::Transcode => t("Transcoded"),
            };
            let container = stream.url.split('?').next().and_then(|path| path.rsplit_once('.')).map(|(_, ext)| ext.to_ascii_uppercase());
            match container.filter(|c| c.len() <= 5 && stream.method != PlayMethod::Transcode) {
                Some(container) => format!("{method} · {container}"),
                None => method.to_string(),
            }
        });
        Some(NowPlaying {
            queue: self.queue.clone(),
            at: self.at,
            position: self.position,
            duration: self.stream.as_ref().map_or(0.0, |s| s.duration_secs),
            paused: self.paused || self.suspended.is_some(),
            loading: self.engine.is_none() || self.state == Some(PlayState::Loading),
            quality,
            failed: self.failed.clone(),
        })
    }
}

fn round_button(ui: &mut Ui, cx: f32, cy: f32, d: f32, icon: Icon, solid: bool, focused: bool) {
    let r = Rect::new(cx - d / 2.0, cy - d / 2.0, d, d);
    let r = if focused { r.scaled(1.1) } else { r };
    let (fill, ink) = match (solid, focused) {
        (_, true) => (TEXT, BG),
        (true, false) => (TEXT, BG),
        (false, false) => (Color(1.0, 1.0, 1.0, 0.12), TEXT),
    };
    ui.gfx.rect(r, r.w / 2.0, fill);
    if focused && solid {
        ui.gfx.rect(r.inset(-4.0), r.w / 2.0 + 4.0, Color(1.0, 1.0, 1.0, 0.0));
    }
    ui.gfx.icon_centered(icon, cx, cy, d * 0.4, ink);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Queue,
    Lyrics,
    /// add the song to one of the user's playlists
    Playlists,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    Controls,
    List,
}

/// The full Now Playing screen.
pub struct NowPlayingPage {
    panel: Panel,
    zone: Zone,
    control: usize,
    row: usize,
    scroll: f32,
    lyrics_key: u64,
    /// the song the lyrics are for, and its lines
    lyrics: Option<(String, Vec<(Option<f64>, String)>)>,
    playlists_key: u64,
    /// the user's playlists, once here
    playlists: Option<Vec<Card>>,
}

const CONTROLS: [Icon; 7] = [Icon::PrevEpisode, Icon::Play, Icon::NextEpisode, Icon::Bubble, Icon::Rows, Icon::Plus, Icon::Xmark];

impl NowPlayingPage {
    pub fn new(panel: Panel) -> NowPlayingPage {
        NowPlayingPage { panel, zone: Zone::Controls, control: 1, row: 0, scroll: 0.0, lyrics_key: next_key(), lyrics: None, playlists_key: next_key(), playlists: None }
    }
}

impl Page for NowPlayingPage {
    fn wants_bar(&self) -> bool {
        true
    }

    fn single(&self) -> Option<&'static str> {
        Some("now-playing")
    }

    fn event(&mut self, event: &Event, _env: &mut Env) {
        if let Event::Playlists { key, cards } = event
            && *key == self.playlists_key
        {
            self.playlists = Some(cards.clone());
        }
        if let Event::Lyrics { key, lines } = event
            && *key == self.lyrics_key
            && let Some((_, old)) = self.lyrics.as_mut()
        {
            *old = lines.clone();
        }
    }

    fn key(&mut self, key: Key, env: &mut Env) -> Nav {
        let Some(now) = env.state.music.clone() else { return Nav::Back };
        match (self.zone, key) {
            (_, Key::Back) => return Nav::Back,
            (Zone::Controls, Key::Up) => return Nav::Bar,
            (Zone::Controls, Key::Left) => self.control = self.control.saturating_sub(1),
            (Zone::Controls, Key::Right) if self.control + 1 < CONTROLS.len() => self.control += 1,
            // the list is to the right: Right from the last button goes into it
            (Zone::Controls, Key::Right) if self.control == CONTROLS.len() - 1 && self.panel == Panel::Queue => {
                self.zone = Zone::List;
                self.row = (now.at + 1).min(now.queue.len() - 1);
            }
            (Zone::Controls, Key::Right)
                if self.control == CONTROLS.len() - 1
                    && self.panel == Panel::Playlists
                    && self.playlists.as_ref().is_some_and(|p| !p.is_empty()) =>
            {
                self.zone = Zone::List;
                self.row = 0;
            }
            (Zone::Controls, Key::Ok) => match self.control {
                0 => return Nav::Music(MusicAction::Previous),
                1 => return Nav::Music(MusicAction::Toggle),
                2 => return Nav::Music(MusicAction::Next),
                3 => self.panel = Panel::Lyrics,
                4 => self.panel = Panel::Queue,
                5 => {
                    self.panel = Panel::Playlists;
                    self.playlists_key = next_key();
                    env.worker.send(Command::Playlists { key: self.playlists_key });
                }
                _ => return Nav::Music(MusicAction::Stop),
            },
            (Zone::List, Key::Up) if self.row == 0 => self.zone = Zone::Controls,
            (Zone::List, Key::Up) => self.row -= 1,
            (Zone::List, Key::Down) if self.panel == Panel::Playlists => {
                self.row = (self.row + 1).min(self.playlists.as_ref().map_or(1, |p| p.len()).saturating_sub(1))
            }
            (Zone::List, Key::Ok) if self.panel == Panel::Playlists => {
                if let Some(list) = self.playlists.as_ref().and_then(|p| p.get(self.row)) {
                    env.worker.send(Command::AddToPlaylist { playlist_id: list.id.clone(), name: list.title.clone(), item_id: now.card().id.clone() });
                }
            }
            (Zone::List, Key::Down) => self.row = (self.row + 1).min(now.queue.len() - 1),
            (Zone::List, Key::Ok) => return Nav::Music(MusicAction::Jump(self.row)),
            // and Left comes back out to the buttons
            (Zone::List, Key::Left) => {
                self.zone = Zone::Controls;
                self.control = CONTROLS.len() - 1;
            }
            _ => {}
        }
        Nav::Stay
    }

    fn hover(&mut self, spot: Spot) {
        match spot.area {
            PAGE_CONTROLS => {
                self.zone = Zone::Controls;
                self.control = spot.index;
            }
            PAGE_LIST => {
                self.zone = Zone::List;
                self.row = spot.index;
            }
            _ => {}
        }
    }

    fn draw(&mut self, ui: &mut Ui, state: &State, focused: bool) {
        let Some(now) = &state.music else {
            ui.text_centered(Font::SemiBold, 34.0, 960.0, 500.0, t("Nothing playing"), MUTED);
            return;
        };
        let card = now.card().clone();
        // the lyrics follow the song
        if self.panel == Panel::Lyrics && self.lyrics.as_ref().is_none_or(|(id, _)| *id != card.id) {
            self.lyrics_key = next_key();
            self.lyrics = Some((card.id.clone(), Vec::new()));
            ui.worker.send(Command::Lyrics { key: self.lyrics_key, item_id: card.id.clone() });
        }
        ui.picture_blurred(card.backdrop.as_deref().or(card.poster.as_deref()), card.blur.as_deref(), Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, 0.5, 1280);
        ui.gfx.gradient(Rect::new(0.0, 0.0, 1920.0, 1080.0), Color(0.043, 0.043, 0.055, 0.75), Color(0.043, 0.043, 0.055, 0.96), false);
        // left: cover and the song
        // clear of the top bar (it ends at 116)
        let cover = Rect::new(PAD + 40.0, 168.0, 520.0, 520.0);
        ui.picture_blurred(card.poster.as_deref(), card.blur.as_deref(), cover, RADIUS, 1.0, 640);
        let x = cover.x;
        ui.gfx.text(Font::SemiBold, 20.0, x, 716.0, &t("NOW PLAYING").to_string(), ACCENT, None);
        ui.gfx.text(Font::Bold, 44.0, x, 744.0, &card.title, TEXT, Some(cover.w));
        let artist = now.failed.clone().unwrap_or_else(|| card.artist.clone().unwrap_or_default());
        ui.gfx.text(Font::Regular, 26.0, x, 804.0, &artist, MUTED, Some(cover.w));
        if let Some(quality) = &now.quality {
            let w = ui.gfx.measure(Font::SemiBold, 18.0, quality) + 28.0;
            let r = Rect::new(x, 848.0, w, 34.0);
            ui.gfx.rect(r, 17.0, Color(0.31, 0.82, 0.77, 0.16));
            ui.gfx.text(Font::SemiBold, 18.0, r.x + 14.0, r.y + 6.0, quality, ACCENT, None);
        }
        // progress
        let bar = Rect::new(x, 912.0, cover.w, 6.0);
        ui.gfx.rect(bar, 3.0, Color(1.0, 1.0, 1.0, 0.2));
        if now.duration > 0.0 {
            ui.gfx.rect(Rect::new(bar.x, bar.y, bar.w * (now.position / now.duration).clamp(0.0, 1.0) as f32, 6.0), 3.0, ACCENT);
        }
        ui.gfx.text(Font::Regular, 20.0, x, 930.0, &track_time(now.position as u32), MUTED, None);
        let total = track_time(now.duration as u32);
        let tw = ui.gfx.measure(Font::Regular, 20.0, &total);
        ui.gfx.text(Font::Regular, 20.0, x + cover.w - tw, 930.0, &total, MUTED, None);
        // controls
        let mut cx = x + cover.w / 2.0 - 3.0 * 84.0;
        for (index, icon) in CONTROLS.iter().enumerate() {
            let icon = if index == 1 && !now.paused { Icon::Pause } else { *icon };
            let selected = (index == 3 && self.panel == Panel::Lyrics) || (index == 4 && self.panel == Panel::Queue) || (index == 5 && self.panel == Panel::Playlists);
            let focus = focused && self.zone == Zone::Controls && self.control == index;
            round_button(ui, cx, 1010.0, if index == 1 { 76.0 } else { 62.0 }, icon, index == 1 || selected, focus);
            ui.hit(Rect::new(cx - 38.0, 972.0, 76.0, 76.0), Spot::new(PAGE_CONTROLS, 0, index));
            cx += 84.0;
        }
        // right: the queue or the lyrics
        let panel = Rect::new(760.0, 168.0, 1920.0 - 760.0 - PAD - 40.0, 872.0);
        let title = match self.panel {
            Panel::Queue => t("Queue"),
            Panel::Lyrics => t("Lyrics"),
            Panel::Playlists => t("Add to a playlist"),
        };
        ui.gfx.text(Font::Bold, 36.0, panel.x, panel.y, title, TEXT, None);
        let list_top = panel.y + 76.0;
        let list_h = panel.y + panel.h - list_top;
        ui.gfx.clip(Some(Rect::new(panel.x - 8.0, list_top - 4.0, panel.w + 16.0, list_h + 4.0)));
        match self.panel {
            Panel::Queue => {
                const ROW: f32 = 72.0;
                let focus_row = if self.zone == Zone::List { self.row } else { now.at };
                let target = (focus_row as f32 - 4.0).max(0.0) * ROW;
                self.scroll = approach(self.scroll, pointer::follow(self.scroll, target), ui.dt, 14.0);
                for (index, song) in now.queue.iter().enumerate() {
                    let row = Rect::new(panel.x, list_top + index as f32 * ROW - self.scroll, panel.w, ROW - 6.0);
                    if row.y + row.h < list_top || row.y > list_top + list_h {
                        continue;
                    }
                    ui.hit(row, Spot::new(PAGE_LIST, 0, index));
                    let look = Look::new(focused && self.zone == Zone::List && self.row == index, index == now.at);
                    if look.focused {
                        ui.gfx.rect(row, 12.0, Color(1.0, 1.0, 1.0, 0.16));
                    }
                    let ink = if look.selected { ACCENT } else if index < now.at { DIM } else { TEXT };
                    let number = if look.selected { "▶".to_string() } else { (index + 1).to_string() };
                    ui.gfx.text(Font::SemiBold, 22.0, row.x + 20.0, row.y + 20.0, &number, if look.selected { ACCENT } else { DIM }, None);
                    ui.gfx.text(if look.selected { Font::SemiBold } else { Font::Regular }, 25.0, row.x + 76.0, row.y + 10.0, &song.title, ink, Some(row.w - 300.0));
                    if let Some(artist) = &song.artist {
                        ui.gfx.text(Font::Regular, 19.0, row.x + 76.0, row.y + 40.0, artist, MUTED, Some(row.w - 300.0));
                    }
                }
            }
            Panel::Playlists => match &self.playlists {
                None => {
                    ui.gfx.text(Font::Regular, 28.0, panel.x, list_top + 20.0, t("Loading…"), MUTED, None);
                }
                Some(lists) if lists.is_empty() => {
                    ui.gfx.text(Font::Regular, 28.0, panel.x, list_top + 20.0, t("You have no playlists yet."), MUTED, None);
                }
                Some(lists) => {
                    const ROW: f32 = 72.0;
                    let target = (self.row as f32 - 4.0).max(0.0) * ROW;
                    self.scroll = approach(self.scroll, pointer::follow(self.scroll, target), ui.dt, 14.0);
                    for (index, list) in lists.iter().enumerate() {
                        let row = Rect::new(panel.x, list_top + index as f32 * ROW - self.scroll, panel.w, ROW - 6.0);
                        if row.y + row.h < list_top || row.y > list_top + list_h {
                            continue;
                        }
                        ui.hit(row, Spot::new(PAGE_LIST, 0, index));
                        let focus = focused && self.zone == Zone::List && self.row == index;
                        if focus {
                            ui.gfx.rect(row, 12.0, Color(1.0, 1.0, 1.0, 0.16));
                        }
                        ui.gfx.icon(Icon::Plus, row.x + 20.0, row.y + 20.0, 26.0, if focus { ACCENT } else { DIM });
                        ui.gfx.text(Font::Regular, 25.0, row.x + 76.0, row.y + 18.0, &list.title, TEXT, Some(row.w - 120.0));
                    }
                }
            },
            Panel::Lyrics => {
                let lines = self.lyrics.as_ref().map(|(_, l)| l.as_slice()).unwrap_or(&[]);
                if lines.is_empty() {
                    ui.gfx.text(Font::Regular, 28.0, panel.x, list_top + 20.0, t("No lyrics for this song."), MUTED, None);
                } else {
                    const ROW: f32 = 58.0;
                    let synced = lines.iter().any(|(start, _)| start.is_some());
                    let current = if synced { lines.iter().rposition(|(start, _)| start.is_some_and(|s| s <= now.position)) } else { None };
                    let target = (current.unwrap_or(0) as f32 - 5.0).max(0.0) * ROW;
                    self.scroll = approach(self.scroll, target, ui.dt, 8.0);
                    for (index, (_, text)) in lines.iter().enumerate() {
                        let y = list_top + index as f32 * ROW - self.scroll;
                        if y + ROW < list_top || y > list_top + list_h {
                            continue;
                        }
                        let (font, ink) = match current {
                            Some(c) if c == index => (Font::Bold, TEXT),
                            Some(_) => (Font::SemiBold, DIM),
                            None => (Font::SemiBold, TEXT),
                        };
                        ui.gfx.text(font, 34.0, panel.x, y, text, ink, Some(panel.w));
                    }
                }
            }
        }
        ui.gfx.clip(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::player::fake;
    use crate::app::worker::Worker;
    use kipper_jf::model::Kind;
    use crate::app::Env;

    fn song(id: &str) -> Card {
        Card { id: id.into(), kind: Kind::Song, title: id.into(), ..Default::default() }
    }

    fn stream(id: &str) -> Stream {
        Stream {
            copyable: true,
            trickplay: None,
            default_subtitle: None,
            fonts: Vec::new(),
            offset_secs: 0.0,
            item_id: id.into(),
            media_source_id: "m".into(),
            play_session_id: "p".into(),
            url: format!("http://x/{id}"),
            method: PlayMethod::DirectPlay,
            duration_secs: 200.0,
            resume_secs: 0.0,
            subtitles: Vec::new(),
            audio: Vec::new(),
            video: false,
        }
    }

    /// The key of the last stream asked for.
    fn asked(commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>) -> u64 {
        crate::app::testing::sent(commands)
            .into_iter()
            .filter_map(|c| match c {
                Command::Stream { key, .. } => Some(key),
                _ => None,
            })
            .last()
            .expect("a stream was asked for")
    }

    fn answer(music: &mut Music, worker: &Worker, key: u64, id: &str) {
        music.event(&Event::Stream { key, stream: Ok(Box::new(stream(id))) }, worker);
    }

    fn opened() -> usize {
        fake::take().iter().filter(|line| line.starts_with("open")).count()
    }

    #[test]
    fn a_song_still_loading_when_a_video_starts_waits_for_the_video() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut music = Music::default();
        music.play(vec![song("a")], 0, &worker);
        let key = asked(&mut commands);
        fake::take();
        music.suspend(&worker);
        assert!(music.suspended(), "set aside even before it started");
        answer(&mut music, &worker, key, "a");
        assert_eq!(opened(), 0, "the late answer doesn't start the song over the video");
        music.resume(&worker);
        let key = asked(&mut commands);
        answer(&mut music, &worker, key, "a");
        assert_eq!(opened(), 1, "it starts once the video's done");
    }

    #[test]
    fn music_paused_before_a_video_is_still_paused_after_it() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut music = Music::default();
        music.play(vec![song("a")], 0, &worker);
        let key = asked(&mut commands);
        answer(&mut music, &worker, key, "a");
        music.act(MusicAction::Toggle, &worker);
        music.suspend(&worker);
        music.resume(&worker);
        fake::take();
        let key = asked(&mut commands);
        answer(&mut music, &worker, key, "a");
        assert_eq!(fake::take(), vec!["open http://x/a".to_string(), "pause".to_string()]);
        assert!(music.snapshot().unwrap().paused);
    }

    #[test]
    fn pause_pressed_while_a_song_loads_holds() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut music = Music::default();
        music.play(vec![song("a")], 0, &worker);
        let key = asked(&mut commands);
        music.act(MusicAction::Toggle, &worker);
        assert!(music.snapshot().unwrap().paused, "shown paused at once");
        fake::take();
        answer(&mut music, &worker, key, "a");
        assert_eq!(fake::take(), vec!["open http://x/a".to_string(), "pause".to_string()]);
    }

    #[test]
    fn the_queue_is_reached_with_right_from_the_last_button_and_left_comes_back() {
        let (worker, _commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut music = Music::default();
        music.play(vec![song("a"), song("b"), song("c")], 0, &worker);
        state.music = music.snapshot();
        let mut env = Env { worker: &worker, state: &mut state };
        let mut page = NowPlayingPage::new(Panel::Queue);
        page.key(Key::Down, &mut env);
        assert!(page.zone == Zone::Controls, "Down no longer jumps to a list off to the side");
        for _ in 0..CONTROLS.len() {
            page.key(Key::Right, &mut env);
        }
        assert!(page.zone == Zone::List, "Right past the last button goes into the queue");
        assert_eq!(page.row, 1, "at the song after this one");
        page.key(Key::Left, &mut env);
        assert!(page.zone == Zone::Controls && page.control == CONTROLS.len() - 1);
    }
}

