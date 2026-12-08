//! An album's page, as the mockup has it: the artist's backdrop darkened behind, the cover on the left, and on the
//! right the album's name, its artist and facts, Play / Shuffle / Favourite, then the tracks. Playing waits for
//! iteration 2; the page is here so music browses like everything else.

use kipper_jf::model::{Album, Card, POSTER_WIDTH};

use crate::gfx::{Color, Font, Icon, Rect};
use crate::platform::Key;

use super::feed::DETAIL_SHADE;
use super::i18n::{t, tr};
use super::pointer::{self, Spot};
use super::show::{glass_circle, glass_pill};
use super::theme::*;
use super::ui::{Backdrop, Look, Ui, duration_text, track_time};
use super::worker::{Command, Event};
use super::{Env, Nav, Page, State};

const ACTION_AREA: u8 = 60;
const TRACK_AREA: u8 = 61;

const COVER: f32 = 440.0;
const RIGHT_X: f32 = PAD + COVER + 64.0;
const ROW_H: f32 = 62.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    Actions,
    Tracks,
}

pub struct AlbumPage {
    card: Card,
    album: Option<Album>,
    failed: bool,
    backdrop: Backdrop,
    zone: Zone,
    action: usize,
    track: usize,
    scroll: f32,
}

impl AlbumPage {
    /// The album's songs to play, from `at` (or shuffled).
    fn queue(&self, at: usize, shuffle: bool) -> Nav {
        let Some(album) = &self.album else { return Nav::Stay };
        let mut songs: Vec<Card> = album
            .tracks
            .iter()
            .map(|track| Card {
                id: track.id.clone(),
                kind: kipper_jf::model::Kind::Song,
                title: track.name.clone(),
                album_id: Some(album.card.id.clone()),
                artist: track.artist.clone().or(album.card.artist.clone()),
                poster: album.card.poster.clone(),
                image: album.card.poster.clone(),
                backdrop: album.card.backdrop.clone(),
                blur: album.card.blur.clone(),
                ..Default::default()
            })
            .collect();
        if songs.is_empty() {
            return Nav::Stay;
        }
        if shuffle {
            // no randomness crate for this: the clock's nanoseconds stir a simple generator
            let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |d| d.as_nanos() as u64) | 1;
            for i in (1..songs.len()).rev() {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                songs.swap(i, (seed % (i as u64 + 1)) as usize);
            }
        }
        Nav::PlayQueue(songs, at)
    }

    pub fn new(card: Card) -> AlbumPage {
        AlbumPage { card, album: None, failed: false, backdrop: Backdrop::default(), zone: Zone::Actions, action: 0, track: 0, scroll: 0.0 }
    }

    fn favourite(&self) -> bool {
        self.album.as_ref().map_or(self.card.favourite, |album| album.card.favourite)
    }
}

impl Page for AlbumPage {
    fn shown(&mut self, env: &mut Env) {
        if self.album.is_none() {
            env.worker.send(Command::Album(self.card.id.clone()));
        }
    }

    fn event(&mut self, event: &Event, _env: &mut Env) {
        match event {
            Event::Album(album) if album.card.id == self.card.id => self.album = Some(album.clone()),
            Event::AlbumFailed(id) if *id == self.card.id => self.failed = true,
            Event::Favourite(id, on) => {
                if let Some(album) = self.album.as_mut() {
                    if album.card.id == *id {
                        album.card.favourite = *on;
                    }
                    for track in album.tracks.iter_mut().filter(|t| t.id == *id) {
                        track.favourite = *on;
                    }
                }
            }
            _ => {}
        }
    }

    fn hover(&mut self, spot: Spot) {
        match spot.area {
            ACTION_AREA => {
                self.zone = Zone::Actions;
                self.action = spot.index.min(2);
            }
            TRACK_AREA => {
                self.zone = Zone::Tracks;
                self.track = spot.index;
            }
            _ => {}
        }
    }

    fn key(&mut self, key: Key, env: &mut Env) -> Nav {
        let tracks = self.album.as_ref().map_or(0, |a| a.tracks.len());
        match (self.zone, key) {
            (_, Key::Back) => return Nav::Back,
            (Zone::Actions, Key::Left) => self.action = self.action.saturating_sub(1),
            (Zone::Actions, Key::Right) => self.action = (self.action + 1).min(2),
            (Zone::Actions, Key::Down) if tracks > 0 => self.zone = Zone::Tracks,
            (Zone::Actions, Key::Ok) => match self.action {
                2 => {
                    let on = !self.favourite();
                    if let Some(album) = self.album.as_mut() {
                        album.card.favourite = on;
                    }
                    env.worker.send(Command::SetFavourite(self.card.id.clone(), on));
                }
                shuffle => return self.queue(0, shuffle == 1),
            },
            (Zone::Tracks, Key::Up) if self.track == 0 => self.zone = Zone::Actions,
            (Zone::Tracks, Key::Up) => self.track -= 1,
            (Zone::Tracks, Key::Down) => self.track = (self.track + 1).min(tracks.saturating_sub(1)),
            (Zone::Tracks, Key::Ok) => return self.queue(self.track, false),
            _ => {}
        }
        Nav::Stay
    }

    fn draw(&mut self, ui: &mut Ui, _state: &State, focused: bool) {
        let card = self.album.as_ref().map(|a| a.card.clone()).unwrap_or_else(|| self.card.clone());
        // the artist's backdrop, else the cover itself stretched behind (darkened by the shade)
        let behind = card.backdrop.clone().or(card.poster.clone());
        ui.backdrop(&mut self.backdrop, behind, card.poster.clone(), &DETAIL_SHADE);
        ui.gfx.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, Color(0.043, 0.043, 0.055, 0.55));

        let top = 96.0;
        let cover = Rect::new(PAD, top, COVER, COVER);
        ui.gfx.rect(cover.inset(-2.0), RADIUS + 2.0, Color(0.0, 0.0, 0.0, 0.35));
        ui.picture_blurred(card.poster.as_deref(), card.blur.as_deref(), cover, RADIUS, 1.0, POSTER_WIDTH.max(480));

        if self.failed {
            ui.gfx.text(Font::Bold, 48.0, RIGHT_X, top + 40.0, t("Couldn’t load"), TEXT, None);
            ui.gfx.text(Font::Regular, 26.0, RIGHT_X, top + 120.0, t("Press Back to return."), MUTED, None);
            return;
        }
        let width = 1920.0 - PAD - RIGHT_X;
        let mut y = top;
        let eyebrow = match card.year {
            Some(year) => format!("{} · {year}", eyebrow(card.kind)),
            None => eyebrow(card.kind).to_string(),
        };
        y += ui.eyebrow(&eyebrow, RIGHT_X, y, 1.0) + 2.0;
        for line in ui.gfx.wrap(Font::Bold, 72.0, &card.title, width, 2) {
            ui.gfx.text(Font::Bold, 72.0, RIGHT_X, y, &line, TEXT, Some(width));
            y += 76.0;
        }
        if let Some(artist) = &card.artist {
            ui.gfx.text(Font::SemiBold, 32.0, RIGHT_X, y + 6.0, artist, Color(0.96, 0.96, 0.97, 0.92), Some(width));
            y += 48.0;
        }
        let mut facts = Vec::new();
        if let Some(album) = &self.album {
            facts.push(tr!("{} tracks", album.tracks.len()));
            let total: u32 = album.tracks.iter().map(|t| t.duration_secs).sum();
            if total > 0 {
                facts.push(duration_text(total));
            }
        }
        facts.extend(card.genres.iter().take(2).cloned());
        ui.gfx.text(Font::Regular, 23.0, RIGHT_X, y + 10.0, &facts.join("  ·  "), MUTED, Some(width));
        y += 62.0;

        // Play, Shuffle, Favourite
        let in_actions = focused && self.zone == Zone::Actions;
        let mut x = RIGHT_X;
        let play = Look::new(in_actions && self.action == 0, false);
        let w = glass_pill(ui, x, y, t("Play"), play);
        ui.hit(Rect::new(x, y, w, 64.0), Spot::new(ACTION_AREA, 0, 0));
        x += w + 16.0;
        let shuffle = Look::new(in_actions && self.action == 1, false);
        let w = shuffle_pill(ui, x, y, shuffle);
        ui.hit(Rect::new(x, y, w, 64.0), Spot::new(ACTION_AREA, 0, 1));
        x += w + 16.0;
        glass_circle(ui, x + 32.0, y + 32.0, Icon::Heart, Look::new(in_actions && self.action == 2, self.favourite()));
        ui.hit(Rect::new(x, y, 64.0, 64.0), Spot::new(ACTION_AREA, 0, 2));
        if in_actions && self.action == 2 {
            let hint = if self.favourite() { t("Remove from favourites") } else { t("Add to favourites") };
            ui.gfx.text(Font::SemiBold, 20.0, x + 84.0, y + 20.0, hint, MUTED, None);
        }
        y += 64.0 + 32.0;

        // the tracks: the focused one on a light plate, sliding to keep it in view
        let list_top = y;
        let list_h = 1080.0 - 40.0 - list_top;
        let Some(album) = &self.album else {
            for row in 0..5 {
                ui.skeleton(Rect::new(RIGHT_X, list_top + row as f32 * ROW_H + 10.0, width * 0.6, 26.0), 8.0);
            }
            return;
        };
        let visible = (list_h / ROW_H).floor().max(1.0);
        let target = (self.track as f32 - visible + 2.0).max(0.0) * ROW_H;
        self.scroll = approach(self.scroll, pointer::follow(self.scroll, target), ui.dt, 14.0);
        ui.gfx.clip(Some(Rect::new(RIGHT_X - 8.0, list_top - 4.0, width + 16.0, list_h + 4.0)));
        let multi_disc = album.tracks.iter().filter_map(|t| t.disc).max().unwrap_or(1) > 1;
        for (index, track) in album.tracks.iter().enumerate() {
            let row = Rect::new(RIGHT_X, list_top + index as f32 * ROW_H - self.scroll, width, ROW_H - 4.0);
            if row.y + row.h < list_top - 4.0 || row.y > list_top + list_h {
                continue;
            }
            ui.hit(row, Spot::new(TRACK_AREA, 0, index));
            let focus = focused && self.zone == Zone::Tracks && index == self.track;
            if focus {
                ui.gfx.rect(row, 14.0, Color(1.0, 1.0, 1.0, 0.16));
            }
            let number = match (multi_disc, track.disc, track.number) {
                (true, Some(disc), Some(n)) => format!("{disc}.{n}"),
                (_, _, Some(n)) => n.to_string(),
                _ => String::new(),
            };
            let cy = row.y + row.h / 2.0;
            let nw = ui.gfx.measure(Font::SemiBold, 24.0, &number);
            ui.gfx.text(Font::SemiBold, 24.0, row.x + 64.0 - nw, cy - 15.0, &number, DIM, None);
            let font = if focus { Font::SemiBold } else { Font::Regular };
            ui.gfx.text(font, 25.0, row.x + 92.0, cy - 16.0, &track.name, TEXT, Some(row.w - 92.0 - 180.0));
            if track.favourite {
                ui.gfx.icon(Icon::Heart, row.x + row.w - 150.0, cy - 11.0, 22.0, ACCENT);
            }
            let time = track_time(track.duration_secs);
            let tw = ui.gfx.measure(Font::Regular, 22.0, &time);
            ui.gfx.text(Font::Regular, 22.0, row.x + row.w - 24.0 - tw, cy - 14.0, &time, MUTED, None);
        }
        ui.gfx.clip(None);
    }
}

/// "⤨ Shuffle": a pill like Play, with its own icon.
fn shuffle_pill(ui: &mut Ui, x: f32, y: f32, look: Look) -> f32 {
    let label = t("Shuffle");
    let w = ui.gfx.measure(Font::SemiBold, 23.0, label) + 60.0;
    let mut r = Rect::new(x, y, w, 64.0);
    if look.focused {
        r = r.scaled(1.06);
        ui.gfx.rect(r, 32.0, TEXT);
    } else {
        ui.gfx.rect(r.inset(-1.0), 33.0, Color(1.0, 1.0, 1.0, 0.10));
        ui.gfx.rect(r, 32.0, Color(0.3, 0.3, 0.33, 0.72));
    }
    let ink = if look.focused { BG } else { TEXT };
    ui.gfx.text(Font::SemiBold, 23.0, r.x + 30.0, r.y + r.h / 2.0 - 15.0, label, ink, None);
    w
}
