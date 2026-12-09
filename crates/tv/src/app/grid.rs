//! The grid pages: Films and Series (a library switcher, sort and a filter over 2:3 posters), Music (albums, artists
//! or playlists as square covers), Favourites, Search (a field over the results), and the pages opened from a
//! library, a collection or an artist. A grid is seven posters a row and asks for pages of 50 as they come into view
//! (Speed first: ask for less, and only what's near).

use std::collections::HashSet;

use kipper_jf::api::{Browse, Sort};
use kipper_jf::model::{Card, Kind};

use crate::gfx::{Color, Font, Rect, Icon};
use crate::platform::Key;

use super::controls::{DROPDOWN_AREA, DropNav, Dropdown, FIELD_AREA, FieldNav, OPTION_AREA, PILL_AREA, PillRow, SearchField};
use super::i18n::{Text, t, tr};
use super::keyboard::KEY_AREA;
use super::pointer::{self, Spot};
use super::shelves::{SHELF_AREA, ShelfNav, Shelves};
use super::theme::*;
use super::worker::next_key;
use super::topbar::Tab;
use super::ui::{Ui, poster_height};
use super::worker::{Command, Event, Query};
use super::{Env, Nav, Page, State};

/// Cards asked for at once.
pub const PAGE: usize = 50;
/// The side bar: the page's title, its filters and its sort, always a Left away from the grid.
pub const SIDE_W: f32 = 340.0;
/// Where the grid starts, right of the side bar.
const GRID_X: f32 = PAD + SIDE_W + 36.0;
/// The A–Z rail, right of the grid.
const RAIL_W: f32 = 44.0;
const GRID_RIGHT: f32 = 1920.0 - PAD - RAIL_W - 44.0;
/// The pointer's area for a letter of the rail.
const RAIL_AREA: u8 = 14;
/// The pointer's area for a page number under the Pages view.
const PAGER_AREA: u8 = 16;
/// The side bar's controls: their height and the space between them.
const SIDE_ROW: f32 = 56.0;
const SIDE_GAP: f32 = 12.0;
/// Room under the art for the title and its line.
const TEXT_H: f32 = 84.0;
/// Room under the art for the title alone (the Pages view, where the posters are small).
const TITLE_H: f32 = 52.0;
/// Room above the first row, for the focused poster's growth.
const TOP_PAD: f32 = 24.0;
/// A letter's heading in the Sections view, and the space after its last row.
const SECTION_H: f32 = 76.0;
const SECTION_GAP: f32 = 18.0;
/// A row of the List view.
const LIST_ROW: f32 = 72.0;
/// Rows on a page of the Pages view.
const PAGE_ROWS: usize = 3;

/// The pointer's area for a grid's card.
pub const CARD_AREA: u8 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// 2:3 posters
    Poster,
    /// square covers (music)
    Square,
}

/// How a library is laid out: the side bar's View, remembered for each kind of library in the settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum View {
    /// one long wall of posters
    #[default]
    Grid,
    /// a heading for each letter (in A–Z order; otherwise a grid)
    Sections,
    /// three rows at a time, turned with P+ / P−
    Pages,
    /// a row for each genre (films and series)
    Shelves,
    /// compact rows with the details
    List,
}

impl View {
    pub const ALL: [View; 5] = [View::Grid, View::Sections, View::Pages, View::Shelves, View::List];

    pub fn key(self) -> &'static str {
        match self {
            View::Grid => "grid",
            View::Sections => "sections",
            View::Pages => "pages",
            View::Shelves => "shelves",
            View::List => "list",
        }
    }

    pub fn from_key(key: &str) -> View {
        View::ALL.into_iter().find(|view| view.key() == key).unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            View::Grid => t("Grid"),
            View::Sections => t("Sections"),
            View::Pages => t("Pages"),
            View::Shelves => t("Shelves"),
            View::List => t("List"),
        }
    }

    /// The views a kind of library offers ("films", "series", "music"): shelves need genres, which music lacks.
    pub fn offered(kind: &str) -> &'static [View] {
        if kind == "music" { &[View::Grid, View::Sections, View::Pages, View::List] } else { &View::ALL }
    }

    fn cols(self) -> usize {
        match self {
            View::Sections => 7,
            View::Pages => 9,
            View::List => 1,
            _ => 6,
        }
    }

    fn gap(self) -> f32 {
        match self {
            View::Sections => 26.0,
            View::Pages => 22.0,
            _ => 32.0,
        }
    }

    fn art_w(self) -> f32 {
        let cols = self.cols() as f32;
        (GRID_RIGHT - GRID_X - (cols - 1.0) * self.gap()) / cols
    }
}

/// A row of the grid as laid out: its first card, how many, where it sits (from the top of the list), and the
/// section it opens, if it opens one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    start: usize,
    len: usize,
    y: f32,
    opens: Option<usize>,
}

pub enum GridNav {
    Stay,
    /// Up from the first row
    Up,
    /// Left from the first column: to the side bar
    Left,
    /// Right from the last column: to the A–Z rail
    Right,
    Open(Card),
}

/// A list of cards, filled a page at a time and laid out as the View says.
pub struct CardGrid {
    key: u64,
    pub query: Query,
    shape: Shape,
    pub view: View,
    /// where each letter starts, in A–Z order (the Sections view): its first card and its letter
    pub sections: Vec<(usize, &'static str)>,
    slots: Vec<Option<Card>>,
    total: Option<usize>,
    asked: HashSet<usize>,
    pub focus: usize,
    scroll: f32,
    /// where the scroll is headed: it moves only as far as keeps the focus in view
    target: f32,
    failed: bool,
    /// the first page arrived since the last reset
    pub arrived: bool,
    /// rows in full view, as last drawn
    visible_rows: usize,
}

impl CardGrid {
    pub fn new(query: Query, shape: Shape) -> CardGrid {
        CardGrid {
            key: super::worker::next_key(),
            query,
            shape,
            view: View::Grid,
            sections: Vec::new(),
            slots: Vec::new(),
            total: None,
            asked: HashSet::new(),
            focus: 0,
            scroll: 0.0,
            target: 0.0,
            failed: false,
            arrived: false,
            visible_rows: 1,
        }
    }

    /// Starts over with another query (in the same view).
    pub fn reset(&mut self, query: Query, shape: Shape) {
        let view = self.view;
        *self = CardGrid::new(query, shape);
        self.view = view;
    }

    /// Lays the list out another way, the focus kept.
    pub fn set_view(&mut self, view: View) {
        if self.view != view {
            self.view = view;
            self.scroll = 0.0;
            self.target = 0.0;
        }
    }

    pub fn hover(&mut self, index: usize) {
        if index < self.len() {
            self.focus = index;
        }
    }

    fn cols(&self) -> usize {
        self.view.cols()
    }

    fn art_h(&self) -> f32 {
        let w = self.view.art_w();
        match self.shape {
            Shape::Poster => w * 1.5,
            Shape::Square => w,
        }
    }

    fn row_h(&self) -> f32 {
        match self.view {
            View::List => LIST_ROW,
            View::Pages => self.art_h() + TITLE_H + 12.0,
            _ => self.art_h() + TEXT_H + 20.0,
        }
    }

    /// The sections laid out, if the view has them and they're known: (first card, end, letter).
    fn runs(&self) -> Vec<(usize, usize, Option<usize>)> {
        let len = self.len();
        if self.view != View::Sections || self.sections.first().is_none_or(|(start, _)| *start != 0) {
            return vec![(0, len, None)];
        }
        let mut runs = Vec::new();
        for (i, (start, _)) in self.sections.iter().enumerate() {
            let end = self.sections.get(i + 1).map_or(len, |(next, _)| *next).min(len);
            if end > *start {
                runs.push((*start, end, Some(i)));
            }
        }
        // the server's counts and its list can disagree for a moment (something added): the rest goes in the last
        match runs.last_mut() {
            Some(last) if last.1 < len => last.1 = len,
            None => runs.push((0, len, None)),
            _ => {}
        }
        runs
    }

    /// The rows, top to bottom.
    fn lines(&self) -> Vec<Line> {
        let (cols, row_h) = (self.cols(), self.row_h());
        let mut lines = Vec::new();
        let mut y = 0.0;
        for (start, end, section) in self.runs() {
            if section.is_some() {
                y += SECTION_H;
            }
            let mut at = start;
            while at < end {
                let len = cols.min(end - at);
                lines.push(Line { start: at, len, y, opens: if at == start { section } else { None } });
                at += len;
                y += row_h;
            }
            if section.is_some() {
                y += SECTION_GAP;
            }
        }
        lines
    }

    /// The row a card is on.
    fn line_of(lines: &[Line], index: usize) -> usize {
        lines.partition_point(|line| line.start + line.len <= index).min(lines.len().saturating_sub(1))
    }

    /// The focus is on the last row (Down goes on, to what's under the list).
    pub fn on_last_line(&self) -> bool {
        let lines = self.lines();
        !lines.is_empty() && Self::line_of(&lines, self.focus) + 1 == lines.len()
    }

    /// The letter of the section the focus is in, if the list has sections.
    pub fn letter(&self) -> Option<&'static str> {
        if self.view != View::Sections {
            return None;
        }
        let at = self.sections.partition_point(|(start, _)| *start <= self.focus);
        self.sections.get(at.checked_sub(1)?).map(|(_, letter)| *letter)
    }

    /// The focus to the same column of row `to` (as near as that row has).
    fn go_to_line(&mut self, lines: &[Line], to: usize, col: usize) {
        if let Some(line) = lines.get(to) {
            self.focus = line.start + col.min(line.len - 1);
        }
    }

    /// The wheel: a row each notch (a page in the Pages view). `None` going up from the top: the wheel is Up there.
    pub fn wheel(&mut self, down: bool) -> Option<GridNav> {
        if self.len() == 0 {
            return None;
        }
        let lines = self.lines();
        let at = Self::line_of(&lines, self.focus);
        if !down && at == 0 {
            return None;
        }
        let key = match (self.view, down) {
            (View::Pages, true) => Key::PageDown,
            (View::Pages, false) => Key::PageUp,
            (_, true) => Key::Down,
            (_, false) => Key::Up,
        };
        self.key(key);
        Some(GridNav::Stay)
    }

    fn ask(&mut self, worker: &super::worker::Worker, page: usize) {
        if self.asked.insert(page) {
            worker.send(Command::Grid { key: self.key, query: self.query.clone(), start: page * PAGE, count: PAGE });
        }
    }

    pub fn event(&mut self, event: &Event) {
        match event {
            Event::Grid { key, start, page } if *key == self.key => {
                self.arrived = true;
                let total = page.total.max(start + page.cards.len());
                self.total = Some(total);
                if self.slots.len() < total {
                    self.slots.resize(total, None);
                }
                for (offset, card) in page.cards.iter().enumerate() {
                    if let Some(slot) = self.slots.get_mut(start + offset) {
                        *slot = Some(card.clone());
                    }
                }
            }
            Event::GridFailed(key) if *key == self.key => {
                self.failed = true;
                self.total.get_or_insert(0);
            }
            Event::Favourite(id, on) => {
                for card in self.slots.iter_mut().flatten().filter(|card| card.id == *id) {
                    card.favourite = *on;
                }
            }
            Event::Played(id, on) => {
                for card in self.slots.iter_mut().flatten().filter(|card| card.id == *id) {
                    card.watched = *on;
                    card.unplayed = if *on { Some(0) } else { card.unplayed };
                }
            }
            _ => {}
        }
    }

    pub fn len(&self) -> usize {
        self.total.unwrap_or(0)
    }

    pub fn focused(&self) -> Option<&Card> {
        self.slots.get(self.focus)?.as_ref()
    }

    pub fn key(&mut self, key: Key) -> GridNav {
        let len = self.len();
        if len == 0 {
            return if key == Key::Up { GridNav::Up } else { GridNav::Stay };
        }
        self.focus = self.focus.min(len - 1);
        let lines = self.lines();
        let at = Self::line_of(&lines, self.focus);
        let line = lines[at];
        let col = self.focus - line.start;
        // a page: the Pages view's three rows, else the rows in view
        let page = if self.view == View::Pages { PAGE_ROWS } else { self.visible_rows.max(1) };
        match key {
            Key::Left if col > 0 => self.focus -= 1,
            Key::Left => return GridNav::Left,
            Key::Right if col + 1 < line.len => self.focus += 1,
            Key::Right if col + 1 == self.cols() => return GridNav::Right,
            Key::Up if at == 0 => return GridNav::Up,
            Key::Up => self.go_to_line(&lines, at - 1, col),
            Key::Down if at + 1 < lines.len() => self.go_to_line(&lines, at + 1, col),
            Key::PageDown => {
                // a page on, onto the page's first row (the Pages view) or as many rows on; the last row from the last page
                let to = if self.view == View::Pages { (at / page + 1) * page } else { at + page };
                self.go_to_line(&lines, to.min(lines.len() - 1), col);
            }
            Key::PageUp => {
                let to = if self.view == View::Pages { (at / page).saturating_sub(1) * page } else { at.saturating_sub(page) };
                self.go_to_line(&lines, to, col);
            }
            Key::Ok => {
                if let Some(card) = self.focused() {
                    return GridNav::Open(card.clone());
                }
            }
            _ => {}
        }
        GridNav::Stay
    }

    /// Draws the list between `top` and `bottom`.
    pub fn draw(&mut self, ui: &mut Ui, top: f32, bottom: f32, focused: bool) {
        let (cols, gap, art_w, art_h, row_h) = (self.cols(), self.view.gap(), self.view.art_w(), self.art_h(), self.row_h());
        let x_of = |col: usize| GRID_X + col as f32 * (art_w + gap);
        let list = self.view == View::List;
        let view_top = top + TOP_PAD;
        if self.total.is_none() {
            self.ask(ui.worker, 0);
            for row in 0..(if list { 8 } else { 2 }) {
                let y = view_top + row as f32 * row_h;
                if list {
                    ui.skeleton(Rect::new(GRID_X, y, GRID_RIGHT - GRID_X, LIST_ROW - 8.0), 14.0);
                } else {
                    for col in 0..cols {
                        bone(ui, x_of(col), y, art_w, art_h);
                    }
                }
            }
            return;
        }
        let len = self.len();
        if len == 0 {
            let text = if self.failed { t("Couldn’t load") } else { t("Nothing here yet") };
            ui.text_centered(Font::SemiBold, 28.0, 960.0, top + 120.0, text, DIM);
            return;
        }
        self.focus = self.focus.min(len - 1);
        let lines = self.lines();
        let at = Self::line_of(&lines, self.focus);
        let pages = self.view == View::Pages;
        let view_h = if pages { PAGE_ROWS as f32 * row_h } else { bottom - view_top };
        self.visible_rows = ((view_h / row_h).floor() as usize).max(1);
        // the scroll moves only as far as keeps the focused row (and its heading) in view; a page at a time in Pages
        let target = if pages {
            lines[at / PAGE_ROWS * PAGE_ROWS].y
        } else {
            let line = lines[at];
            let above = if line.opens.is_some() { SECTION_H } else { 0.0 };
            let mut target = self.target;
            if line.y - above < target {
                target = line.y - above;
            }
            if line.y + row_h > target + view_h {
                target = line.y + row_h - view_h;
            }
            target.max(0.0)
        };
        self.target = target;
        self.scroll = approach(self.scroll, pointer::follow(self.scroll, target), ui.dt, 14.0);
        let clip_h = if pages { TOP_PAD + view_h } else { bottom - top };
        ui.gfx.clip(Some(Rect::new(GRID_X - 24.0, top, GRID_RIGHT - GRID_X + 48.0, clip_h)));
        let first = lines.partition_point(|line| line.y + row_h < self.scroll);
        let mut last = first;
        for (index_of_line, line) in lines.iter().enumerate().skip(first) {
            let y = view_top + line.y - self.scroll;
            if y - SECTION_H > top + clip_h {
                break;
            }
            last = index_of_line;
            if let Some(section) = line.opens {
                self.draw_heading(ui, section, y - SECTION_H);
            }
            for col in 0..line.len {
                let index = line.start + col;
                let card = self.slots.get(index).and_then(|slot| slot.clone());
                let is_focus = focused && index == self.focus;
                if list {
                    let r = Rect::new(GRID_X, y, GRID_RIGHT - GRID_X, LIST_ROW - 8.0);
                    ui.hit(r, Spot::new(CARD_AREA, 0, index));
                    list_row(ui, card.as_ref(), r, is_focus, index % 2 == 1, self.shape);
                    if card.is_none() {
                        self.ask(ui.worker, index / PAGE);
                    }
                    continue;
                }
                let x = x_of(col);
                ui.hit(Rect::new(x, y, art_w, row_h - 20.0), Spot::new(CARD_AREA, 0, index));
                match card {
                    Some(card) => {
                        let h = if self.shape == Shape::Square { art_w } else { poster_height(Some(&card), art_w) };
                        let subtitle = if pages { String::new() } else { card_subtitle(&card) };
                        ui.poster(&card, Rect::new(x, y, art_w, h), is_focus, &subtitle);
                    }
                    None => {
                        self.ask(ui.worker, index / PAGE);
                        bone(ui, x, y, art_w, art_h);
                    }
                }
            }
        }
        // the next page is asked for a few rows before it's needed, so scrolling never meets blank cards
        if let Some(ahead) = lines.get((last + 4).min(lines.len() - 1)) {
            let ahead = ahead.start + ahead.len - 1;
            if self.slots.get(ahead).is_none_or(|slot| slot.is_none()) {
                self.ask(ui.worker, ahead / PAGE);
            }
        }
        // the next rows' pictures load before they scroll in
        let after = lines.get(last + 1).map_or(len, |line| line.start);
        for card in self.slots.iter().skip(after).take(cols * 2).flatten() {
            if let Some(url) = card.poster.as_ref().or(card.image.as_ref()) {
                ui.images.prefetch(ui.worker, url, kipper_jf::model::POSTER_WIDTH);
            }
        }
        ui.gfx.clip(None);
        if pages {
            self.draw_pager(ui, &lines, at, view_top + view_h + 8.0);
        }
    }

    /// A letter's heading: the letter, how many start with it, and a rule across.
    fn draw_heading(&self, ui: &mut Ui, section: usize, y: f32) {
        let Some((start, letter)) = self.sections.get(section) else { return };
        let end = self.sections.get(section + 1).map_or(self.len(), |(next, _)| *next);
        ui.gfx.text(Font::Bold, 40.0, GRID_X, y + 6.0, letter, TEXT, None);
        let w = ui.gfx.measure(Font::Bold, 40.0, letter);
        ui.gfx.text(Font::Regular, 22.0, GRID_X + w + 18.0, y + 22.0, &titles_text(end.saturating_sub(*start)), MUTED, None);
        ui.gfx.rect(Rect::new(GRID_X, y + 62.0, GRID_RIGHT - GRID_X, 1.5), 0.0, Color(1.0, 1.0, 1.0, 0.12));
    }

    /// Under the Pages view, apart from the posters by a rule: what's shown, the page numbers, and the keys to turn.
    fn draw_pager(&self, ui: &mut Ui, lines: &[Line], at: usize, y: f32) {
        let len = self.len();
        let pages = lines.len().div_ceil(PAGE_ROWS);
        let page = at / PAGE_ROWS;
        ui.gfx.rect(Rect::new(GRID_X, y, GRID_RIGHT - GRID_X, 1.5), 0.0, Color(1.0, 1.0, 1.0, 0.14));
        let mid = y + 20.0 + 22.0;
        let first = lines[page * PAGE_ROWS].start;
        let shown = lines.get((page + 1) * PAGE_ROWS).map_or(len, |line| line.start);
        ui.gfx.text(Font::Regular, 22.0, GRID_X, mid - 14.0, &tr!("{}–{} of {}", first + 1, shown, len), MUTED, None);
        // 1 … 4 5 [6] 7 8 … 18
        let mut numbers: Vec<Option<usize>> = Vec::new();
        for p in 0..pages {
            let near = p + 2 >= page && p <= page + 2;
            if p == 0 || p + 1 == pages || near {
                numbers.push(Some(p));
            } else if numbers.last().is_some_and(|n| n.is_some()) {
                numbers.push(None);
            }
        }
        let sizes: Vec<f32> = numbers.iter().map(|n| n.map_or(30.0, |p| (ui.gfx.measure(Font::SemiBold, 22.0, &(p + 1).to_string()) + 28.0).max(48.0))).collect();
        let total: f32 = sizes.iter().sum::<f32>() + 6.0 * (sizes.len() as f32 - 1.0);
        let mut x = GRID_X + (GRID_RIGHT - GRID_X - total) / 2.0;
        for (number, w) in numbers.iter().zip(sizes) {
            let r = Rect::new(x, mid - 24.0, w, 48.0);
            match number {
                Some(p) => {
                    ui.hit(r, Spot::new(PAGER_AREA, 0, *p));
                    let ink = if *p == page {
                        ui.gfx.rect(r, 24.0, TEXT);
                        BG
                    } else {
                        MUTED
                    };
                    ui.text_centered(Font::SemiBold, 22.0, r.x + w / 2.0, r.y + 12.0, &(p + 1).to_string(), ink);
                }
                None => ui.text_centered(Font::SemiBold, 22.0, r.x + w / 2.0, r.y + 10.0, "…", DIM),
            }
            x += w + 6.0;
        }
        // the keys that turn the page, as a keycap
        let keys = if cfg!(webos) { "P+ / P−" } else { "PgUp / PgDn" };
        let hint = t("turn the page");
        let hint_w = ui.gfx.measure(Font::Regular, 22.0, hint);
        let cap_w = ui.gfx.measure(Font::Bold, 20.0, keys) + 24.0;
        let cap_x = GRID_RIGHT - hint_w - 12.0 - cap_w;
        ui.gfx.ring(Rect::new(cap_x, mid - 18.0, cap_w, 36.0), 8.0, 1.5, Color(1.0, 1.0, 1.0, 0.4));
        ui.gfx.text(Font::Bold, 20.0, cap_x + 12.0, mid - 12.0, keys, TEXT, None);
        ui.gfx.text(Font::Regular, 22.0, GRID_RIGHT - hint_w, mid - 14.0, hint, MUTED, None);
    }

    /// Goes to the first card of a page of the Pages view.
    pub fn go_to_page(&mut self, page: usize) {
        let lines = self.lines();
        if let Some(line) = lines.get(page * PAGE_ROWS) {
            self.focus = line.start;
        }
    }
}

/// A poster's place while it loads: the BlurHash isn't known yet, so a pulse.
fn bone(ui: &mut Ui, x: f32, y: f32, w: f32, art_h: f32) {
    ui.skeleton(Rect::new(x, y, w, art_h), RADIUS);
    ui.skeleton(Rect::new(x, y + art_h + 22.0, w * 0.72, 20.0), 6.0);
    ui.skeleton(Rect::new(x, y + art_h + 52.0, w * 0.46, 16.0), 6.0);
}

/// A row of the List view: the art small, the title, who made it (or its genres), the year, and what's left to watch.
fn list_row(ui: &mut Ui, card: Option<&Card>, r: Rect, focused: bool, stripe: bool, shape: Shape) {
    if focused {
        ui.gfx.rect(r, 14.0, TEXT);
    } else if stripe {
        ui.gfx.rect(r, 14.0, Color(1.0, 1.0, 1.0, 0.035));
    }
    let art_h = r.h - 12.0;
    let art_w = if shape == Shape::Square { art_h } else { art_h / 1.5 };
    let art = Rect::new(r.x + 14.0 + (art_h - art_w) / 2.0, r.y + 6.0, art_w, art_h);
    let Some(card) = card else {
        ui.skeleton(art, 8.0);
        ui.skeleton(Rect::new(r.x + art_h + 40.0, r.y + r.h / 2.0 - 10.0, 360.0, 20.0), 6.0);
        return;
    };
    ui.picture_blurred(card.poster.as_deref().or(card.image.as_deref()), card.blur.as_deref(), art, 8.0, 1.0, kipper_jf::model::POSTER_WIDTH);
    let (ink, soft) = if focused { (BG, Color(BG.0, BG.1, BG.2, 0.7)) } else { (TEXT, MUTED) };
    let x = r.x + 14.0 + art_h + 26.0;
    let rest = r.x + r.w - 20.0 - x;
    let (title_w, by_w, year_w) = (rest * 0.44, rest * 0.30, rest * 0.10);
    let text_y = r.y + r.h / 2.0 - 14.0;
    ui.gfx.text(Font::SemiBold, 25.0, x, text_y - 1.0, &card.title.replace('\n', " "), ink, Some(title_w - 24.0));
    let by = card.artist.clone().unwrap_or_else(|| card.genres.iter().take(2).cloned().collect::<Vec<_>>().join(", "));
    ui.gfx.text(Font::Regular, 22.0, x + title_w, text_y + 1.0, &by, soft, Some(by_w - 24.0));
    if let Some(year) = card.year {
        ui.gfx.text(Font::Regular, 22.0, x + title_w + by_w, text_y + 1.0, &year.to_string(), soft, None);
    }
    let end_x = x + title_w + by_w + year_w;
    let end_w = rest - title_w - by_w - year_w;
    if let Some(count) = card.unplayed.filter(|n| *n > 0) {
        ui.gfx.text(Font::SemiBold, 22.0, end_x, text_y + 1.0, &tr!("{} unwatched", count), if focused { ink } else { ACCENT }, Some(end_w));
    } else if card.watched {
        ui.gfx.icon(Icon::Check, end_x, text_y + 1.0, 24.0, soft);
        ui.gfx.text(Font::Regular, 22.0, end_x + 34.0, text_y + 1.0, t("Watched"), soft, Some(end_w - 34.0));
    }
}

/// The sections from each letter's count of the names before it ("#" first, at 0): (first card, letter), for the
/// letters that have something.
fn sections_of(before: &[usize], total: usize) -> Vec<(usize, &'static str)> {
    let mut sections = Vec::new();
    for (index, start) in before.iter().enumerate() {
        let end = before.get(index + 1).copied().unwrap_or(total);
        if end > *start {
            sections.push((*start, LETTERS[index]));
        }
    }
    sections
}

/// How many places the counts split a list at (counts asked in the wrong case all come back the same).
fn splits(before: &[usize]) -> usize {
    before.windows(2).filter(|pair| pair[1] != pair[0]).count()
}

/// How long the focus rests on a title before its backdrop is asked for.
const BACKDROP_SETTLE: std::time::Duration = std::time::Duration::from_millis(250);

/// What a grid page is.
#[derive(Clone, Debug, PartialEq)]
enum Kind2 {
    /// Films or Series: a library switcher, sort and a filter
    Catalog { types: &'static str, collection: &'static str },
    /// Music: albums, artists or playlists
    Music,
    Favourites,
    Search,
    /// a library, collection, playlist or artist opened from a card
    Folder { title: String, browse: Browse, shape: Shape },
    /// an artist: their albums, Play all / Shuffle / Instant mix, and their backdrop
    Artist { card: Card, browse: Browse },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    /// a letter of the A–Z rail
    Rail(usize),
    /// the field (Search) or a dropdown, by place in the header
    Header(usize),
    Pills,
    Grid,
}

pub struct GridPage {
    kind: Kind2,
    zone: Zone,
    grid: CardGrid,
    field: SearchField,
    sort: Dropdown,
    /// a catalog's library (after "All libraries"), genre (after "All genres") and starting letter
    library: Dropdown,
    genre: Dropdown,
    unwatched: bool,
    pills: PillRow,
    libraries: Vec<Card>,
    libraries_key: u64,
    genres: Vec<String>,
    genres_key: u64,
    /// the library the genres were asked for
    genres_for: Option<Option<String>>,
    /// how many of the catalog are unwatched, and for which query
    unwatched_key: u64,
    unwatched_count: Option<usize>,
    /// the count last shown, kept while a new filter's is on its way (so the side bar doesn't jump)
    shown_count: Option<usize>,
    counted: Option<Query>,
    started: bool,
    /// focus moves into the grid once the first page arrives
    grab: bool,
    /// the side bar's place the focus left it from, to go back to
    side_return: usize,
    /// the rail's letter last chosen, and the key of the count asked for it
    rail_focus: usize,
    rail_key: u64,
    /// how the list is laid out, the choices this page offers, and the one the settings had when last looked at
    view: View,
    views: Vec<View>,
    view_menu: Dropdown,
    view_loaded: Option<View>,
    shelves: Shelves,
    /// the Sections view's letters: a count of the names before each (as capitals, then small letters), for the
    /// list they were asked for (its key: a list made again, even with the same filters, asks again)
    letter_keys: Vec<u64>,
    letter_counts: Vec<Option<usize>>,
    sections_for: Option<u64>,
    /// the focused title and since when (its backdrop shows once the focus rests), and the backdrop shown
    backdrop_focus: Option<(String, std::time::Instant)>,
    backdrop_shown: Option<(Option<String>, Option<String>)>,
    /// the server's sort names compare as small letters (learnt from the counts): the rail asks that way too
    small_names: bool,
}

const SORTS: [(Text, Sort); 4] = [
    (Text::Key("A–Z"), Sort::Name),
    (Text::Key("Recently added"), Sort::DateAdded),
    (Text::Key("Release date"), Sort::Released),
    (Text::Key("Rating"), Sort::Rating),
];
/// The A–Z rail: "#" (the top), then the letters.
const LETTERS: [&str; 27] =
    ["#", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z"];

/// The controls along a grid's header, left to right.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HeaderItem {
    Field,
    PlayAll,
    Shuffle,
    Mix,
    Library,
    Sort,
    Unwatched,
    Genre,
    View,
}
const MUSIC_PILLS: [(Text, &str); 3] =
    [(Text::Key("Albums"), "MusicAlbum"), (Text::Key("Artists"), "MusicArtist"), (Text::Key("Playlists"), "Playlist")];
const FAVOURITE_PILLS: [(Text, &str); 4] = [
    (Text::Key("All"), "Movie,Series,MusicAlbum,MusicArtist,BoxSet,Playlist"),
    (Text::Key("Films"), "Movie"),
    (Text::Key("Series"), "Series"),
    (Text::Key("Music"), "MusicAlbum,MusicArtist,Audio"),
];
const SEARCH_TYPES: &str = "Movie,Series,Episode,MusicAlbum,MusicArtist,Audio,BoxSet,Playlist";

impl GridPage {
    fn base(kind: Kind2, pills: Vec<Text>) -> GridPage {
        let mut page = GridPage {
            kind,
            zone: Zone::Grid,
            side_return: 0,
            rail_focus: 0,
            rail_key: 0,
            grid: CardGrid::new(Query::Browse(Browse::default()), Shape::Poster),
            field: SearchField::new(900.0),
            sort: Dropdown::new(SORTS.iter().map(|(name, _)| name.clone()).collect(), 0, 300.0),
            library: Dropdown::new(vec![Text::Key("All libraries")], 0, 300.0),
            genre: Dropdown::new(vec![Text::Key("All genres")], 0, 280.0),
            unwatched: false,
            pills: PillRow::new(pills),
            libraries: Vec::new(),
            libraries_key: 0,
            genres: Vec::new(),
            genres_key: super::worker::next_key(),
            genres_for: None,
            unwatched_key: super::worker::next_key(),
            unwatched_count: None,
            shown_count: None,
            counted: None,
            started: false,
            grab: true,
            view: View::Grid,
            views: Vec::new(),
            view_menu: Dropdown::new(Vec::new(), 0, 300.0),
            view_loaded: None,
            shelves: Shelves::default(),
            letter_keys: Vec::new(),
            letter_counts: Vec::new(),
            sections_for: None,
            backdrop_focus: None,
            backdrop_shown: None,
            small_names: false,
        };
        if let Some(kind) = page.view_kind() {
            page.views = View::offered(kind).to_vec();
        }
        let (query, shape) = page.query();
        page.grid = CardGrid::new(query, shape);
        page
    }

    /// The page for a tab.
    pub fn tab(tab: Tab) -> GridPage {
        match tab {
            Tab::Movies => GridPage::base(Kind2::Catalog { types: "Movie", collection: "movies" }, Vec::new()),
            Tab::Series => GridPage::base(Kind2::Catalog { types: "Series", collection: "tvshows" }, Vec::new()),
            Tab::Music => GridPage::base(Kind2::Music, MUSIC_PILLS.iter().map(|(name, _)| name.clone()).collect()),
            Tab::Favourites => GridPage::base(Kind2::Favourites, FAVOURITE_PILLS.iter().map(|(name, _)| name.clone()).collect()),
            _ => {
                let mut page = GridPage::base(Kind2::Search, Vec::new());
                page.zone = Zone::Header(0);
                page
            }
        }
    }

    /// A page for a card that holds other things: a library, a collection, a playlist, an artist.
    pub fn folder(card: &Card) -> GridPage {
        let (types, recursive, shape) = match (card.kind, card.collection.as_deref()) {
            (Kind::Library, Some("movies")) => ("Movie", true, Shape::Poster),
            (Kind::Library, Some("tvshows")) => ("Series", true, Shape::Poster),
            (Kind::Library, Some("music")) => ("MusicAlbum", true, Shape::Square),
            (Kind::Library, Some("boxsets")) => ("BoxSet", false, Shape::Poster),
            (Kind::Library, Some("playlists")) => ("Playlist", false, Shape::Square),
            (Kind::Playlist, _) => ("", false, Shape::Square),
            (Kind::Artist, _) => ("MusicAlbum", true, Shape::Square),
            (Kind::Person, _) => ("Movie,Series", true, Shape::Poster),
            _ => ("", false, Shape::Poster),
        };
        let browse = Browse {
            types: types.into(),
            parent: (!matches!(card.kind, Kind::Artist | Kind::Person)).then(|| card.id.clone()),
            person: (card.kind == Kind::Person).then(|| card.id.clone()),
            artist: (card.kind == Kind::Artist).then(|| card.id.clone()),
            recursive,
            ..Default::default()
        };
        if card.kind == Kind::Artist {
            return GridPage::base(Kind2::Artist { card: card.clone(), browse }, Vec::new());
        }
        GridPage::base(Kind2::Folder { title: card.title.clone(), browse, shape }, Vec::new())
    }

    /// The query the controls make, and the shape its cards are.
    fn query(&self) -> (Query, Shape) {
        let sort = SORTS[self.sort.selected.min(SORTS.len() - 1)].1;
        let pill = self.pills.selected;
        match &self.kind {
            Kind2::Catalog { types, .. } => {
                let browse = Browse {
                    types: (*types).into(),
                    parent: self.library_id(),
                    sort,
                    unwatched_only: self.unwatched,
                    genre: self.genre.selected.checked_sub(1).and_then(|i| self.genres.get(i)).cloned(),
                    search: self.filter(),
                    recursive: true,
                    ..Default::default()
                };
                (Query::Browse(browse), Shape::Poster)
            }
            Kind2::Music => {
                let browse = Browse { types: MUSIC_PILLS[pill.min(2)].1.into(), sort, search: self.filter(), recursive: true, ..Default::default() };
                (Query::Browse(browse), Shape::Square)
            }
            Kind2::Favourites => {
                let browse = Browse { types: FAVOURITE_PILLS[pill.min(3)].1.into(), sort, search: self.filter(), favourites_only: true, recursive: true, ..Default::default() };
                (Query::Browse(browse), if pill == 3 { Shape::Square } else { Shape::Poster })
            }
            Kind2::Search => {
                let search = Some(self.field.applied.trim().to_string()).filter(|s| !s.is_empty());
                (Query::Browse(Browse { types: SEARCH_TYPES.into(), search, recursive: true, ..Default::default() }), Shape::Poster)
            }
            Kind2::Folder { browse, shape, .. } => (Query::Browse(Browse { sort, search: self.filter(), ..browse.clone() }), *shape),
            Kind2::Artist { browse, .. } => (Query::Browse(Browse { sort, search: self.filter(), ..browse.clone() }), Shape::Square),
        }
    }

    /// The kind of library this is, for the layout remembered for it: films, series or music.
    fn view_kind(&self) -> Option<&'static str> {
        let types = match &self.kind {
            Kind2::Catalog { types, .. } => *types,
            Kind2::Music => "MusicAlbum",
            Kind2::Folder { browse, .. } => browse.types.as_str(),
            _ => "",
        };
        match types {
            "Movie" => Some("films"),
            "Series" => Some("series"),
            "MusicAlbum" => Some("music"),
            _ => None,
        }
    }

    /// Lays the list out another way.
    fn apply_view(&mut self, view: View) {
        self.view = view;
        self.view_menu.selected = self.views.iter().position(|v| *v == view).unwrap_or(0);
        self.grid.set_view(if view == View::Shelves { View::Grid } else { view });
    }

    /// The View list's choice, taken and remembered for this kind of library.
    fn view_chosen(&mut self, env: &mut Env) {
        let chosen = self.views.get(self.view_menu.selected).copied().unwrap_or_default();
        if chosen == self.view {
            return;
        }
        self.apply_view(chosen);
        if let Some(kind) = self.view_kind() {
            env.state.settings.set_view(kind, chosen);
            env.state.settings.save();
            self.view_loaded = Some(chosen);
        }
    }

    /// The shelves are what's shown: the Shelves view, and genres to make them of (else it's the grid).
    fn shelves_live(&self) -> bool {
        self.view == View::Shelves && !self.genres.is_empty()
    }

    /// The Sections view's letters, asked for again when the list changes: how many names come before each.
    fn ask_letters(&mut self, worker: &super::worker::Worker) {
        if self.view != View::Sections || !self.rail_shown() || self.sections_for == Some(self.grid.key) {
            return;
        }
        self.sections_for = Some(self.grid.key);
        let letters = LETTERS.len();
        self.letter_keys = (0..letters * 2).map(|_| next_key()).collect();
        self.letter_counts = vec![None; letters * 2];
        self.letter_counts[0] = Some(0);
        self.letter_counts[letters] = Some(0);
        // Jellyfin keeps sort names in small letters, and a server may compare them by case: both are asked, and the
        // counts that split the list are the ones kept
        if let Query::Browse(browse) = self.grid.query.clone() {
            for (index, letter) in LETTERS.iter().enumerate().skip(1) {
                for (at, name) in [(index, letter.to_string()), (letters + index, letter.to_lowercase())] {
                    let counting = Browse { name_before: Some(name), ..browse.clone() };
                    worker.send(Command::Grid { key: self.letter_keys[at], query: Query::Browse(counting), start: 0, count: 1 });
                }
            }
        }
    }

    /// A letter's count came: once every letter's has, the sections are known.
    fn letter_counted(&mut self, index: usize, before: usize) {
        self.letter_counts[index] = Some(before);
        self.place_sections();
    }

    /// The sections, once every letter's count and the list's length (from its first page) are known: either can
    /// come last.
    fn place_sections(&mut self) {
        if self.sections_for != Some(self.grid.key) {
            return;
        }
        let Some(total) = self.grid.total else { return };
        if let Some(counts) = self.letter_counts.iter().copied().collect::<Option<Vec<usize>>>() {
            let (capitals, small) = counts.split_at(LETTERS.len());
            self.small_names = splits(small) > splits(capitals);
            self.grid.sections = sections_of(if self.small_names { small } else { capitals }, total);
        }
    }

    /// The A–Z rail down the right: "#" then the letters, the focused one lit.
    fn draw_rail(&self, ui: &mut Ui, focused: bool) {
        let (top, bottom) = (140.0, 1060.0);
        let step = (bottom - top) / LETTERS.len() as f32;
        let x = 1920.0 - PAD - RAIL_W;
        let in_rail = match self.zone {
            Zone::Rail(i) if focused => Some(i),
            _ => None,
        };
        ui.gfx.rect(Rect::new(x, top - 8.0, RAIL_W, bottom - top + 16.0), RAIL_W / 2.0, Color(1.0, 1.0, 1.0, if in_rail.is_some() { 0.08 } else { 0.04 }));
        // the Sections view's letter in view, softly
        let current = self.grid.letter().and_then(|letter| LETTERS.iter().position(|l| *l == letter));
        for (index, letter) in LETTERS.iter().enumerate() {
            let cy = top + step * (index as f32 + 0.5);
            let r = Rect::new(x, cy - step / 2.0, RAIL_W, step);
            ui.hit(r, Spot::new(RAIL_AREA, 0, index));
            let lit = in_rail == Some(index);
            let soft = in_rail.is_none() && current == Some(index);
            if lit {
                ui.gfx.rect(Rect::new(x + 4.0, cy - 16.0, RAIL_W - 8.0, 32.0), 16.0, TEXT);
            } else if soft {
                ui.gfx.rect(Rect::new(x + 4.0, cy - 16.0, RAIL_W - 8.0, 32.0), 16.0, Color(1.0, 1.0, 1.0, 0.18));
            }
            let ink = if lit { BG } else if in_rail.is_some() || soft { TEXT } else { MUTED };
            ui.text_centered(Font::SemiBold, 19.0, x + RAIL_W / 2.0, cy - 12.0, letter, ink);
        }
    }

    /// The side bar's search box, as typed (the list narrows to names with it in).
    fn filter(&self) -> Option<String> {
        Some(self.field.applied.trim().to_string()).filter(|s| !s.is_empty())
    }

    /// The rail shows while the list is in name order (where "the first one starting with M" means something).
    fn rail_shown(&self) -> bool {
        self.kind != Kind2::Search && self.view != View::Shelves && SORTS[self.sort.selected.min(SORTS.len() - 1)].1 == Sort::Name
    }

    /// Goes to the first item starting with the rail's letter `index` ("#" is the top): the server counts the
    /// names before that letter, and that's its place.
    fn jump_to_letter(&mut self, index: usize, worker: &super::worker::Worker) {
        if index == 0 {
            self.grid.focus = 0;
            self.zone = Zone::Grid;
            return;
        }
        if !self.grid.sections.is_empty() && self.grid.view == View::Sections {
            // the sections are known: straight there (or to the next letter that has something)
            let starts = self.grid.sections.iter().find(|(_, letter)| LETTERS.iter().position(|l| l == letter) >= Some(index));
            self.grid.focus = starts.map_or(self.grid.len().saturating_sub(1), |(start, _)| *start);
            self.zone = Zone::Grid;
            return;
        }
        if let (Query::Browse(browse), _) = self.query() {
            self.rail_key = super::worker::next_key();
            let letter = LETTERS[index.min(26)];
            let letter = if self.small_names { letter.to_lowercase() } else { letter.to_string() };
            let counting = Browse { name_before: Some(letter), ..browse };
            worker.send(Command::Grid { key: self.rail_key, query: Query::Browse(counting), start: 0, count: 1 });
        }
    }

    fn refresh(&mut self) {
        let (query, shape) = self.query();
        if query != self.grid.query {
            self.grid.reset(query, shape);
        }
    }

    fn has_pills(&self) -> bool {
        !self.pills.labels.is_empty() && !(matches!(self.kind, Kind2::Catalog { .. }) && self.libraries.len() < 2)
    }

    fn library_id(&self) -> Option<String> {
        self.library.selected.checked_sub(1).and_then(|i| self.libraries.get(i)).map(|library| library.id.clone())
    }

    /// The header's controls, left to right.
    fn header_items(&self) -> Vec<HeaderItem> {
        match self.kind {
            Kind2::Catalog { .. } => {
                let mut items = Vec::new();
                if self.libraries.len() > 1 {
                    items.push(HeaderItem::Library);
                }
                items.extend([HeaderItem::Sort, HeaderItem::Unwatched]);
                if !self.genres.is_empty() {
                    items.push(HeaderItem::Genre);
                }
                items.insert(0, HeaderItem::Field);
                items.insert(1, HeaderItem::View);
                items
            }
            Kind2::Search => vec![HeaderItem::Field],
            Kind2::Artist { .. } => vec![HeaderItem::Field, HeaderItem::PlayAll, HeaderItem::Shuffle, HeaderItem::Mix, HeaderItem::Sort],
            _ if self.view_kind().is_some() => vec![HeaderItem::Field, HeaderItem::View, HeaderItem::Sort],
            _ => vec![HeaderItem::Field, HeaderItem::Sort],
        }
    }

    fn header_len(&self) -> usize {
        self.header_items().len()
    }

    fn dropdown(&mut self, item: HeaderItem) -> Option<&mut Dropdown> {
        match item {
            HeaderItem::Library => Some(&mut self.library),
            HeaderItem::Sort => Some(&mut self.sort),
            HeaderItem::Genre => Some(&mut self.genre),
            HeaderItem::View => Some(&mut self.view_menu),
            _ => None,
        }
    }

    /// The dropdown that's open, if one is.
    fn open_dropdown(&mut self) -> Option<&mut Dropdown> {
        [&mut self.sort, &mut self.library, &mut self.genre, &mut self.view_menu].into_iter().find(|d| d.open.is_some())
    }

    /// Up and Down along the side bar (Up from the top to the bar), Right to the grid.
    fn key_side(&mut self, key: Key, place: usize) -> Nav {
        let len = self.side_len();
        match key {
            Key::Up if place == 0 => return Nav::Bar,
            Key::Up => self.zone = self.side_zone(place - 1),
            Key::Down if place + 1 < len => self.zone = self.side_zone(place + 1),
            Key::Down | Key::Right => {
                self.side_return = place;
                self.zone = Zone::Grid;
            }
            Key::Back => return Nav::Back,
            _ => {}
        }
        Nav::Stay
    }

    fn title(&self) -> String {
        match &self.kind {
            Kind2::Catalog { types: "Movie", .. } => t("Films").into(),
            Kind2::Catalog { .. } => t("Series").into(),
            Kind2::Music => t("Music").into(),
            Kind2::Favourites => t("Favourites").into(),
            Kind2::Search => t("Search").into(),
            Kind2::Folder { title, .. } => title.clone(),
            Kind2::Artist { card, .. } => card.title.clone(),
        }
    }

    fn grid_top(&self) -> f32 {
        // the controls are on the side: the grid has the page's whole height under the bar
        130.0
    }

    /// The side bar's places, top to bottom: the header's items, then the pills.
    fn side_len(&self) -> usize {
        self.header_len() + if self.has_pills() { self.pills.labels.len() } else { 0 }
    }

    /// The zone at a place in the side bar.
    fn side_zone(&mut self, place: usize) -> Zone {
        let header = self.header_len();
        if place < header {
            Zone::Header(place)
        } else {
            self.pills.focus = (place - header).min(self.pills.labels.len().saturating_sub(1));
            Zone::Pills
        }
    }


    /// Searching an empty field shows nothing: a hint instead of the whole library.
    fn waiting_for_search(&self) -> bool {
        self.kind == Kind2::Search && self.field.applied.trim().is_empty()
    }
}

impl Page for GridPage {
    fn copy_text(&self) -> Option<String> {
        (self.kind == Kind2::Search).then(|| self.field.text.clone())
    }

    fn wants_bar(&self) -> bool {
        true
    }

    fn shown(&mut self, env: &mut Env) {
        if !self.started {
            self.started = true;
            if matches!(self.kind, Kind2::Catalog { .. }) {
                self.libraries_key = super::worker::next_key();
                env.worker.send(Command::Libraries { key: self.libraries_key });
            }
        } else if self.kind == Kind2::Favourites {
            // favourites may have changed on a page opened from here
            let (query, shape) = self.query();
            self.grid.reset(query, shape);
        }
        // the layout remembered for this kind of library (changed here, or in the settings since)
        if let Some(kind) = self.view_kind() {
            let saved = env.state.settings.view(kind);
            let saved = if self.views.contains(&saved) { saved } else { View::Grid };
            if self.view_loaded != Some(saved) {
                self.view_loaded = Some(saved);
                self.apply_view(saved);
            }
        }
        self.grab = self.kind != Kind2::Search;
    }

    fn event(&mut self, event: &Event, _env: &mut Env) {
        match event {
            Event::Grid { key, page, .. } if *key == self.rail_key => {
                let len = self.grid.len();
                if len > 0 {
                    self.grid.focus = page.total.min(len - 1);
                    self.zone = Zone::Grid;
                }
            }
            Event::Libraries { key, cards } if *key == self.libraries_key => {
                let Kind2::Catalog { collection, .. } = &self.kind else { return };
                self.libraries = cards.iter().filter(|c| c.collection.as_deref() == Some(*collection)).cloned().collect();
                let mut labels = vec![Text::Key("All libraries")];
                labels.extend(self.libraries.iter().map(|library| Text::Plain(library.title.clone())));
                self.library.options = labels;
            }
            Event::Genres { key, names } if *key == self.genres_key => {
                self.genres = names.clone();
                let mut labels = vec![Text::Key("All genres")];
                labels.extend(names.iter().map(|g| Text::Plain(g.clone())));
                self.genre.options = labels;
                self.genre.selected = 0;
            }
            Event::Grid { key, page, .. } if *key == self.unwatched_key => self.unwatched_count = Some(page.total),
            Event::Grid { key, page, .. } if self.letter_keys.contains(key) => {
                if let Some(index) = self.letter_keys.iter().position(|k| k == key) {
                    self.letter_counted(index, page.total);
                }
            }
            other => {
                if !self.shelves.event(other) {
                    self.grid.event(other);
                    if matches!(other, Event::Grid { key, .. } if *key == self.grid.key) && self.grid.sections.is_empty() {
                        self.place_sections();
                    }
                }
            }
        }
    }

    fn take_focus(&mut self) -> bool {
        let ready = if self.shelves_live() { self.shelves.focused().is_some() } else { self.grid.arrived && self.grid.len() > 0 };
        if self.grab && ready {
            self.grab = false;
            self.zone = Zone::Grid;
            return true;
        }
        false
    }

    fn hover(&mut self, spot: Spot) {
        self.grab = false;
        if self.field.keyboard.is_some() {
            if spot.area == KEY_AREA {
                self.field.hover(spot);
            }
            return;
        }
        if let Some(open) = self.open_dropdown() {
            if spot.area == OPTION_AREA {
                open.hover(spot.index);
            }
            return;
        }
        match spot.area {
            CARD_AREA => {
                self.zone = Zone::Grid;
                self.grid.hover(spot.index);
            }
            SHELF_AREA => {
                self.zone = Zone::Grid;
                self.shelves.hover(spot.row, spot.index);
            }
            FIELD_AREA => self.zone = Zone::Header(0),
            RAIL_AREA => self.zone = Zone::Rail(spot.index),
            DROPDOWN_AREA => self.zone = Zone::Header(spot.row),
            PILL_AREA => {
                self.zone = Zone::Pills;
                self.pills.hover(spot.index);
            }
            _ => {}
        }
    }

    fn click(&mut self, spot: Spot, _at: (f32, f32), env: &mut Env) -> Option<Nav> {
        if spot.area == PAGER_AREA && self.field.keyboard.is_none() && self.open_dropdown().is_none() {
            self.grid.go_to_page(spot.index);
            self.zone = Zone::Grid;
            return Some(Nav::Stay);
        }
        // a click away from an open keyboard or list closes it (as Back does)
        let keyboard = self.field.keyboard.is_some() && spot.area != KEY_AREA;
        let list = self.open_dropdown().is_some() && spot.area != OPTION_AREA;
        (keyboard || list).then(|| self.key(Key::Back, env))
    }

    fn wheel(&mut self, down: bool, _env: &mut Env) -> Option<Nav> {
        if self.zone != Zone::Grid || self.field.keyboard.is_some() || self.open_dropdown().is_some() {
            return None;
        }
        if self.shelves_live() {
            if !down && self.shelves.row == 0 {
                return None;
            }
            self.shelves.key(if down { Key::Down } else { Key::Up });
            return Some(Nav::Stay);
        }
        self.grid.wheel(down).map(|_| Nav::Stay)
    }

    fn text(&mut self, c: char) -> bool {
        // typing on a list narrows it (the box is the side bar's first place)
        self.zone = Zone::Header(0);
        self.field.type_char(c)
    }

    fn key(&mut self, key: Key, env: &mut Env) -> Nav {
        self.grab = false;
        // an open keyboard or dropdown takes every key
        if self.field.keyboard.is_some() {
            if let FieldNav::Search = self.field.key(key) {
                self.refresh();
            }
            return Nav::Stay;
        }
        if let Some(dropdown) = self.open_dropdown() {
            if let DropNav::Changed = dropdown.key(key) {
                self.view_chosen(env);
                self.refresh();
            }
            return Nav::Stay;
        }
        match self.zone {
            Zone::Header(i) => {
                if key == Key::Ok {
                    let item = self.header_items().get(i).copied().unwrap_or(HeaderItem::Sort);
                    match item {
                        HeaderItem::Field => {
                            self.field.key(Key::Ok);
                        }
                        HeaderItem::Unwatched => {
                            self.unwatched = !self.unwatched;
                            self.refresh();
                        }
                        HeaderItem::PlayAll | HeaderItem::Shuffle | HeaderItem::Mix => {
                            if let Kind2::Artist { card, .. } = &self.kind {
                                let id = card.id.clone();
                                env.worker.send(match item {
                                    HeaderItem::Mix => Command::InstantMix(id),
                                    _ => Command::PlayArtist { id, shuffle: item == HeaderItem::Shuffle },
                                });
                            }
                        }
                        other => {
                            if let Some(dropdown) = self.dropdown(other) {
                                dropdown.key(Key::Ok);
                            }
                        }
                    }
                    return Nav::Stay;
                }
                return self.key_side(key, i);
            }
            Zone::Pills => {
                if key == Key::Ok {
                    self.pills.selected = self.pills.focus;
                    self.refresh();
                    return Nav::Stay;
                }
                return self.key_side(key, self.header_len() + self.pills.focus);
            }
            Zone::Rail(i) => match key {
                Key::Up => self.zone = Zone::Rail(i.saturating_sub(1)),
                Key::Down => self.zone = Zone::Rail((i + 1).min(LETTERS.len() - 1)),
                Key::Left => {
                    self.rail_focus = i;
                    self.zone = Zone::Grid;
                }
                Key::Ok => {
                    self.rail_focus = i;
                    self.jump_to_letter(i, env.worker);
                }
                Key::Back => return Nav::Back,
                _ => {}
            },
            Zone::Grid if self.shelves_live() => match self.shelves.key(key) {
                ShelfNav::Left => self.zone = self.side_zone(self.side_return.min(self.side_len().saturating_sub(1))),
                ShelfNav::Up => return Nav::Bar,
                ShelfNav::Below => return Nav::Below,
                ShelfNav::Open(card) => return Nav::Open(card),
                ShelfNav::SeeAll(genre) => {
                    // the whole genre, as a grid (the View list says Grid until it's changed back)
                    if let Some(at) = self.genres.iter().position(|g| *g == genre) {
                        self.genre.selected = at + 1;
                    }
                    self.apply_view(View::Grid);
                    self.refresh();
                }
                ShelfNav::Stay => {
                    if key == Key::Back {
                        return Nav::Back;
                    }
                }
            },
            Zone::Grid if key == Key::Down && self.grid.len() > 0 && self.grid.on_last_line() => return Nav::Below,
            Zone::Grid => match self.grid.key(key) {
                // the side bar is a Left away from anywhere in the grid's first column, however far down
                GridNav::Left => self.zone = self.side_zone(self.side_return.min(self.side_len().saturating_sub(1))),
                GridNav::Right if self.rail_shown() => self.zone = Zone::Rail(self.rail_focus),
                GridNav::Right => {}
                GridNav::Up => return Nav::Bar,
                GridNav::Open(card) => return Nav::Open(card),
                GridNav::Stay => {
                    if key == Key::Back {
                        return Nav::Back;
                    }
                }
            },
        }
        Nav::Stay
    }

    fn draw(&mut self, ui: &mut Ui, _state: &State, focused: bool) {
        if self.field.tick() {
            self.refresh();
        }
        if let Kind2::Artist { card, .. } = &self.kind {
            // the artist's backdrop, top right, fading into the page
            let r = Rect::new(740.0, 0.0, 1180.0, 520.0);
            ui.picture_blurred(card.backdrop.as_deref().or(card.poster.as_deref()), card.blur.as_deref(), r, 0.0, 1.0, 1280);
            ui.gfx.gradient(r, BG, Color(BG.0, BG.1, BG.2, 0.45), false);
            ui.gfx.gradient(Rect::new(0.0, 200.0, 1920.0, 320.0), Color(BG.0, BG.1, BG.2, 0.0), BG, true);
        }
        if let Kind2::Catalog { types, .. } = self.kind {
            // the library's genres, and how much of it is unwatched, follow the library and filters
            let parent = self.library_id();
            if self.started && self.genres_for.as_ref() != Some(&parent) {
                self.genres_for = Some(parent.clone());
                self.genres_key = super::worker::next_key();
                ui.worker.send(Command::Genres { key: self.genres_key, types: types.into(), parent: parent.clone() });
            }
            if let (Query::Browse(browse), _) = self.query() {
                let counting = Browse { unwatched_only: true, name_from: None, ..browse };
                let query = Query::Browse(counting.clone());
                if self.started && self.counted.as_ref() != Some(&query) {
                    self.counted = Some(query.clone());
                    // the old count stays up until the new one comes: the side bar keeps its shape
                    self.unwatched_key = super::worker::next_key();
                    ui.worker.send(Command::Grid { key: self.unwatched_key, query, start: 0, count: 1 });
                }
            }
            // the focused title's backdrop, top right, fading into the page
            let focused_card = if self.shelves_live() { self.shelves.focused() } else { self.grid.focused() };
            // the backdrop follows the focus once it rests: scrolling past titles asks for none of theirs (each is a
            // decode of most of a second on the TV, and the posters coming into view would wait behind them)
            if let Some(card) = focused_card {
                let now = std::time::Instant::now();
                if self.backdrop_focus.as_ref().is_none_or(|(id, _)| *id != card.id) {
                    self.backdrop_focus = Some((card.id.clone(), now));
                }
                if self.backdrop_focus.as_ref().is_some_and(|(_, since)| now - *since >= BACKDROP_SETTLE) || self.backdrop_shown.is_none() {
                    self.backdrop_shown = Some((card.backdrop.clone(), card.blur.clone()));
                }
            }
            if let Some((backdrop, blur)) = self.backdrop_shown.clone() {
                let r = Rect::new(740.0, 0.0, 1180.0, 520.0);
                ui.picture_blurred(backdrop.as_deref(), blur.as_deref(), r, 0.0, 1.0, 1280);
                ui.gfx.gradient(r, BG, Color(BG.0, BG.1, BG.2, 0.45), false);
                ui.gfx.gradient(Rect::new(0.0, 200.0, 1920.0, 320.0), Color(BG.0, BG.1, BG.2, 0.0), BG, true);
            }
        }
        self.view_menu.caption = Some(t("View"));
        self.view_menu.options = self.views.iter().map(|view| Text::Plain(view.label().to_string())).collect();
        // the side bar: title and count, then the controls, one under the other
        let x = PAD;
        let mut y = 136.0;
        let focus = |zone| focused && self.zone == zone;
        let mut lists: Vec<(HeaderItem, f32, usize)> = Vec::new();
        if self.kind == Kind2::Search {
            self.field.width = SIDE_W;
            self.field.draw(ui, x, y, focus(Zone::Header(0)));
            y += 64.0 + 16.0;
            if self.grid.arrived && !self.waiting_for_search() {
                let count = tr!("{} results", self.grid.len());
                ui.gfx.text(Font::Regular, 24.0, x + 4.0, y, &count, MUTED, Some(SIDE_W));
            }
        } else {
            let title = self.title();
            y += ui.gfx.paragraph(Font::Bold, 44.0, x, y - 2.0, &title, TEXT, SIDE_W, 2, 52.0) + 4.0;
            // "Anime · 214 titles · 31 unwatched"
            let mut summary = Vec::new();
            if let Some(library) = self.library.selected.checked_sub(1).and_then(|i| self.libraries.get(i)) {
                summary.push(library.title.clone());
            }
            if self.grid.arrived {
                self.shown_count = Some(self.grid.len());
            }
            if let Some(count) = self.shown_count {
                summary.push(titles_text(count));
            }
            if let Some(count) = self.unwatched_count.filter(|_| matches!(self.kind, Kind2::Catalog { .. })) {
                summary.push(tr!("{} unwatched", count));
            }
            if !summary.is_empty() {
                y += ui.gfx.paragraph(Font::Regular, 22.0, x, y, &summary.join(" · "), MUTED, SIDE_W, 2, 30.0);
            }
            y += 24.0;
            let items = self.header_items();
            for (index, item) in items.iter().enumerate() {
                let focus = focus(Zone::Header(index));
                let r = Rect::new(x, y, SIDE_W, SIDE_ROW);
                match item {
                    HeaderItem::Unwatched => {
                        ui.hit(r, Spot::new(DROPDOWN_AREA, index, 0));
                        let (fill, ink) = if focus { (TEXT, BG) } else if self.unwatched { (Color(0.0, 0.0, 0.0, 0.0), ACCENT) } else { (Color::rgb(0x2c2c31), TEXT) };
                        if self.unwatched && !focus {
                            ui.gfx.rect(r, 28.0, ACCENT);
                            ui.gfx.rect(r.inset(2.0), 26.0, BG);
                        } else {
                            ui.gfx.rect(r, 28.0, fill);
                        }
                        ui.gfx.icon(if self.unwatched { Icon::CheckCircle } else { Icon::Check }, r.x + 22.0, r.y + 15.0, 26.0, ink);
                        ui.gfx.text(Font::SemiBold, 26.0, r.x + 62.0, r.y + 14.0, t("Unwatched"), ink, Some(SIDE_W - 80.0));
                    }
                    HeaderItem::Field => {
                        self.field.width = SIDE_W;
                        self.field.draw(ui, x, y, focus);
                        // the field stands a little taller than the rest
                        y += 8.0;
                    }
                    HeaderItem::PlayAll | HeaderItem::Shuffle | HeaderItem::Mix => {
                        ui.hit(r, Spot::new(DROPDOWN_AREA, index, 0));
                        let primary = *item == HeaderItem::PlayAll;
                        let (fill, ink) = if focus || primary { (TEXT, BG) } else { (Color::rgb(0x2c2c31), TEXT) };
                        ui.gfx.rect(r, 28.0, fill);
                        if focus && primary {
                            ui.gfx.ring(r.inset(-5.0), 33.0, 3.0, TEXT);
                        }
                        let (icon, label) = match item {
                            HeaderItem::PlayAll => (Icon::Play, t("Play all")),
                            HeaderItem::Shuffle => (Icon::Rows, t("Shuffle")),
                            _ => (Icon::Sparkles, t("Instant mix")),
                        };
                        ui.gfx.icon(icon, r.x + 22.0, r.y + 15.0, 26.0, ink);
                        ui.gfx.text(Font::SemiBold, 26.0, r.x + 62.0, r.y + 14.0, label, ink, Some(SIDE_W - 80.0));
                    }
                    other => {
                        let dropdown = match other {
                            HeaderItem::Library => &mut self.library,
                            HeaderItem::Genre => &mut self.genre,
                            HeaderItem::View => &mut self.view_menu,
                            _ => &mut self.sort,
                        };
                        dropdown.width = SIDE_W;
                        dropdown.draw(ui, x, y, focus, index);
                        lists.push((*other, y, index));
                    }
                }
                y += SIDE_ROW + SIDE_GAP;
            }
        }
        if self.has_pills() {
            // what the page shows (albums, artists, playlists…), as a list
            y += 18.0;
            for (index, label) in self.pills.labels.iter().enumerate() {
                let r = Rect::new(x, y, SIDE_W, 52.0);
                ui.hit(r, Spot::new(PILL_AREA, 0, index));
                let is_focus = focus(Zone::Pills) && self.pills.focus == index;
                let selected = self.pills.selected == index;
                if is_focus {
                    ui.gfx.rect(r, 26.0, TEXT);
                } else if selected {
                    ui.gfx.rect(r, 26.0, Color(1.0, 1.0, 1.0, 0.12));
                }
                let ink = if is_focus { BG } else if selected { TEXT } else { MUTED };
                ui.gfx.text(if selected { Font::SemiBold } else { Font::Regular }, 25.0, r.x + 22.0, r.y + 13.0, &label.get(), ink, Some(SIDE_W - 44.0));
                y += 52.0 + 6.0;
            }
        }
        let top = self.grid_top();
        if self.waiting_for_search() {
            let mid = GRID_X + (1920.0 - GRID_X - PAD) / 2.0;
            ui.text_centered(Font::SemiBold, 30.0, mid, top + 160.0, t("Films, series, episodes, albums, artists and songs"), DIM);
            ui.text_centered(Font::Regular, 24.0, mid, top + 210.0, t("Press OK on the field, or just start typing."), DIM);
        } else if self.shelves_live() {
            // a shelf for each genre (or the one chosen), filtered as the side bar says
            if let (Query::Browse(base), _) = self.query() {
                let genres = match self.genre.selected.checked_sub(1).and_then(|i| self.genres.get(i)) {
                    Some(genre) => vec![genre.clone()],
                    None => self.genres.clone(),
                };
                self.shelves.set(&genres, &Browse { genre: None, ..base });
            }
            // the grid's first page still comes, for the side bar's count
            if self.grid.total.is_none() {
                self.grid.ask(ui.worker, 0);
            }
            self.shelves.draw(ui, GRID_X, top, focus(Zone::Grid));
        } else {
            let in_grid = focus(Zone::Grid);
            self.ask_letters(ui.worker);
            self.grid.draw(ui, top, 1080.0, in_grid);
        }
        if self.rail_shown() && self.grid.len() > 0 {
            self.draw_rail(ui, focused);
        }
        for (item, y, which) in lists {
            let dropdown = match item {
                HeaderItem::Library => &self.library,
                HeaderItem::Genre => &self.genre,
                HeaderItem::View => &self.view_menu,
                _ => &self.sort,
            };
            dropdown.draw_list_beside(ui, x + SIDE_W + 16.0, y, which);
        }
        self.field.draw_keyboard(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::worker::Worker;
    use kipper_jf::api::Page as CardPage;

    fn grid(cards: usize) -> CardGrid {
        let mut grid = CardGrid::new(Query::Browse(Browse::default()), Shape::Poster);
        let list: Vec<Card> = (0..cards).map(|i| Card { id: format!("c{i}"), ..Default::default() }).collect();
        grid.event(&Event::Grid { key: grid.key, start: 0, page: CardPage { total: list.len(), cards: list } });
        grid.visible_rows = 2;
        grid
    }

    #[test]
    fn arrows_move_across_the_rows() {
        // two full rows and a short third
        let len = 2 * 6 + 3;
        let mut grid = grid(len);
        assert!(matches!(grid.key(Key::Up), GridNav::Up), "up from the top row leaves the grid");
        grid.key(Key::Down);
        assert_eq!(grid.focus, 6);
        for _ in 0..6 {
            grid.key(Key::Right);
        }
        assert_eq!(grid.focus, 2 * 6 - 1, "right stops at the row's end");
        grid.key(Key::Down);
        assert_eq!(grid.focus, len - 1, "down onto a short last row lands on its last card");
        grid.key(Key::Down);
        assert_eq!(grid.focus, len - 1, "down from the last row stays");
        for _ in 0..10 {
            grid.key(Key::Right);
        }
        assert_eq!(grid.focus, len - 1);
    }

    #[test]
    fn a_page_far_down_is_asked_for_only_when_it_comes_into_view() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut grid = CardGrid::new(Query::Browse(Browse::default()), Shape::Poster);
        grid.ask(&worker, 0);
        grid.ask(&worker, 0);
        let sent = crate::app::testing::sent(&mut commands);
        assert_eq!(sent.len(), 1, "a page is asked for once");
        assert!(matches!(&sent[0], Command::Grid { start: 0, count: PAGE, .. }));
    }

    #[test]
    fn a_folder_page_looks_where_the_card_says() {
        let library = Card { id: "lib".into(), kind: Kind::Library, collection: Some("music".into()), title: "Music".into(), ..Default::default() };
        let page = GridPage::folder(&library);
        let (Query::Browse(browse), shape) = page.query() else { panic!() };
        assert_eq!((browse.types.as_str(), browse.parent.as_deref(), browse.recursive), ("MusicAlbum", Some("lib"), true));
        assert!(shape == Shape::Square);
        let artist = Card { id: "ar".into(), kind: Kind::Artist, ..Default::default() };
        let (Query::Browse(browse), _) = GridPage::folder(&artist).query() else { panic!() };
        assert_eq!((browse.artist.as_deref(), browse.parent), (Some("ar"), None));
    }

    #[test]
    fn left_from_the_first_column_reaches_the_side_bar_from_any_row() {
        let mut grid = grid(6 * 40);
        grid.focus = 6 * 30;
        assert!(matches!(grid.key(Key::Left), GridNav::Left), "a long way down, the filters are one press away");
        grid.focus = 6 * 30 + 2;
        assert!(matches!(grid.key(Key::Left), GridNav::Stay));
        assert_eq!(grid.focus, 6 * 30 + 1);
    }

    #[test]
    fn a_letter_on_the_rail_counts_the_names_before_it_and_goes_there() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut page = GridPage::folder(&Card { id: "lib".into(), kind: Kind::Library, collection: Some("movies".into()), ..Default::default() });
        let list: Vec<Card> = (0..40).map(|i| Card { id: format!("c{i}"), ..Default::default() }).collect();
        let key = page.grid.key;
        page.grid.event(&Event::Grid { key, start: 0, page: CardPage { total: list.len(), cards: list } });
        assert!(page.rail_shown(), "sorted A–Z");
        page.jump_to_letter(13, &worker); // M
        let asked = crate::app::testing::sent(&mut commands);
        assert!(asked.iter().any(|c| matches!(c, Command::Grid { query: Query::Browse(b), .. } if b.name_before.as_deref() == Some("M"))));
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        let rail_key = page.rail_key;
        page.event(&Event::Grid { key: rail_key, start: 0, page: CardPage { total: 23, cards: Vec::new() } }, &mut env);
        assert_eq!(page.grid.focus, 23, "the first name from M is the 24th");
        assert!(page.zone == Zone::Grid);
    }

    #[test]
    fn sections_start_each_letter_on_its_own_row() {
        // 3 names before A ("#"), A has 9, B none, C has 2, the rest nothing: 14 in all
        let mut before = vec![0, 3, 12, 12];
        before.extend(std::iter::repeat_n(14, 23));
        let sections = sections_of(&before, 14);
        assert_eq!(sections[..3], [(0, "#"), (3, "A"), (12, "C")], "a letter with nothing has no heading");
        let mut grid = grid(14);
        grid.set_view(View::Sections);
        grid.sections = sections;
        let lines = grid.lines();
        let starts: Vec<(usize, usize)> = lines.iter().map(|line| (line.start, line.len)).collect();
        assert_eq!(starts, [(0, 3), (3, 7), (10, 2), (12, 2)], "seven across, a short row where a letter ends");
        assert_eq!(lines.iter().filter(|line| line.opens.is_some()).count(), 3);
        grid.focus = 2;
        grid.key(Key::Down);
        assert_eq!(grid.focus, 5, "down into A's first row, same column");
        grid.key(Key::Down);
        assert_eq!(grid.focus, 11, "onto A's short last row: as near as it has");
        assert_eq!(grid.letter(), Some("A"));
        grid.key(Key::Down);
        assert_eq!((grid.focus, grid.letter()), (13, Some("C")));
        assert!(grid.on_last_line());
    }

    #[test]
    fn pages_turn_three_rows_at_a_time() {
        let mut grid = grid(9 * 3 * 4 + 5);
        grid.set_view(View::Pages);
        grid.focus = 4;
        grid.key(Key::PageDown);
        assert_eq!(grid.focus, 27 + 4, "onto the next page's first row, same column");
        grid.key(Key::PageDown);
        grid.key(Key::PageDown);
        grid.key(Key::PageDown);
        assert_eq!(grid.focus, 108 + 4, "the last page");
        grid.key(Key::PageDown);
        assert_eq!(grid.focus, 112, "no further");
        grid.key(Key::PageUp);
        assert_eq!(grid.focus, 81 + 4);
        grid.go_to_page(1);
        assert_eq!(grid.focus, 27);
    }

    #[test]
    fn the_list_is_one_column_with_the_rail_a_right_away() {
        let mut grid = grid(20);
        grid.set_view(View::List);
        grid.focus = 5;
        assert!(matches!(grid.key(Key::Right), GridNav::Right));
        assert!(matches!(grid.key(Key::Left), GridNav::Left));
        grid.key(Key::Down);
        assert_eq!(grid.focus, 6);
    }

    /// Answers every letter count asked, as a server that keeps sort names in small letters and compares by case
    /// would: names before "x" (small) are those that start before it; before "X" (a capital) there are none.
    fn answer_letters(page: &mut GridPage, commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>, names: &[&str]) -> usize {
        let (worker, _commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        let mut asked = 0;
        while let Ok(command) = commands.try_recv() {
            let Command::Grid { key, query: Query::Browse(browse), .. } = command else { continue };
            let Some(before) = browse.name_before else { continue };
            asked += 1;
            let total = names.iter().filter(|name| name.to_lowercase().as_str() < before.as_str()).count();
            page.event(&Event::Grid { key, start: 0, page: kipper_jf::api::Page { total, cards: Vec::new() } }, &mut env);
        }
        asked
    }

    #[test]
    fn sections_come_back_after_the_filters_change_and_back() {
        let (worker, mut commands, _events) = Worker::detached();
        let names = ["apple", "avocado", "banana", "cherry", "date"];
        let mut page = GridPage::tab(Tab::Movies);
        page.apply_view(View::Sections);
        page.grid.event(&Event::Grid { key: page.grid.key, start: 0, page: kipper_jf::api::Page { total: 5, cards: Vec::new() } });
        page.ask_letters(&worker);
        assert_eq!(answer_letters(&mut page, &mut commands, &names), 52, "every letter, both ways");
        assert!(page.small_names, "the capitals' counts never split the list: the small letters' are kept");
        assert_eq!(page.grid.sections, [(0, "A"), (2, "B"), (3, "C"), (4, "D")]);
        // another sort (no sections), then A–Z again: the same filters as before, but a new list
        let name_sort = page.sort.selected;
        page.sort.selected = (name_sort + 1) % SORTS.len();
        page.refresh();
        page.ask_letters(&worker);
        page.sort.selected = name_sort;
        page.refresh();
        assert!(page.grid.sections.is_empty());
        page.grid.event(&Event::Grid { key: page.grid.key, start: 0, page: kipper_jf::api::Page { total: 5, cards: Vec::new() } });
        page.ask_letters(&worker);
        assert!(answer_letters(&mut page, &mut commands, &names) > 0, "the new list asks for its letters again");
        assert_eq!(page.grid.sections.len(), 4, "and splits into sections again");
    }

    /// The letters' counts are small answers and can all come before the list's first page (which says how long
    /// it is): the sections wait for both, rather than guess an end and keep the empty letters after the last name.
    #[test]
    fn sections_wait_for_the_lists_length_when_the_counts_come_first() {
        let (worker, mut commands, _events) = Worker::detached();
        let names = ["apple", "avocado", "banana", "cherry", "date"];
        let mut page = GridPage::tab(Tab::Movies);
        page.apply_view(View::Sections);
        page.ask_letters(&worker);
        answer_letters(&mut page, &mut commands, &names);
        let mut state = crate::app::testing::state();
        let mut env = Env { worker: &worker, state: &mut state };
        page.event(&Event::Grid { key: page.grid.key, start: 0, page: kipper_jf::api::Page { total: 5, cards: Vec::new() } }, &mut env);
        assert_eq!(page.grid.sections, [(0, "A"), (2, "B"), (3, "C"), (4, "D")], "no empty letters after the last name");
    }

    #[test]
    fn the_view_is_remembered_for_the_kind_of_library() {
        let (worker, _commands, _events) = Worker::detached();
        let mut state = crate::app::testing::state();
        let mut page = GridPage::tab(Tab::Series);
        {
            let mut env = Env { worker: &worker, state: &mut state };
            page.shown(&mut env);
            assert!(page.view == View::Grid, "a grid until something else is chosen");
            page.view_menu.selected = page.views.iter().position(|v| *v == View::List).unwrap();
            page.view_chosen(&mut env);
        }
        assert!(page.grid.view == View::List);
        assert!(state.settings.view("series") == View::List);
        assert!(state.settings.view("films") == View::Grid, "each kind has its own");
        let mut again = GridPage::tab(Tab::Series);
        again.shown(&mut Env { worker: &worker, state: &mut state });
        assert!(again.view == View::List, "a new Series page lays itself out the same way");
    }
}

