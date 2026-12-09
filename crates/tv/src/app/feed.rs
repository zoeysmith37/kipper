//! A feed: a hero for the focused card over its art, and under it a shelf showing one row at a time (Up/Down slide
//! the next row in). The home is a feed. Every card carries its own backdrop and logo (resolved down their fallback
//! chains by the Jellyfin side), so the hero never waits on a second lookup.

use std::time::{Duration, Instant};

use kipper_jf::model::{BACKDROP_WIDTH, Card, LOGO_WIDTH};

use crate::gfx::{Color, Font, Icon, Rect};
use crate::platform::Key;

use super::i18n::{Text, t};
use super::pointer::Spot;
use super::theme::*;
use super::worker::Command;
use super::ui::{Backdrop, CARD_PICTURE, HeroSize, HeroView, Shade, Ui, row_arrow_spots, row_scroll};

pub struct FeedRow {
    /// which row of the page's list this is (answers come by it, and rows that came back empty are dropped)
    pub index: usize,
    pub title: Text,
    pub cards: Option<Vec<Card>>,
    pub requested: bool,
    pub focus: usize,
    pub scroll: f32,
    /// the row couldn't load: how many times in a row, and when it's asked again
    failures: u32,
    retry_at: Option<Instant>,
}

impl FeedRow {
    pub fn new(title: Text) -> FeedRow {
        FeedRow { index: 0, title, cards: None, requested: false, focus: 0, scroll: 0.0, failures: 0, retry_at: None }
    }
}

/// How long after a failed load something is asked again: 3 s, doubling up to a minute.
pub fn retry_delay(failures: u32) -> Duration {
    (Duration::from_secs(3) * 2u32.saturating_pow(failures.saturating_sub(1).min(5))).min(Duration::from_secs(60))
}

pub enum FeedNav {
    Stay,
    /// Up from the first row
    Up,
    /// down past the last row
    Below,
    Open(Card),
    Back,
}

pub struct Feed {
    pub rows: Vec<FeedRow>,
    pub row: usize,
    /// vertical position, in rows, eased toward `row`
    row_pos: f32,
    backdrop: Backdrop,
    /// what the hero shows, and the focus waiting to settle into it
    hero: Option<Card>,
    pending: Option<(Card, Instant)>,
    /// when the hero last changed: a moment later the art around the focus loads
    preload_at: Option<Instant>,
    /// where the hero's text starts
    hero_top: f32,
}

/// Two rows in view under the hero: the focused one on top, the next below it.
const SHELF_TOP: f32 = 470.0;
const ROW_H: f32 = 302.0;
const ROWS_SHOWN: f32 = 2.0;
const CARD_X: f32 = 48.0;
/// Home's cards: smaller than elsewhere, so two rows and five and a bit across fit under the hero.
const HOME_CARD_W: f32 = 300.0;
const HOME_CARD_H: f32 = 169.0;
const HOME_STEP: f32 = 328.0;
/// Where the row's cards start under its title.
const CARDS_BELOW_TITLE: f32 = 46.0;
/// The rows stop here, short of the lane on the right where the track shows where on the page they are; the cards
/// fade out from FADE_FROM as they near it (so nothing slides under the track).
const ROWS_RIGHT: f32 = 1800.0;
const FADE_FROM: f32 = 1450.0;
const TRACK_W: f32 = 6.0;
const TRACK_X: f32 = 1920.0 - PAD - TRACK_W;

impl Feed {
    pub fn new(mut rows: Vec<FeedRow>, hero_top: f32) -> Feed {
        for (index, row) in rows.iter_mut().enumerate() {
            row.index = index;
        }
        Feed {
            rows,
            row: 0,
            row_pos: 0.0,
            backdrop: Backdrop::default(),
            hero: None,
            pending: None,
            preload_at: None,
            hero_top,
        }
    }

    pub fn focused(&self) -> Option<&Card> {
        let row = self.rows.get(self.row)?;
        row.cards.as_ref()?.get(row.focus)
    }

    /// Rows near the one in view that should load now (marked as asked); one that failed comes again once its
    /// retry is due.
    pub fn wanted(&mut self) -> Vec<usize> {
        self.wanted_at(Instant::now())
    }

    fn wanted_at(&mut self, now: Instant) -> Vec<usize> {
        let mut out = Vec::new();
        let end = (self.row + 3).min(self.rows.len());
        for position in self.row.saturating_sub(1)..end {
            let row = &mut self.rows[position];
            if !row.requested && row.retry_at.is_none_or(|at| now >= at) {
                row.requested = true;
                out.push(row.index);
            }
        }
        out
    }

    /// Rows that came back with nothing in them (no Continue watching yet) aren't shown.
    pub fn drop_empty(&mut self) {
        let focused = self.rows.get(self.row).map(|row| row.index);
        let before = self.rows.len();
        self.rows.retain(|row| row.cards.as_ref().is_none_or(|cards| !cards.is_empty()));
        if self.rows.len() != before {
            self.row = focused.and_then(|index| self.rows.iter().position(|row| row.index == index)).unwrap_or(0);
            self.row_pos = self.row as f32;
        }
    }

    /// The row's cards arrived.
    pub fn loaded(&mut self, index: usize, cards: Vec<Card>) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.index == index) {
            row.cards = Some(cards);
            row.failures = 0;
            row.retry_at = None;
        }
    }

    /// The row couldn't load: it's asked again later (while it's near the one in view).
    pub fn load_failed(&mut self, index: usize) {
        self.load_failed_at(index, Instant::now());
    }

    fn load_failed_at(&mut self, index: usize, now: Instant) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.index == index).filter(|row| row.cards.is_none()) {
            row.requested = false;
            row.failures += 1;
            row.retry_at = Some(now + retry_delay(row.failures));
        }
    }

    /// The pointer is on a card of the row in view (`spot.row`, `spot.index`).
    pub fn hover(&mut self, spot: Spot) {
        // the row below is in view too: the pointer on it moves there
        if spot.row != self.row && spot.row != self.row + 1 {
            return;
        }
        self.row = spot.row;
        if let Some(row) = self.rows.get_mut(spot.row) {
            let len = row.cards.as_ref().map_or(0, |cards| cards.len());
            row.focus = spot.index.min(len.saturating_sub(1));
        }
    }

    pub fn key(&mut self, key: Key) -> FeedNav {
        let Some(current) = self.rows.get(self.row) else {
            return match key {
                Key::Up => FeedNav::Up,
                Key::Back => FeedNav::Back,
                _ => FeedNav::Stay,
            };
        };
        let len = current.cards.as_ref().map(|c| c.len()).unwrap_or(0);
        match key {
            Key::Left => self.rows[self.row].focus = current.focus.saturating_sub(1),
            Key::Right => self.rows[self.row].focus = (current.focus + 1).min(len.saturating_sub(1)),
            Key::Up | Key::Down => {
                if key == Key::Up && self.row == 0 {
                    return FeedNav::Up;
                }
                let target = if key == Key::Up { self.row - 1 } else { self.row + 1 };
                if target >= self.rows.len() {
                    return FeedNav::Below;
                }
                // the card at the same place on screen in the other row
                let slot = current.focus as f32 - current.scroll / HOME_STEP;
                let other = &mut self.rows[target];
                let other_len = other.cards.as_ref().map(|c| c.len()).unwrap_or(0);
                let first = (other.scroll / HOME_STEP).round();
                other.focus = ((first + slot.round()).max(0.0) as usize).min(other_len.saturating_sub(1));
                self.row = target;
            }
            Key::Ok => {
                if let Some(card) = self.focused() {
                    return FeedNav::Open(card.clone());
                }
            }
            Key::Back => {
                if current.focus > 0 {
                    self.rows[self.row].focus = 0;
                } else if self.row > 0 {
                    self.row = 0;
                } else {
                    return FeedNav::Back;
                }
            }
            _ => {}
        }
        FeedNav::Stay
    }

    pub fn draw(&mut self, ui: &mut Ui, focused: bool) {
        // the hero follows the focus once it has rested a moment (at once the first time)
        let now = Instant::now();
        if let Some(card) = self.focused().cloned() {
            match &self.pending {
                _ if self.hero.is_none() => {
                    self.hero = Some(card);
                    self.preload_at = Some(now);
                }
                Some((waiting, _)) if waiting.id == card.id => {}
                _ if self.hero.as_ref().is_some_and(|h| h.id == card.id) => self.pending = None,
                _ => self.pending = Some((card, now)),
            }
        }
        if let Some((card, at)) = &self.pending
            && now.duration_since(*at) >= HERO_SETTLE
        {
            self.hero = Some(card.clone());
            self.pending = None;
            self.preload_at = Some(now);
        }
        // the hero's own picture gets the network first; then what's around it
        if self.preload_at.is_some_and(|at| now.duration_since(at) >= PRELOAD_AFTER) {
            self.preload_at = None;
            self.preload_around(ui);
        }

        let hero = self.hero.clone();
        // the card's own backdrop (an episode's is its series'); the card picture, smaller, stands in while it loads
        let wanted = hero.as_ref().and_then(|card| card.backdrop.clone().or(card.image.clone()));
        let preview = hero.as_ref().and_then(|card| card.image.clone());
        ui.backdrop(&mut self.backdrop, wanted, preview, &HOME_SHADE);

        match &hero {
            Some(card) => {
                let view = HeroView {
                    card,
                    logo: card.logo.as_deref(),
                    logo_known: true,
                    size: HeroSize::Home,
                    lines: 2,
                    width: 980.0,
                    // the resume line and the rows keep their place under it
                    max_bottom: SHELF_TOP - 64.0,
                };
                let bottom = ui.hero(PAD, self.hero_top, &view, 1.0);
                ui.resume_line(card, PAD, bottom + 22.0, 220.0, 1.0);
            }
            None => {
                let top = self.hero_top + 40.0;
                ui.skeleton(Rect::new(PAD, top, 560.0, 72.0), 12.0);
                ui.skeleton(Rect::new(PAD, top + 98.0, 420.0, 26.0), 8.0);
                for (index, w) in [780.0, 740.0, 520.0].iter().enumerate() {
                    ui.skeleton(Rect::new(PAD, top + 152.0 + index as f32 * 36.0, *w, 22.0), 6.0);
                }
            }
        }

        // the shelf: two rows in view, the focused one on top
        self.row_pos = approach(self.row_pos, self.row as f32, ui.dt, 14.0);
        ui.gfx.clip(Some(Rect::new(0.0, SHELF_TOP, ROWS_RIGHT, ROW_H * ROWS_SHOWN)));
        for (index, row) in self.rows.iter_mut().enumerate() {
            let y = SHELF_TOP + (index as f32 - self.row_pos) * ROW_H;
            if y <= SHELF_TOP - ROW_H || y >= SHELF_TOP + ROW_H * ROWS_SHOWN {
                continue;
            }
            let title_color = Color(0.96, 0.96, 0.97, 0.92);
            ui.gfx.text(Font::SemiBold, 28.0, PAD, y, &row.title.get(), title_color, Some(1400.0));
            let cards_y = y + CARDS_BELOW_TITLE;
            row.scroll = row_scroll(row.scroll, row.focus, 4, HOME_STEP, ui.dt);
            match &row.cards {
                None => {
                    for slot in 0..6 {
                        let x = CARD_X + slot as f32 * HOME_STEP;
                        ui.skeleton(Rect::new(x, cards_y, HOME_CARD_W, HOME_CARD_H), RADIUS);
                        ui.skeleton(Rect::new(x, cards_y + HOME_CARD_H + 22.0, HOME_CARD_W * 0.72, 20.0), 6.0);
                        ui.skeleton(Rect::new(x, cards_y + HOME_CARD_H + 54.0, HOME_CARD_W * 0.46, 16.0), 6.0);
                    }
                }
                Some(cards) if cards.is_empty() => {
                    ui.gfx.text(Font::SemiBold, 28.0, PAD, cards_y + 80.0, t("Empty"), DIM, None);
                }
                Some(cards) => {
                    let first = (row.scroll / HOME_STEP) as usize;
                    for (slot, card) in cards.iter().enumerate().skip(first.saturating_sub(1)).take(8) {
                        let x = CARD_X + slot as f32 * HOME_STEP - row.scroll;
                        let is_focus = focused && index == self.row && slot == row.focus;
                        if index == self.row || index == self.row + 1 {
                            ui.hit(Rect::new(x, cards_y, HOME_CARD_W, HOME_CARD_H + 84.0), Spot::new(0, index, slot));
                        }
                        ui.card(card, Rect::new(x, cards_y, HOME_CARD_W, HOME_CARD_H), is_focus, fade_toward_lane(x));
                    }
                    // pictures a card ahead load before they slide in
                    for card in cards.iter().skip(first + 6).take(2) {
                        if let Some(url) = &card.image {
                            ui.images.prefetch(ui.worker, url, CARD_PICTURE);
                        }
                    }

                }
            }
        }
        ui.gfx.clip(None);
        if let Some(row) = self.rows.get(self.row)
            && let Some(cards) = &row.cards
            && (self.row_pos - self.row as f32).abs() < 0.05
        {
            let (left, right) = row_arrow_spots(cards.len(), row.scroll, HOME_STEP, 5, 4);
            let spot = |index: usize| Spot::new(0, self.row, index);
            ui.row_arrows_to(SHELF_TOP + CARDS_BELOW_TITLE + HOME_CARD_H / 2.0, left.map(spot), right.map(spot), ROWS_RIGHT - 8.0);
        }
        self.draw_track(ui);
        // the cards of the rows above and below, before Up or Down slides them in
        for row in [self.row.checked_sub(1), Some(self.row + 1), Some(self.row + 2)].into_iter().flatten().filter_map(|i| self.rows.get(i)) {
            let first = (row.scroll / HOME_STEP) as usize;
            for card in row.cards.iter().flatten().skip(first.saturating_sub(1)).take(7) {
                if let Some(url) = &card.image {
                    ui.images.prefetch(ui.worker, url, CARD_PICTURE);
                }
            }
        }
    }

    /// Where on the page the rows in view are: a thin track in the lane right of them, as tall as the two rows'
    /// pictures, lit for the rows on screen (sliding with them), with a small chevron where there's more.
    fn draw_track(&self, ui: &mut Ui) {
        let rows = self.rows.len();
        if rows as f32 <= ROWS_SHOWN {
            return;
        }
        let (top, bottom) = track_span();
        let track = Rect::new(TRACK_X, top, TRACK_W, bottom - top);
        ui.gfx.rect(track, TRACK_W / 2.0, Color(0.96, 0.96, 0.97, 0.18));
        let (y, h) = track_thumb(self.row_pos, rows, track.h);
        ui.gfx.rect(Rect::new(TRACK_X, top + y, TRACK_W, h), TRACK_W / 2.0, TEXT);
        let ink = Color(0.96, 0.96, 0.97, 0.8);
        let mid = TRACK_X + TRACK_W / 2.0;
        if self.row > 0 {
            ui.gfx.icon_centered(Icon::ChevronUp, mid, top - 22.0, 20.0, ink);
        }
        if self.row + (ROWS_SHOWN as usize) < rows {
            ui.gfx.icon_centered(Icon::ChevronDown, mid, bottom + 22.0, 20.0, ink);
        }
    }

    /// What the focus can reach in a press or two, nearest first: right and left, the rows below and above (at the
    /// same place), then one further along the row, below and right, and two to the left.
    fn around(&self) -> Vec<&Card> {
        let at = |row: usize, column: isize| -> Option<&Card> {
            let cards = self.rows.get(row)?.cards.as_ref().filter(|c| !c.is_empty())?;
            cards.get((column.max(0) as usize).min(cards.len() - 1))
        };
        let Some(current) = self.rows.get(self.row) else { return Vec::new() };
        let column = current.focus as isize;
        // the column Up or Down lands on: the same place on screen
        let across = |row: usize| -> isize {
            let Some(other) = self.rows.get(row) else { return column };
            let slot = current.focus as f32 - current.scroll / HOME_STEP;
            ((other.scroll / HOME_STEP).round() + slot.round()).max(0.0) as isize
        };
        let (below, above) = (self.row + 1, self.row.checked_sub(1));
        let len = current.cards.as_ref().map_or(0, |c| c.len()) as isize;
        let along = |offset: isize| (0..len).contains(&(column + offset)).then(|| at(self.row, column + offset)).flatten();
        let mut list = vec![
            along(1),
            along(-1),
            at(below, across(below)),
            above.and_then(|row| at(row, across(row))),
            along(2),
            at(below, across(below) + 1),
            along(-2),
        ];
        let mut seen = std::collections::HashSet::new();
        list.retain(|card| card.is_some_and(|card| seen.insert(card.id.clone())));
        list.into_iter().flatten().collect()
    }

    /// The art of what's around the focus (the web app's preload): the nearest few decoded and on the GPU, so the
    /// hero shows them the moment the focus moves there; the rest only downloaded, a press away from that.
    fn preload_around(&self, ui: &mut Ui) {
        let mut downloads = Vec::new();
        for (index, card) in self.around().into_iter().enumerate() {
            let backdrop = card.backdrop.clone();
            if index < DECODED_AROUND {
                if let Some(url) = &backdrop {
                    ui.images.prefetch(ui.worker, url, BACKDROP_WIDTH);
                }
                if let Some(url) = &card.logo {
                    ui.images.prefetch(ui.worker, url, LOGO_WIDTH);
                }
            } else {
                downloads.extend([backdrop, card.logo.clone()].into_iter().flatten().filter(|url| !ui.images.is_ready(url)));
            }
        }
        ui.worker.send(Command::Download(downloads));
    }
}

/// The track's span: from the top of the upper row's pictures to the bottom of the lower row's.
fn track_span() -> (f32, f32) {
    (SHELF_TOP + CARDS_BELOW_TITLE, SHELF_TOP + ROW_H + CARDS_BELOW_TITLE + HOME_CARD_H)
}

/// The lit part of a track `track_h` long, for `rows` rows with the top one in view at `row_pos` (fractional while
/// it slides): its offset and length, kept inside the track (the last row alone in view lights the end).
fn track_thumb(row_pos: f32, rows: usize, track_h: f32) -> (f32, f32) {
    let rows = rows.max(1) as f32;
    let h = track_h * (ROWS_SHOWN / rows).min(1.0);
    let y = (track_h * row_pos / rows).clamp(0.0, track_h - h);
    (y, h)
}

/// A card's opacity by where its middle is: whole until FADE_FROM, gone by ROWS_RIGHT (so a card is invisible by the
/// time the lane's edge would cut it).
fn fade_toward_lane(x: f32) -> f32 {
    ((ROWS_RIGHT - (x + HOME_CARD_W / 2.0)) / (ROWS_RIGHT - FADE_FROM)).clamp(0.0, 1.0)
}

/// The hero follows the focus once it rests this long, so moving along a row doesn't redraw it on every press.
const HERO_SETTLE: Duration = Duration::from_millis(250);
/// The art around the hero loads this long after it changed: the hero's own picture gets the network first.
const PRELOAD_AFTER: Duration = Duration::from_millis(700);
/// Of what's around, how many get their art decoded and on the GPU (the rest is only downloaded).
const DECODED_AROUND: usize = 3;

/// The home backdrop's shading: dark on the left for the text, dark at the bottom for the shelf.
pub const HOME_SHADE: Shade = Shade {
    // 90deg: bg 92% at 0, 72% at 32%, 15% at 62%, 0 at 80%
    across: &[(0.0, 0.92), (0.32, 0.72), (0.62, 0.15), (0.80, 0.0)],
    // 180deg: 55% at 0, 0 at 18%, 0 at 40%, 86% at 60%, 100% at 76%
    down: &[(0.0, 0.55), (0.18, 0.0), (0.40, 0.0), (0.60, 0.86), (0.76, 1.0)],
};

/// A show or artist page's backdrop shading.
pub const DETAIL_SHADE: Shade = Shade {
    across: &[(0.0, 0.95), (0.34, 0.78), (0.66, 0.20), (0.82, 0.0)],
    down: &[(0.0, 0.35), (0.16, 0.0), (0.36, 0.0), (0.56, 0.90), (0.68, 1.0)],
};


#[cfg(test)]
mod tests {
    use super::*;

    fn feed(rows: usize) -> Feed {
        Feed::new((0..rows).map(|_| FeedRow::new(Text::Plain("row".into()))).collect(), 170.0)
    }

    #[test]
    fn a_row_that_failed_is_asked_again_later_not_never() {
        let mut feed = feed(3);
        let now = Instant::now();
        assert_eq!(feed.wanted_at(now), vec![0, 1, 2]);
        assert!(feed.wanted_at(now).is_empty(), "asked once");
        feed.load_failed_at(1, now);
        assert!(feed.wanted_at(now).is_empty(), "not straight away (no request storm)");
        assert_eq!(feed.wanted_at(now + retry_delay(1)), vec![1], "again once the retry is due");
        feed.load_failed_at(1, now);
        assert!(feed.wanted_at(now + retry_delay(1)).is_empty(), "the second wait is longer");
        assert_eq!(feed.wanted_at(now + retry_delay(2)), vec![1]);
        feed.loaded(1, Vec::new());
        assert!(feed.rows[1].cards.is_some());
        feed.load_failed_at(1, now);
        assert!(!feed.rows[1].requested || feed.rows[1].cards.is_some(), "a loaded row isn't unloaded by a late failure");
        assert!(feed.wanted_at(now + Duration::from_secs(3600)).is_empty());
    }

    #[test]
    fn retries_back_off_to_a_minute() {
        assert_eq!(retry_delay(1), Duration::from_secs(3));
        assert_eq!(retry_delay(2), Duration::from_secs(6));
        assert_eq!(retry_delay(20), Duration::from_secs(60));
    }

    #[test]
    fn the_pointer_on_the_row_below_moves_the_focus_there() {
        let mut feed = feed(3);
        for row in 0..3 {
            feed.loaded(row, (0..8).map(|i| Card { id: format!("{row}-{i}"), ..Default::default() }).collect());
        }
        feed.hover(Spot::new(0, 1, 3));
        assert_eq!((feed.row, feed.rows[1].focus), (1, 3), "the second row in view answers the pointer");
        feed.hover(Spot::new(0, 0, 2));
        assert_eq!(feed.row, 1, "the row scrolled out above doesn't");
    }

    #[test]
    fn the_track_lights_the_rows_in_view_and_stays_inside() {
        // ten rows, the first two in view: the top fifth
        assert_eq!(track_thumb(0.0, 10, 500.0), (0.0, 100.0));
        // rows 7 and 8 (0-based 6): from 60% down
        assert_eq!(track_thumb(6.0, 10, 500.0), (300.0, 100.0));
        // the last row alone in view: the end lit, not past it
        assert_eq!(track_thumb(9.0, 10, 500.0), (400.0, 100.0));
    }

    #[test]
    fn cards_fade_as_they_near_the_lane() {
        assert!(fade_toward_lane(1300.0) >= 1.0, "the fifth card across, whole");
        assert!((fade_toward_lane(1475.0) - 0.5).abs() < 1e-3, "half gone with its middle halfway through the fade");
        assert_eq!(fade_toward_lane(1650.0), 0.0, "gone before the edge cuts it");
    }
}

