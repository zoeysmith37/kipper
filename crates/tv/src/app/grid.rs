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
use super::theme::*;
use super::topbar::Tab;
use super::ui::{Ui, poster_height};
use super::worker::{Command, Event, Query};
use super::{Env, Nav, Page, State};

/// Cards asked for at once.
pub const PAGE: usize = 50;
const COLS: usize = 6;
const GAP: f32 = 32.0;
/// The side bar: the page's title, its filters and its sort, always a Left away from the grid.
pub const SIDE_W: f32 = 340.0;
/// Where the grid starts, right of the side bar.
const GRID_X: f32 = PAD + SIDE_W + 36.0;
/// The A–Z rail, right of the grid.
const RAIL_W: f32 = 44.0;
const GRID_RIGHT: f32 = 1920.0 - PAD - RAIL_W - 16.0;
const ART_W: f32 = (GRID_RIGHT - GRID_X - (COLS as f32 - 1.0) * GAP) / COLS as f32;
/// The pointer's area for a letter of the rail.
const RAIL_AREA: u8 = 14;
/// The side bar's controls: their height and the space between them.
const SIDE_ROW: f32 = 56.0;
const SIDE_GAP: f32 = 12.0;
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
    /// Left from the first column: to the side bar
    Left,
    /// Right from the last column: to the A–Z rail
    Right,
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
            Key::Left => return GridNav::Left,
            Key::Right if self.focus % COLS < COLS - 1 && self.focus + 1 < len => self.focus += 1,
            Key::Right if self.focus % COLS == COLS - 1 => return GridNav::Right,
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
        let x_of = |col: usize| GRID_X + col as f32 * (ART_W + GAP);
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
        ui.gfx.clip(Some(Rect::new(GRID_X - 24.0, top, GRID_RIGHT - GRID_X + 48.0, height)));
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
        ui.gfx.gradient(Rect::new(GRID_X - 24.0, top, GRID_RIGHT - GRID_X + 48.0, 24.0), BG, BG.alpha(0.0), true);
        ui.gfx.gradient(Rect::new(GRID_X - 24.0, bottom - 32.0, GRID_RIGHT - GRID_X + 48.0, 32.0), BG.alpha(0.0), BG, true);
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
    counted: Option<Query>,
    started: bool,
    /// focus moves into the grid once the first page arrives
    grab: bool,
    /// the side bar's place the focus left it from, to go back to
    side_return: usize,
    /// the rail's letter last chosen, and the key of the count asked for it
    rail_focus: usize,
    rail_key: u64,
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
            counted: None,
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
        for (index, letter) in LETTERS.iter().enumerate() {
            let cy = top + step * (index as f32 + 0.5);
            let r = Rect::new(x, cy - step / 2.0, RAIL_W, step);
            ui.hit(r, Spot::new(RAIL_AREA, 0, index));
            let lit = in_rail == Some(index);
            if lit {
                ui.gfx.rect(Rect::new(x + 4.0, cy - 16.0, RAIL_W - 8.0, 32.0), 16.0, TEXT);
            }
            let ink = if lit { BG } else if in_rail.is_some() { TEXT } else { MUTED };
            ui.text_centered(Font::SemiBold, 19.0, x + RAIL_W / 2.0, cy - 12.0, letter, ink);
        }
    }

    /// The side bar's search box, as typed (the list narrows to names with it in).
    fn filter(&self) -> Option<String> {
        Some(self.field.applied.trim().to_string()).filter(|s| !s.is_empty())
    }

    /// The rail shows while the list is in name order (where "the first one starting with M" means something).
    fn rail_shown(&self) -> bool {
        self.kind != Kind2::Search && SORTS[self.sort.selected.min(SORTS.len() - 1)].1 == Sort::Name
    }

    /// Goes to the first item starting with the rail's letter `index` ("#" is the top): the server counts the
    /// names before that letter, and that's its place.
    fn jump_to_letter(&mut self, index: usize, worker: &super::worker::Worker) {
        if index == 0 {
            self.grid.focus = 0;
            self.zone = Zone::Grid;
            return;
        }
        if let (Query::Browse(browse), _) = self.query() {
            self.rail_key = super::worker::next_key();
            let counting = Browse { name_before: Some(LETTERS[index.min(26)].to_string()), ..browse };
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
                items
            }
            Kind2::Search => vec![HeaderItem::Field],
            Kind2::Artist { .. } => vec![HeaderItem::Field, HeaderItem::PlayAll, HeaderItem::Shuffle, HeaderItem::Mix, HeaderItem::Sort],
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
            _ => None,
        }
    }

    /// The dropdown that's open, if one is.
    fn open_dropdown(&mut self) -> Option<&mut Dropdown> {
        [&mut self.sort, &mut self.library, &mut self.genre].into_iter().find(|d| d.open.is_some())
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
        // a click away from an open keyboard or list closes it (as Back does)
        let keyboard = self.field.keyboard.is_some() && spot.area != KEY_AREA;
        let list = self.open_dropdown().is_some() && spot.area != OPTION_AREA;
        (keyboard || list).then(|| self.key(Key::Back, env))
    }

    fn wheel(&mut self, down: bool, _env: &mut Env) -> Option<Nav> {
        if self.zone != Zone::Grid || self.field.keyboard.is_some() || self.open_dropdown().is_some() {
            return None;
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
            Zone::Grid if key == Key::Down && self.grid.len() > 0 && self.grid.focus / COLS == (self.grid.len() - 1) / COLS => return Nav::Below,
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
                    self.unwatched_key = super::worker::next_key();
                    self.unwatched_count = None;
                    ui.worker.send(Command::Grid { key: self.unwatched_key, query, start: 0, count: 1 });
                }
            }
            // the focused title's backdrop, top right, fading into the page
            if let Some(card) = self.grid.focused() {
                let r = Rect::new(740.0, 0.0, 1180.0, 520.0);
                ui.picture_blurred(card.backdrop.as_deref(), card.blur.as_deref(), r, 0.0, 1.0, 1280);
                ui.gfx.gradient(r, BG, Color(BG.0, BG.1, BG.2, 0.45), false);
                ui.gfx.gradient(Rect::new(0.0, 200.0, 1920.0, 320.0), Color(BG.0, BG.1, BG.2, 0.0), BG, true);
            }
        }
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
                summary.push(tr!("{} titles", self.grid.len()));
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
        } else {
            self.grid.draw(ui, top, 1080.0, focus(Zone::Grid));
        }
        if self.rail_shown() && self.grid.len() > 0 {
            self.draw_rail(ui, focused);
        }
        for (item, y, which) in lists {
            let dropdown = match item {
                HeaderItem::Library => &self.library,
                HeaderItem::Genre => &self.genre,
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
        let len = 2 * COLS + 3;
        let mut grid = grid(len);
        assert!(matches!(grid.key(Key::Up), GridNav::Up), "up from the top row leaves the grid");
        grid.key(Key::Down);
        assert_eq!(grid.focus, COLS);
        for _ in 0..COLS {
            grid.key(Key::Right);
        }
        assert_eq!(grid.focus, 2 * COLS - 1, "right stops at the row's end");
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
        let mut grid = grid(COLS * 40);
        grid.focus = COLS * 30;
        assert!(matches!(grid.key(Key::Left), GridNav::Left), "a long way down, the filters are one press away");
        grid.focus = COLS * 30 + 2;
        assert!(matches!(grid.key(Key::Left), GridNav::Stay));
        assert_eq!(grid.focus, COLS * 30 + 1);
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
}

