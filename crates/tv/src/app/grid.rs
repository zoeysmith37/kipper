//! The grid pages: Films and Series (a library switcher, sort and a filter over 2:3 posters), Music (albums, artists
//! or playlists as square covers), Favourites, Search (a field over the results), and the pages opened from a
//! library, a collection or an artist. A grid is seven posters a row and asks for pages of 50 as they come into view
//! (Speed first: ask for less, and only what's near).

use std::collections::HashSet;

use kipper_jf::api::{Browse, Sort};
use kipper_jf::model::{Card, Kind};

use crate::gfx::{Font, Rect};
use crate::platform::Key;

use super::controls::{DROPDOWN_AREA, DropNav, Dropdown, FIELD_AREA, FieldNav, OPTION_AREA, PILL_AREA, PillRow, SearchField};
use super::i18n::{Text, t, tr};
use super::keyboard::KEY_AREA;
use super::pointer::{self, Spot};
use super::theme::*;
use super::topbar::Tab;
use super::ui::{Ui, poster_height};
use super::worker::{Command, Event, Query};
use super::{Env, Nav, Page, State};

/// Cards asked for at once.
pub const PAGE: usize = 50;
const COLS: usize = 7;
const GAP: f32 = 32.0;
const ART_W: f32 = (1920.0 - 2.0 * PAD - (COLS as f32 - 1.0) * GAP) / COLS as f32;
/// Room under the art for the title and its line.
const TEXT_H: f32 = 84.0;

/// The pointer's area for a grid's card.
pub const CARD_AREA: u8 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// 2:3 posters
    Poster,
    /// square covers (music)
    Square,
}

impl Shape {
    fn art_h(self) -> f32 {
        match self {
            Shape::Poster => ART_W * 1.5,
            Shape::Square => ART_W,
        }
    }

    fn cell_h(self) -> f32 {
        self.art_h() + TEXT_H + 20.0
    }
}

pub enum GridNav {
    Stay,
    /// Up from the first row
    Up,
    Open(Card),
}

/// A grid of posters, filled a page at a time.
pub struct CardGrid {
    key: u64,
    pub query: Query,
    shape: Shape,
    slots: Vec<Option<Card>>,
    total: Option<usize>,
    asked: HashSet<usize>,
    pub focus: usize,
    scroll: f32,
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
            slots: Vec::new(),
            total: None,
            asked: HashSet::new(),
            focus: 0,
            scroll: 0.0,
            failed: false,
            arrived: false,
            visible_rows: 1,
        }
    }

    /// Starts over with another query.
    pub fn reset(&mut self, query: Query, shape: Shape) {
        *self = CardGrid::new(query, shape);
    }

    pub fn hover(&mut self, index: usize) {
        if index < self.len() {
            self.focus = index;
        }
    }

    /// The wheel: a row further each notch, the focus on the row that comes into view (in the same column).
    /// `None` going up from the top: the wheel is Up there.
    pub fn wheel(&mut self, down: bool) -> Option<GridNav> {
        let len = self.len();
        if len == 0 {
            return None;
        }
        let visible = self.visible_rows.max(1);
        let first = (self.scroll / self.shape.cell_h()).round() as usize;
        let last_row = (len - 1) / COLS;
        let row = if down {
            (first + visible).min(last_row)
        } else if first == 0 {
            if self.focus < COLS {
                return None;
            }
            0
        } else {
            first - 1 + visible - 1
        };
        self.focus = (row * COLS + self.focus % COLS).min(len - 1);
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
        match key {
            Key::Left if self.focus % COLS > 0 => self.focus -= 1,
            Key::Right if self.focus % COLS < COLS - 1 && self.focus + 1 < len => self.focus += 1,
            Key::Up => {
                if self.focus < COLS {
                    return GridNav::Up;
                }
                self.focus -= COLS;
            }
            Key::Down => {
                if self.focus + COLS < len {
                    self.focus += COLS;
                } else if self.focus / COLS < (len - 1) / COLS {
                    self.focus = len - 1;
                }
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

    /// Draws the grid between `top` and `bottom`, with soft edges.
    pub fn draw(&mut self, ui: &mut Ui, top: f32, bottom: f32, focused: bool) {
        let cell_h = self.shape.cell_h();
        let x_of = |col: usize| PAD + col as f32 * (ART_W + GAP);
        if self.total.is_none() {
            self.ask(ui.worker, 0);
            for row in 0..2 {
                for col in 0..COLS {
                    bone(ui, x_of(col), top + 24.0 + row as f32 * cell_h, self.shape.art_h());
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
        let height = bottom - top;
        let visible_rows = ((height - 24.0) / cell_h).floor().max(1.0) as usize;
        self.visible_rows = visible_rows;
        let focus_row = self.focus / COLS;
        let target = focus_row.saturating_sub(visible_rows.saturating_sub(1)) as f32 * cell_h;
        self.scroll = approach(self.scroll, pointer::follow(self.scroll, target), ui.dt, 14.0);
        let first_row = (self.scroll / cell_h).floor() as usize;
        ui.gfx.clip(Some(Rect::new(0.0, top, 1920.0, height)));
        for row in first_row..=(first_row + visible_rows + 1) {
            for col in 0..COLS {
                let index = row * COLS + col;
                if index >= len {
                    break;
                }
                let (x, y) = (x_of(col), top + 24.0 + row as f32 * cell_h - self.scroll);
                ui.hit(Rect::new(x, y, ART_W, cell_h - 20.0), Spot::new(CARD_AREA, 0, index));
                match self.slots.get(index).and_then(|slot| slot.as_ref()) {
                    Some(card) => {
                        let h = if self.shape == Shape::Square { ART_W } else { poster_height(Some(card), ART_W) };
                        ui.poster(card, Rect::new(x, y, ART_W, h), focused && index == self.focus, &card_subtitle(card));
                    }
                    None => {
                        self.ask(ui.worker, index / PAGE);
                        bone(ui, x, y, self.shape.art_h());
                    }
                }
            }
        }
        // the next page is asked for a few rows before it's needed, so scrolling never meets blank cards
        let ahead = ((first_row + visible_rows + 4) * COLS).min(len - 1);
        if self.slots.get(ahead).is_none_or(|slot| slot.is_none()) {
            self.ask(ui.worker, ahead / PAGE);
        }
        // the next rows' pictures load before they scroll in
        for card in self.slots.iter().skip((first_row + visible_rows + 1) * COLS).take(COLS * 2).flatten() {
            if let Some(url) = card.poster.as_ref().or(card.image.as_ref()) {
                ui.images.prefetch(ui.worker, url, kipper_jf::model::POSTER_WIDTH);
            }
        }
        ui.gfx.clip(None);
        ui.gfx.gradient(Rect::new(0.0, top, 1920.0, 24.0), BG, BG.alpha(0.0), true);
        ui.gfx.gradient(Rect::new(0.0, bottom - 32.0, 1920.0, 32.0), BG.alpha(0.0), BG, true);
    }
}

/// A poster's place while it loads: the BlurHash isn't known yet, so a pulse.
fn bone(ui: &mut Ui, x: f32, y: f32, art_h: f32) {
    ui.skeleton(Rect::new(x, y, ART_W, art_h), RADIUS);
    ui.skeleton(Rect::new(x, y + art_h + 22.0, ART_W * 0.72, 20.0), 6.0);
    ui.skeleton(Rect::new(x, y + art_h + 52.0, ART_W * 0.46, 16.0), 6.0);
}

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
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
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
    filter: Dropdown,
    pills: PillRow,
    /// the libraries behind the pills (after "All")
    libraries: Vec<Card>,
    libraries_key: u64,
    started: bool,
    /// focus moves into the grid once the first page arrives
    grab: bool,
}

const SORTS: [(Text, Sort); 4] = [
    (Text::Key("A–Z"), Sort::Name),
    (Text::Key("Recently added"), Sort::DateAdded),
    (Text::Key("Release date"), Sort::Released),
    (Text::Key("Rating"), Sort::Rating),
];
const FILTERS: [Text; 2] = [Text::Key("All"), Text::Key("Unwatched")];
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
            grid: CardGrid::new(Query::Browse(Browse::default()), Shape::Poster),
            field: SearchField::new(900.0),
            sort: Dropdown::new(SORTS.iter().map(|(name, _)| name.clone()).collect(), 0, 330.0),
            filter: Dropdown::new(FILTERS.to_vec(), 0, 280.0),
            pills: PillRow::new(pills),
            libraries: Vec::new(),
            libraries_key: 0,
            started: false,
            grab: true,
        };
        let (query, shape) = page.query();
        page.grid = CardGrid::new(query, shape);
        page
    }

    /// The page for a tab.
    pub fn tab(tab: Tab) -> GridPage {
        match tab {
            Tab::Movies => GridPage::base(Kind2::Catalog { types: "Movie", collection: "movies" }, vec![Text::Key("All")]),
            Tab::Series => GridPage::base(Kind2::Catalog { types: "Series", collection: "tvshows" }, vec![Text::Key("All")]),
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
            _ => ("", false, Shape::Poster),
        };
        let browse = Browse {
            types: types.into(),
            parent: (card.kind != Kind::Artist).then(|| card.id.clone()),
            artist: (card.kind == Kind::Artist).then(|| card.id.clone()),
            recursive,
            ..Default::default()
        };
        GridPage::base(Kind2::Folder { title: card.title.clone(), browse, shape }, Vec::new())
    }

    /// The query the controls make, and the shape its cards are.
    fn query(&self) -> (Query, Shape) {
        let sort = SORTS[self.sort.selected.min(SORTS.len() - 1)].1;
        let pill = self.pills.selected;
        match &self.kind {
            Kind2::Catalog { types, .. } => {
                let parent = pill.checked_sub(1).and_then(|i| self.libraries.get(i)).map(|library| library.id.clone());
                let browse = Browse { types: (*types).into(), parent, sort, unwatched_only: self.filter.selected == 1, recursive: true, ..Default::default() };
                (Query::Browse(browse), Shape::Poster)
            }
            Kind2::Music => {
                let browse = Browse { types: MUSIC_PILLS[pill.min(2)].1.into(), sort, recursive: true, ..Default::default() };
                (Query::Browse(browse), Shape::Square)
            }
            Kind2::Favourites => {
                let browse = Browse { types: FAVOURITE_PILLS[pill.min(3)].1.into(), sort, favourites_only: true, recursive: true, ..Default::default() };
                (Query::Browse(browse), if pill == 3 { Shape::Square } else { Shape::Poster })
            }
            Kind2::Search => {
                let search = Some(self.field.applied.trim().to_string()).filter(|s| !s.is_empty());
                (Query::Browse(Browse { types: SEARCH_TYPES.into(), search, recursive: true, ..Default::default() }), Shape::Poster)
            }
            Kind2::Folder { browse, shape, .. } => (Query::Browse(Browse { sort, ..browse.clone() }), *shape),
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

    /// The header's controls, left to right.
    fn header_len(&self) -> usize {
        match self.kind {
            Kind2::Catalog { .. } => 2,
            Kind2::Search => 1,
            _ => 1,
        }
    }

    fn title(&self) -> String {
        match &self.kind {
            Kind2::Catalog { types: "Movie", .. } => t("Films").into(),
            Kind2::Catalog { .. } => t("Series").into(),
            Kind2::Music => t("Music").into(),
            Kind2::Favourites => t("Favourites").into(),
            Kind2::Search => t("Search").into(),
            Kind2::Folder { title, .. } => title.clone(),
        }
    }

    fn grid_top(&self) -> f32 {
        if self.has_pills() { 296.0 } else { 226.0 }
    }

    /// Searching an empty field shows nothing: a hint instead of the whole library.
    fn waiting_for_search(&self) -> bool {
        self.kind == Kind2::Search && self.field.applied.trim().is_empty()
    }
}

impl Page for GridPage {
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
        self.grab = self.kind != Kind2::Search;
    }

    fn event(&mut self, event: &Event, _env: &mut Env) {
        match event {
            Event::Libraries { key, cards } if *key == self.libraries_key => {
                let Kind2::Catalog { collection, .. } = &self.kind else { return };
                self.libraries = cards.iter().filter(|c| c.collection.as_deref() == Some(*collection)).cloned().collect();
                let mut labels = vec![Text::Key("All")];
                labels.extend(self.libraries.iter().map(|library| Text::Plain(library.title.clone())));
                self.pills.labels = labels;
            }
            other => self.grid.event(other),
        }
    }

    fn take_focus(&mut self) -> bool {
        if self.grab && self.grid.arrived && self.grid.len() > 0 {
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
        if self.sort.open.is_some() || self.filter.open.is_some() {
            if spot.area == OPTION_AREA {
                let open = if spot.row == 0 { &mut self.sort } else { &mut self.filter };
                open.hover(spot.index);
            }
            return;
        }
        match spot.area {
            CARD_AREA => {
                self.zone = Zone::Grid;
                self.grid.hover(spot.index);
            }
            FIELD_AREA => self.zone = Zone::Header(0),
            DROPDOWN_AREA => self.zone = Zone::Header(spot.row),
            PILL_AREA => {
                self.zone = Zone::Pills;
                self.pills.hover(spot.index);
            }
            _ => {}
        }
    }

    fn click(&mut self, spot: Spot, _at: (f32, f32), env: &mut Env) -> Option<Nav> {
        // a click away from an open keyboard or list closes it (as Back does)
        let keyboard = self.field.keyboard.is_some() && spot.area != KEY_AREA;
        let list = (self.sort.open.is_some() || self.filter.open.is_some()) && spot.area != OPTION_AREA;
        (keyboard || list).then(|| self.key(Key::Back, env))
    }

    fn wheel(&mut self, down: bool, _env: &mut Env) -> Option<Nav> {
        if self.zone != Zone::Grid || self.field.keyboard.is_some() || self.sort.open.is_some() || self.filter.open.is_some() {
            return None;
        }
        self.grid.wheel(down).map(|_| Nav::Stay)
    }

    fn text(&mut self, c: char) -> bool {
        if self.kind != Kind2::Search {
            return false;
        }
        self.zone = Zone::Header(0);
        self.field.type_char(c)
    }

    fn key(&mut self, key: Key, _env: &mut Env) -> Nav {
        self.grab = false;
        // an open keyboard or dropdown takes every key
        if self.field.keyboard.is_some() {
            if let FieldNav::Search = self.field.key(key) {
                self.refresh();
            }
            return Nav::Stay;
        }
        let open = if self.sort.open.is_some() {
            Some(&mut self.sort)
        } else if self.filter.open.is_some() {
            Some(&mut self.filter)
        } else {
            None
        };
        if let Some(dropdown) = open {
            if let DropNav::Changed = dropdown.key(key) {
                self.refresh();
            }
            return Nav::Stay;
        }
        match self.zone {
            Zone::Header(i) => {
                if key == Key::Ok {
                    match (&self.kind, i) {
                        (Kind2::Search, _) => {
                            self.field.key(Key::Ok);
                        }
                        (_, 0) => {
                            self.sort.key(Key::Ok);
                        }
                        _ => {
                            self.filter.key(Key::Ok);
                        }
                    }
                    return Nav::Stay;
                }
                match key {
                    Key::Left => self.zone = Zone::Header(i.saturating_sub(1)),
                    Key::Right => self.zone = Zone::Header((i + 1).min(self.header_len() - 1)),
                    Key::Up => return if matches!(self.kind, Kind2::Folder { .. }) { Nav::Stay } else { Nav::Bar },
                    Key::Down => {
                        self.zone = if self.has_pills() {
                            self.pills.focus = self.pills.selected;
                            Zone::Pills
                        } else {
                            Zone::Grid
                        };
                    }
                    Key::Back => return Nav::Back,
                    _ => {}
                }
            }
            Zone::Pills => match key {
                Key::Left => self.pills.focus = self.pills.focus.saturating_sub(1),
                Key::Right => self.pills.focus = (self.pills.focus + 1).min(self.pills.labels.len() - 1),
                Key::Ok => {
                    self.pills.selected = self.pills.focus;
                    self.refresh();
                }
                Key::Up => self.zone = Zone::Header(0),
                Key::Down => self.zone = Zone::Grid,
                Key::Back => return Nav::Back,
                _ => {}
            },
            Zone::Grid => match self.grid.key(key) {
                GridNav::Up => {
                    self.zone = if self.has_pills() {
                        self.pills.focus = self.pills.selected;
                        Zone::Pills
                    } else {
                        Zone::Header(0)
                    };
                }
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
        let folder = matches!(self.kind, Kind2::Folder { .. });
        let header_y = if folder { 64.0 } else { 136.0 };
        let focus = |zone| focused && self.zone == zone;
        let mut lists: Vec<(&Dropdown, f32, usize)> = Vec::new();
        if self.kind == Kind2::Search {
            self.field.draw(ui, PAD, header_y, focus(Zone::Header(0)));
            if self.grid.arrived && !self.waiting_for_search() {
                let count = tr!("{} results", self.grid.len());
                ui.gfx.text(Font::Regular, 26.0, PAD + 900.0 + 28.0, header_y + 17.0, &count, MUTED, None);
            }
        } else {
            let title = self.title();
            let w = ui.gfx.text(Font::Bold, 52.0, PAD, header_y - 2.0, &title, TEXT, Some(900.0));
            if self.grid.arrived {
                let count = tr!("{} titles", self.grid.len());
                ui.gfx.text(Font::Regular, 26.0, PAD + w + 22.0, header_y + 22.0, &count, MUTED, None);
            }
            // the dropdowns on the right
            let mut x = 1920.0 - PAD;
            if matches!(self.kind, Kind2::Catalog { .. }) {
                x -= self.filter.width;
                self.filter.draw(ui, x, header_y, focus(Zone::Header(1)), 1);
                lists.push((&self.filter, x, 1));
                x -= 16.0;
            }
            x -= self.sort.width;
            self.sort.draw(ui, x, header_y, focus(Zone::Header(0)), 0);
            lists.push((&self.sort, x, 0));
        }
        if self.has_pills() {
            self.pills.draw(ui, PAD, header_y + 90.0, 1824.0, focus(Zone::Pills));
        }
        let top = if folder { self.grid_top() - 72.0 } else { self.grid_top() };
        if self.waiting_for_search() {
            ui.text_centered(Font::SemiBold, 30.0, 960.0, top + 140.0, t("Films, series, episodes, albums, artists and songs"), DIM);
            ui.text_centered(Font::Regular, 24.0, 960.0, top + 190.0, t("Press OK on the field, or just start typing."), DIM);
        } else {
            self.grid.draw(ui, top, 1080.0, focus(Zone::Grid));
        }
        for (dropdown, x, which) in lists {
            dropdown.draw_list(ui, x, header_y, which);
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
    fn arrows_move_seven_across() {
        let mut grid = grid(20);
        assert!(matches!(grid.key(Key::Up), GridNav::Up), "up from the top row leaves the grid");
        grid.key(Key::Down);
        assert_eq!(grid.focus, COLS);
        for _ in 0..COLS {
            grid.key(Key::Right);
        }
        assert_eq!(grid.focus, 2 * COLS - 1, "right stops at the row's end");
        grid.key(Key::Down);
        assert_eq!(grid.focus, 19, "down onto a short last row lands on its last card");
        grid.key(Key::Down);
        assert_eq!(grid.focus, 19, "down from the last row stays");
        for _ in 0..10 {
            grid.key(Key::Right);
        }
        assert_eq!(grid.focus, 19);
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
}
