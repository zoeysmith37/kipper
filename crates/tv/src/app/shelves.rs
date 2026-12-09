//! The Shelves view of Films and Series: a row for each genre, each a strip of posters that ends in "See all"
//! (the grid, filtered to that genre). A row asks for its posters only when it comes near the screen.

use kipper_jf::api::Browse;
use kipper_jf::model::Card;

use crate::gfx::{Color, Font, Rect};
use crate::platform::Key;

use super::i18n::t;
use super::pointer::{self, Spot};
use super::theme::*;
use super::ui::{Ui, poster_height};
use super::worker::{Command, Event, Query};

/// The pointer's area for a shelf's card (its row, and its place along it; the last is "See all").
pub const SHELF_AREA: u8 = 15;
/// Posters asked for on a shelf: what fits across, and some.
const PER_SHELF: usize = 16;
const ART_W: f32 = 168.0;
const STEP: f32 = ART_W + 26.0;
const TITLE_H: f32 = 58.0;
/// A shelf from the top of its title to the next one's.
const ROW_H: f32 = TITLE_H + ART_W * 1.5 + 84.0 + 18.0;
/// Where the posters fade out, at the screen's right edge.
const FADE_FROM: f32 = 1920.0 - 170.0;

struct Shelf {
    genre: String,
    key: u64,
    asked: bool,
    cards: Vec<Card>,
    total: Option<usize>,
    /// the focus along the shelf (cards, then "See all")
    focus: usize,
    scroll: f32,
}

pub enum ShelfNav {
    Stay,
    /// Up from the first shelf
    Up,
    /// Left from a shelf's first card: to the side bar
    Left,
    /// Down from the last shelf
    Below,
    Open(Card),
    /// "See all": the grid, filtered to the genre
    SeeAll(String),
}

#[derive(Default)]
pub struct Shelves {
    rows: Vec<Shelf>,
    pub row: usize,
    scroll: f32,
    target: f32,
    /// what the rows were made for: the genres and the filters around them
    made_for: Option<(Vec<String>, Browse)>,
}

impl Shelves {
    /// A shelf for each genre, filtered as the side bar says (the same genres and filters keep the shelves as they are).
    pub fn set(&mut self, genres: &[String], base: &Browse) {
        let wanted = (genres.to_vec(), base.clone());
        if self.made_for.as_ref() == Some(&wanted) {
            return;
        }
        self.made_for = Some(wanted);
        self.rows = genres
            .iter()
            .map(|genre| Shelf { genre: genre.clone(), key: super::worker::next_key(), asked: false, cards: Vec::new(), total: None, focus: 0, scroll: 0.0 })
            .collect();
        self.row = 0;
        self.scroll = 0.0;
        self.target = 0.0;
    }

    pub fn event(&mut self, event: &Event) -> bool {
        match event {
            Event::Grid { key, page, .. } => {
                let Some(shelf) = self.rows.iter_mut().find(|shelf| shelf.key == *key) else { return false };
                shelf.cards = page.cards.clone();
                shelf.total = Some(page.total);
                true
            }
            Event::GridFailed(key) => {
                let Some(shelf) = self.rows.iter_mut().find(|shelf| shelf.key == *key) else { return false };
                shelf.total = Some(0);
                true
            }
            Event::Favourite(id, on) => {
                for card in self.rows.iter_mut().flat_map(|shelf| shelf.cards.iter_mut()).filter(|card| card.id == *id) {
                    card.favourite = *on;
                }
                false
            }
            Event::Played(id, on) => {
                for card in self.rows.iter_mut().flat_map(|shelf| shelf.cards.iter_mut()).filter(|card| card.id == *id) {
                    card.watched = *on;
                }
                false
            }
            _ => false,
        }
    }

    pub fn focused(&self) -> Option<&Card> {
        let shelf = self.rows.get(self.row)?;
        shelf.cards.get(shelf.focus)
    }

    pub fn hover(&mut self, row: usize, index: usize) {
        if let Some(shelf) = self.rows.get_mut(row) {
            self.row = row;
            shelf.focus = index.min(shelf.cards.len());
        }
    }

    pub fn key(&mut self, key: Key) -> ShelfNav {
        let rows = self.rows.len();
        let Some(shelf) = self.rows.get_mut(self.row) else {
            return match key {
                Key::Up => ShelfNav::Up,
                Key::Left => ShelfNav::Left,
                _ => ShelfNav::Stay,
            };
        };
        // the cards, then "See all"
        let places = shelf.cards.len() + 1;
        match key {
            Key::Left if shelf.focus > 0 => shelf.focus -= 1,
            Key::Left => return ShelfNav::Left,
            Key::Right if shelf.focus + 1 < places => shelf.focus += 1,
            Key::Up if self.row == 0 => return ShelfNav::Up,
            Key::Up => self.row -= 1,
            Key::Down if self.row + 1 < rows => self.row += 1,
            Key::Down => return ShelfNav::Below,
            Key::PageUp => self.row = self.row.saturating_sub(2),
            Key::PageDown => self.row = (self.row + 2).min(rows - 1),
            Key::Ok => {
                return match shelf.cards.get(shelf.focus) {
                    Some(card) => ShelfNav::Open(card.clone()),
                    None => ShelfNav::SeeAll(shelf.genre.clone()),
                };
            }
            _ => {}
        }
        ShelfNav::Stay
    }

    pub fn draw(&mut self, ui: &mut Ui, x0: f32, top: f32, focused: bool) {
        let Some((_, base)) = self.made_for.clone() else { return };
        if self.rows.is_empty() {
            ui.text_centered(Font::SemiBold, 28.0, 960.0, top + 120.0, t("Nothing here yet"), DIM);
            return;
        }
        self.row = self.row.min(self.rows.len() - 1);
        let view_h = 1080.0 - top;
        // the scroll moves only as far as keeps the focused shelf in view
        let y = self.row as f32 * ROW_H;
        if y < self.target {
            self.target = y;
        }
        if y + ROW_H > self.target + view_h {
            self.target = y + ROW_H - view_h;
        }
        self.scroll = approach(self.scroll, pointer::follow(self.scroll, self.target), ui.dt, 14.0);
        ui.gfx.clip(Some(Rect::new(x0 - 24.0, top, 1920.0 - x0 + 24.0, view_h)));
        ui.gfx.fade_right(Some((FADE_FROM, 1920.0)));
        let fits = ((1920.0 - x0) / STEP).floor().max(1.0) as usize;
        let current = self.row;
        for (index, shelf) in self.rows.iter_mut().enumerate() {
            let y = top + 6.0 + index as f32 * ROW_H - self.scroll;
            if y + ROW_H < top - ROW_H || y > 1080.0 + ROW_H {
                continue;
            }
            if !shelf.asked {
                shelf.asked = true;
                let query = Query::Browse(Browse { genre: Some(shelf.genre.clone()), ..base.clone() });
                ui.worker.send(Command::Grid { key: shelf.key, query, start: 0, count: PER_SHELF });
            }
            if y > 1080.0 || y + ROW_H < top {
                continue;
            }
            ui.gfx.text(Font::SemiBold, 30.0, x0, y, &shelf.genre, TEXT, Some(900.0));
            if let Some(total) = shelf.total {
                let w = ui.gfx.measure(Font::SemiBold, 30.0, &shelf.genre).min(900.0);
                ui.gfx.text(Font::Regular, 22.0, x0 + w + 16.0, y + 7.0, &total.to_string(), MUTED, None);
            }
            // the shelf slides along to keep its focus in view, with a card to spare on the right
            let target = shelf.focus.saturating_sub(fits.saturating_sub(2)) as f32 * STEP;
            shelf.scroll = approach(shelf.scroll, target, ui.dt, 14.0);
            let art_y = y + TITLE_H;
            if shelf.total.is_none() {
                for i in 0..fits + 1 {
                    ui.skeleton(Rect::new(x0 + i as f32 * STEP, art_y, ART_W, ART_W * 1.5), RADIUS);
                }
                continue;
            }
            for (i, card) in shelf.cards.iter().enumerate() {
                let x = x0 + i as f32 * STEP - shelf.scroll;
                if x + ART_W < x0 - STEP || x > 1920.0 {
                    continue;
                }
                let r = Rect::new(x, art_y, ART_W, poster_height(Some(card), ART_W));
                ui.hit(Rect::new(x, art_y, ART_W, ART_W * 1.5 + 70.0), Spot::new(SHELF_AREA, index, i));
                ui.poster(card, r, focused && index == current && i == shelf.focus, &card_subtitle(card));
            }
            // "See all": a tile with the count, at the shelf's end
            let i = shelf.cards.len();
            let r = Rect::new(x0 + i as f32 * STEP - shelf.scroll, art_y, ART_W, ART_W * 1.5);
            ui.hit(r, Spot::new(SHELF_AREA, index, i));
            let lit = focused && index == current && shelf.focus == i;
            let tile = if lit { r.scaled(1.06) } else { r };
            if lit {
                ui.gfx.rect(tile, RADIUS, TEXT);
            } else {
                ui.gfx.ring(tile, RADIUS, 2.0, Color(1.0, 1.0, 1.0, 0.2));
            }
            let (ink, soft) = if lit { (BG, Color(BG.0, BG.1, BG.2, 0.7)) } else { (TEXT, MUTED) };
            ui.text_centered(Font::Bold, 26.0, tile.x + tile.w / 2.0, tile.y + tile.h / 2.0 - 30.0, t("See all"), ink);
            ui.text_centered(Font::Regular, 20.0, tile.x + tile.w / 2.0, tile.y + tile.h / 2.0 + 8.0, &titles_text(shelf.total.unwrap_or(0)), soft);
        }
        ui.gfx.fade_right(None);
        ui.gfx.clip(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kipper_jf::api::Page;

    fn shelves(cards: &[usize]) -> Shelves {
        let mut shelves = Shelves::default();
        let genres: Vec<String> = (0..cards.len()).map(|i| format!("g{i}")).collect();
        shelves.set(&genres, &Browse::default());
        for (row, count) in cards.iter().enumerate() {
            let list: Vec<Card> = (0..*count).map(|i| Card { id: format!("{row}-{i}"), ..Default::default() }).collect();
            let key = shelves.rows[row].key;
            shelves.event(&Event::Grid { key, start: 0, page: Page { total: count * 3, cards: list } });
        }
        shelves
    }

    #[test]
    fn a_shelf_ends_in_see_all_and_opens_the_genre() {
        let mut shelves = shelves(&[3, 5]);
        for _ in 0..10 {
            shelves.key(Key::Right);
        }
        assert!(matches!(shelves.key(Key::Ok), ShelfNav::SeeAll(genre) if genre == "g0"), "past the posters is See all");
        assert!(matches!(shelves.key(Key::Down), ShelfNav::Stay));
        assert!(matches!(shelves.key(Key::Ok), ShelfNav::Open(card) if card.id == "1-0"), "each shelf keeps its own place");
        assert!(matches!(shelves.key(Key::Down), ShelfNav::Below));
        shelves.key(Key::Up);
        assert!(matches!(shelves.key(Key::Up), ShelfNav::Up));
    }

    #[test]
    fn the_same_genres_and_filters_keep_the_shelves() {
        let mut shelves = shelves(&[3]);
        shelves.key(Key::Right);
        shelves.set(&["g0".to_string()], &Browse::default());
        assert!(shelves.focused().is_some_and(|card| card.id == "0-1"), "nothing asked again, nothing lost");
        shelves.set(&["g0".to_string()], &Browse { unwatched_only: true, ..Default::default() });
        assert!(shelves.focused().is_none(), "a new filter starts the shelves over");
    }
}
