//! A series' or film's page: its art and facts, a row of actions (play, favourite, mark as watched, similar), then
//! its seasons and episodes (a film: more like it). Similar swaps the episodes for a shelf of its own. The page opens
//! at the episode it came from, or at the one to watch next.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use kipper_jf::model::{Card, Kind, Show};

use crate::gfx::{Color, Font, Icon, Rect};
use crate::platform::Key;

use super::feed::DETAIL_SHADE;
use super::i18n::{t, tr};
use super::pointer::{self, Spot};
use super::theme::*;
use super::ui::{Backdrop, HeroSize, HeroView, Look, Ui, row_arrow_spots, row_scroll};
use super::worker::{Command, Event, Query};
use super::{Env, Nav, Page, State};


/// The pointer's areas: an action (by its place in the row), a season tab, a tool (mark, sort), an episode, a
/// card of Similar.
const ACTION_AREA: u8 = 50;
const SEASON_AREA: u8 = 51;
const TOOL_AREA: u8 = 52;
const EPISODE_AREA: u8 = 53;
const EXTRA_AREA: u8 = 54;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Play,
    Favourite,
    Watched,
    Similar,
    Cast,
    Extras,
    Collection,
    About,
}

impl Action {
    /// The shelf the button opens.
    fn shelf(self) -> Option<Shelf> {
        match self {
            Action::Similar => Some(Shelf::Similar),
            Action::Cast => Some(Shelf::Cast),
            Action::Extras => Some(Shelf::Extras),
            Action::Collection => Some(Shelf::Collection),
            _ => None,
        }
    }

    fn hint(self, favourite: bool, watched: bool) -> String {
        match self {
            Action::Play => String::new(),
            Action::Favourite => if favourite { t("Remove from favourites") } else { t("Add to favourites") }.into(),
            Action::Watched => if watched { t("Mark as unwatched") } else { t("Mark as watched") }.into(),
            Action::Similar => t("More like this").into(),
            Action::Cast => t("Cast & crew").into(),
            Action::Extras => t("Extras").into(),
            Action::Collection => t("Collection").into(),
            Action::About => t("About").into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    Actions,
    Seasons,
    Tools,
    Episodes,
    Extra,
}

/// What the shelf under the actions shows in place of the episodes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Shelf {
    Similar,
    Cast,
    Extras,
    Collection,
}

/// The shelf in place of the episodes.
struct Extra {
    shelf: Shelf,
    cards: Option<Vec<Card>>,
    focus: usize,
    scroll: f32,
    key: u64,
}

pub struct ShowPage {
    id: String,
    /// the card the page was opened from, for the hero while the page loads
    card: Card,
    /// an episode the page was opened from: its season opens and it gets the focus
    from: Option<Card>,
    show: Option<Show>,
    failed: bool,
    backdrop: Backdrop,
    zone: Zone,
    action: usize,
    season: usize,
    season_focus: usize,
    /// when the focus came to rest on a season tab (it opens after a moment)
    season_rest: Option<Instant>,
    tabs_scroll: f32,
    tool: usize,
    episodes: HashMap<String, Vec<Card>>,
    requested: HashSet<String>,
    /// a list that couldn't be had: its id, how many times in a row, and when it's asked again
    list_retry: Option<(String, u32, Instant)>,
    newest_first: bool,
    episode_focus: usize,
    episode_scroll: f32,
    extra: Option<Extra>,
    /// the focus was placed once the page loaded
    placed: bool,
}

/// under the top bar
const TOP: f32 = 150.0;
const SHELF_TOP: f32 = 640.0;
const EP_W: f32 = 420.0;
const EP_H: f32 = 236.0;
const EP_STEP: f32 = 468.0;
const PERSON_D: f32 = 180.0;
const PERSON_STEP: f32 = 222.0;

/// Someone in the cast: a round portrait (their initials while there's none), the name and the part.
fn draw_person(ui: &mut Ui, card: &Card, x: f32, y: f32, focused: bool) {
    let r = Rect::new(x, y, PERSON_D, PERSON_D);
    let art = if focused { r.scaled(1.06) } else { r };
    if focused {
        ui.gfx.rect(art.inset(-5.0), art.w / 2.0 + 5.0, TEXT);
    }
    ui.gfx.rect(art, art.w / 2.0, Color(0.16, 0.16, 0.19, 1.0));
    let drawn = ui.picture_blurred(card.poster.as_deref(), None, art, art.w / 2.0, 1.0, kipper_jf::model::POSTER_WIDTH);
    if !drawn {
        let initials: String = card.title.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect();
        ui.text_centered(Font::Bold, 52.0, art.x + art.w / 2.0, art.y + art.h / 2.0 - 32.0, &initials, DIM);
    }
    let text_y = y + PERSON_D + 18.0;
    let w = PERSON_STEP - 20.0;
    let name = ui_fit(ui, &card.title, w, 21.0, Font::SemiBold);
    ui.text_centered(Font::SemiBold, 21.0, x + PERSON_D / 2.0, text_y, &name, if focused { TEXT } else { Color(0.96, 0.96, 0.97, 0.92) });
    if !card.description.is_empty() {
        let role = ui_fit(ui, &card.description, w, 18.0, Font::Regular);
        ui.text_centered(Font::Regular, 18.0, x + PERSON_D / 2.0, text_y + 30.0, &role, DIM);
    }
}

/// `text`, cut with an ellipsis to fit `w`.
fn ui_fit(ui: &mut Ui, text: &str, w: f32, size: f32, font: Font) -> String {
    if ui.gfx.measure(font, size, text) <= w {
        return text.to_string();
    }
    let mut out: String = text.to_string();
    while !out.is_empty() && ui.gfx.measure(font, size, &format!("{out}…")) > w {
        out.pop();
    }
    format!("{}…", out.trim_end())
}

impl ShowPage {
    /// `id`: the series or film; `card`: what it was opened from (an episode opens its series at itself).
    pub fn new(id: String, card: Card, from: Option<Card>) -> ShowPage {
        ShowPage {
            id,
            card,
            from,
            show: None,
            failed: false,
            backdrop: Backdrop::default(),
            zone: Zone::Actions,
            action: 0,
            season: 0,
            season_focus: 0,
            season_rest: None,
            tabs_scroll: 0.0,
            tool: 0,
            episodes: HashMap::new(),
            requested: HashSet::new(),
            list_retry: None,
            newest_first: false,
            episode_focus: 0,
            episode_scroll: 0.0,
            extra: None,
            placed: false,
        }
    }

    fn is_series(&self) -> bool {
        self.show.as_ref().map_or(self.card.kind == Kind::Series || self.from.is_some(), |show| show.card.kind == Kind::Series)
    }

    fn actions(&self) -> Vec<Action> {
        let mut out = vec![Action::Play, Action::Favourite, Action::Watched, Action::About, Action::Similar];
        if let Some(show) = &self.show {
            if !show.people.is_empty() {
                out.push(Action::Cast);
            }
            if !show.extras.is_empty() {
                out.push(Action::Extras);
            }
            if show.collection.is_some() {
                out.push(Action::Collection);
            }
        }
        out
    }

    /// The season shown's id.
    fn list_id(&self) -> Option<String> {
        self.show.as_ref()?.seasons.get(self.season).map(|s| s.id.clone())
    }

    fn episodes(&self) -> Option<Vec<Card>> {
        let mut list = self.episodes.get(&self.list_id()?)?.clone();
        if self.newest_first {
            list.reverse();
        }
        Some(list)
    }

    /// What play starts: the series' next episode, else the first one listed; a film itself.
    fn to_play(&self) -> Option<Card> {
        let show = self.show.as_ref()?;
        if show.card.kind != Kind::Series {
            return Some(show.card.clone());
        }
        show.up_next.clone().or_else(|| self.episodes()?.first().cloned())
    }

    fn retry_list(&mut self, worker: &super::worker::Worker, now: Instant) {
        if let Some((id, _, at)) = &self.list_retry
            && now >= *at
            && self.list_id().as_ref() == Some(id)
            && !self.requested.contains(id)
        {
            self.request_list(worker);
        }
    }

    fn request_list(&mut self, worker: &super::worker::Worker) {
        if let Some(season_id) = self.list_id()
            && self.requested.insert(season_id.clone())
        {
            worker.send(Command::Episodes { series_id: self.id.clone(), season_id });
        }
    }

    fn select_season(&mut self, index: usize, worker: &super::worker::Worker) {
        if index != self.season {
            self.season = index;
            self.episode_focus = 0;
            self.episode_scroll = 0.0;
        }
        self.request_list(worker);
    }

    fn open_similar(&mut self, worker: &super::worker::Worker) {
        self.open_shelf(Shelf::Similar, worker);
    }

    /// Puts a shelf in place of the episodes: cast and extras came with the page, the others are asked for.
    fn open_shelf(&mut self, shelf: Shelf, worker: &super::worker::Worker) {
        let show = self.show.as_ref();
        let (cards, key) = match shelf {
            Shelf::Cast => (show.map(|s| s.people.clone()), 0),
            Shelf::Extras => (show.map(|s| s.extras.clone()), 0),
            Shelf::Similar | Shelf::Collection => {
                let key = super::worker::next_key();
                let query = match (shelf, show.and_then(|s| s.collection.as_ref())) {
                    (Shelf::Collection, Some(set)) => {
                        Query::Browse(kipper_jf::api::Browse { parent: Some(set.id.clone()), ..Default::default() })
                    }
                    _ => Query::Similar(self.id.clone()),
                };
                worker.send(Command::Grid { key, query, start: 0, count: 60 });
                (None, key)
            }
        };
        self.extra = Some(Extra { shelf, cards, focus: 0, scroll: 0.0, key });
    }

    /// The shelf's heading.
    fn shelf_title(&self, shelf: Shelf) -> String {
        match shelf {
            Shelf::Similar => t("More like this").into(),
            Shelf::Cast => t("Cast & crew").into(),
            Shelf::Extras => t("Extras").into(),
            Shelf::Collection => self.show.as_ref().and_then(|s| s.collection.as_ref()).map(|c| c.title.clone()).unwrap_or_default(),
        }
    }

    /// "Continue S2 · E5", "Watch S1 · E1", or for a film "Watch" / "Continue".
    fn play_label(&self) -> String {
        let Some(card) = self.to_play() else { return t("Watch").into() };
        let resume = card.progress.is_some_and(|p| p > 0.0 && p < 0.98);
        let episode = match &card.episode {
            Some(e) if card.kind == Kind::Episode && !e.number.is_empty() => {
                Some(format!("{} · {}", tr!("S{}", e.season), tr!("E{}", e.number)))
            }
            _ => None,
        };
        match (episode, resume) {
            (Some(episode), true) => tr!("Continue {}", episode),
            (Some(episode), false) => tr!("Watch {}", episode),
            (None, true) => t("Continue").to_string(),
            (None, false) => t("Watch").to_string(),
        }
    }

    fn label_for_season(&self, index: usize) -> String {
        match self.show.as_ref().and_then(|show| show.seasons.get(index)) {
            Some(season) if !season.name.is_empty() => season.name.clone(),
            Some(season) => tr!("Season {}", season.number.unwrap_or(index as u32 + 1)),
            None => String::new(),
        }
    }

    fn key_actions(&mut self, key: Key, env: &mut Env) -> Nav {
        let actions = self.actions();
        match key {
            Key::Up => return Nav::Bar,
            Key::Left => self.action = self.action.saturating_sub(1),
            Key::Right => self.action = (self.action + 1).min(actions.len() - 1),
            Key::Down => {
                if self.extra.is_some() {
                    self.zone = Zone::Extra;
                } else if self.show.as_ref().is_some_and(|s| !s.seasons.is_empty()) {
                    self.season_focus = self.season;
                    self.zone = Zone::Seasons;
                } else {
                    self.zone = Zone::Episodes;
                }
            }
            Key::Ok => match actions[self.action] {
                Action::Play => {
                    if let Some(card) = self.to_play() {
                        return Nav::Play(card);
                    }
                }
                Action::Favourite => {
                    if let Some(show) = self.show.as_mut() {
                        show.card.favourite = !show.card.favourite;
                        env.worker.send(Command::SetFavourite(self.id.clone(), show.card.favourite));
                    }
                }
                Action::Watched => {
                    if let Some(show) = self.show.as_mut() {
                        show.card.watched = !show.card.watched;
                        env.worker.send(Command::SetPlayed(self.id.clone(), show.card.watched));
                        // every episode shown follows
                        for list in self.episodes.values_mut() {
                            for card in list.iter_mut() {
                                card.watched = show.card.watched;
                                card.progress = show.card.watched.then_some(1.0);
                            }
                        }
                        env.state.watched += 1;
                    }
                }
                Action::About => {
                    if let Some(show) = &self.show {
                        return Nav::Push(Box::new(AboutPage::new(show.clone())));
                    }
                }
                action => {
                    let shelf = action.shelf().unwrap_or(Shelf::Similar);
                    match &self.extra {
                        // pressed again: a series goes back to its episodes, a film to more like it
                        Some(extra) if extra.shelf == shelf => {
                            if self.is_series() {
                                self.extra = None;
                            } else if shelf != Shelf::Similar {
                                self.open_shelf(Shelf::Similar, env.worker);
                            }
                        }
                        _ => self.open_shelf(shelf, env.worker),
                    }
                }
            },
            Key::Back => return Nav::Back,
            _ => {}
        }
        Nav::Stay
    }
}

impl Page for ShowPage {
    fn wants_bar(&self) -> bool {
        true
    }

    fn shown(&mut self, env: &mut Env) {
        if self.show.is_none() {
            env.worker.send(Command::Show(self.id.clone()));
        }
    }

    fn event(&mut self, event: &Event, env: &mut Env) {
        match event {
            Event::Show(show) if show.card.id == self.id => {
                self.show = Some(show.clone());
                // the season of the episode we came from opens, else the season of the one to watch next
                let anchor = self.from.as_ref().or(show.up_next.as_ref());
                if let Some(season_id) = anchor.and_then(|c| c.episode.as_ref()).map(|e| e.season_id.clone())
                    && let Some(index) = show.seasons.iter().position(|s| s.id == season_id)
                {
                    self.season = index;
                }
                if show.card.kind == Kind::Series {
                    self.request_list(env.worker);
                } else if self.extra.is_none() {
                    // a film has no episodes: more like it instead
                    self.open_similar(env.worker);
                }
            }
            Event::ShowFailed(id) if *id == self.id => self.failed = true,
            Event::EpisodesFailed(id) if self.requested.contains(id) => {
                if !self.episodes.contains_key(id) {
                    self.requested.remove(id);
                    let failures = match &self.list_retry {
                        Some((held, failures, _)) if held == id => failures + 1,
                        _ => 1,
                    };
                    self.list_retry = Some((id.clone(), failures, Instant::now() + super::feed::retry_delay(failures)));
                }
            }
            Event::Episodes(id, cards) if self.requested.contains(id) => {
                if self.list_retry.as_ref().is_some_and(|(held, ..)| held == id) {
                    self.list_retry = None;
                }
                self.episodes.insert(id.clone(), cards.clone());
            }
            Event::Favourite(id, on) if *id == self.id => {
                if let Some(show) = self.show.as_mut() {
                    show.card.favourite = *on;
                }
            }
            Event::Played(id, on) if *id == self.id => {
                if let Some(show) = self.show.as_mut() {
                    show.card.watched = *on;
                }
            }
            Event::Grid { key, page, .. } => {
                if let Some(extra) = self.extra.as_mut().filter(|e| e.key == *key) {
                    extra.cards = Some(page.cards.clone());
                }
            }
            Event::GridFailed(key) => {
                if let Some(extra) = self.extra.as_mut().filter(|e| e.key == *key) {
                    extra.cards = Some(Vec::new());
                }
            }
            _ => {}
        }
    }

    fn hover(&mut self, spot: Spot) {
        if self.failed {
            return;
        }
        self.placed = true;
        match spot.area {
            ACTION_AREA => {
                self.zone = Zone::Actions;
                self.action = spot.index;
            }
            // a season opens on a click (not on resting there, as with the arrows: the pointer passes over tabs)
            SEASON_AREA => {
                self.zone = Zone::Seasons;
                self.season_focus = spot.index;
                self.season_rest = None;
            }
            TOOL_AREA => {
                self.zone = Zone::Tools;
                self.tool = spot.index.min(1);
            }
            EPISODE_AREA => {
                self.zone = Zone::Episodes;
                self.episode_focus = spot.index;
            }
            EXTRA_AREA => {
                if let Some(extra) = self.extra.as_mut() {
                    self.zone = Zone::Extra;
                    extra.focus = spot.index;
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, key: Key, env: &mut Env) -> Nav {
        if self.failed {
            return if key == Key::Back { Nav::Back } else { Nav::Stay };
        }
        self.placed = true;
        match self.zone {
            Zone::Actions => return self.key_actions(key, env),
            Zone::Seasons => {
                let count = self.show.as_ref().map(|s| s.seasons.len()).unwrap_or(0);
                match key {
                    Key::Left => {
                        self.season_focus = self.season_focus.saturating_sub(1);
                        self.season_rest = Some(Instant::now());
                    }
                    Key::Right => {
                        if self.season_focus + 1 < count {
                            self.season_focus += 1;
                            self.season_rest = Some(Instant::now());
                        } else {
                            self.tool = 0;
                            self.zone = Zone::Tools;
                        }
                    }
                    Key::Ok => {
                        self.season_rest = None;
                        self.select_season(self.season_focus, env.worker);
                    }
                    Key::Up => self.zone = Zone::Actions,
                    Key::Down => self.zone = Zone::Episodes,
                    Key::Back => return Nav::Back,
                    _ => {}
                }
            }
            Zone::Tools => match key {
                Key::Left => {
                    if self.tool == 0 {
                        self.season_focus = self.show.as_ref().map(|s| s.seasons.len().saturating_sub(1)).unwrap_or(0);
                        self.zone = Zone::Seasons;
                    } else {
                        self.tool = 0;
                    }
                }
                Key::Right => self.tool = 1,
                Key::Ok if self.tool == 0 => {
                    // the season, marked watched (or unwatched when it all is)
                    if let Some(id) = self.list_id() {
                        let all = self.episodes().is_some_and(|list| list.iter().all(|c| c.watched));
                        if let Some(list) = self.episodes.get_mut(&id) {
                            for card in list.iter_mut() {
                                card.watched = !all;
                                card.progress = (!all).then_some(1.0);
                            }
                        }
                        env.worker.send(Command::SetPlayed(id, !all));
                        env.state.watched += 1;
                    }
                }
                Key::Ok => {
                    self.newest_first = !self.newest_first;
                    self.episode_focus = 0;
                }
                Key::Up => self.zone = Zone::Actions,
                Key::Down => self.zone = Zone::Episodes,
                Key::Back => return Nav::Back,
                _ => {}
            },
            Zone::Episodes => {
                let len = self.episodes().map(|l| l.len()).unwrap_or(0);
                match key {
                    Key::Left => self.episode_focus = self.episode_focus.saturating_sub(1),
                    Key::Right => self.episode_focus = (self.episode_focus + 1).min(len.saturating_sub(1)),
                    Key::Down => return Nav::Below,
                    Key::Up => {
                        if self.show.as_ref().is_some_and(|s| !s.seasons.is_empty()) {
                            self.season_focus = self.season;
                            self.zone = Zone::Seasons;
                        } else {
                            self.zone = Zone::Actions;
                        }
                    }
                    Key::Ok => {
                        if let Some(card) = self.episodes().and_then(|list| list.get(self.episode_focus).cloned()) {
                            return Nav::Play(card);
                        }
                    }
                    Key::Back => return Nav::Back,
                    _ => {}
                }
            }
            Zone::Extra => {
                let Some(extra) = self.extra.as_mut() else {
                    self.zone = Zone::Episodes;
                    return Nav::Stay;
                };
                let len = extra.cards.as_ref().map(|c| c.len()).unwrap_or(0);
                match key {
                    Key::Left => extra.focus = extra.focus.saturating_sub(1),
                    Key::Right => extra.focus = (extra.focus + 1).min(len.saturating_sub(1)),
                    Key::Up => self.zone = Zone::Actions,
                    Key::Ok => {
                        if let Some(card) = extra.cards.as_ref().and_then(|c| c.get(extra.focus)) {
                            return Nav::Open(card.clone());
                        }
                    }
                    Key::Back => {
                        if self.is_series() {
                            self.extra = None;
                            self.zone = Zone::Episodes;
                        } else {
                            return Nav::Back;
                        }
                    }
                    _ => {}
                }
            }
        }
        Nav::Stay
    }

    fn draw(&mut self, ui: &mut Ui, _state: &State, focused: bool) {
        self.retry_list(ui.worker, Instant::now());
        // a season tab the focus rested on opens
        if let Some(at) = self.season_rest
            && at.elapsed() >= Duration::from_millis(500)
        {
            self.season_rest = None;
            self.select_season(self.season_focus, ui.worker);
        }
        // the focus starts on play, or on the episode the page was opened from; the list opens at that episode, or
        // at the one to watch next (in place, not sliding there from the first)
        if !self.placed && let Some(show) = &self.show {
            let anchor = match &self.from {
                Some(from) => Some((from.id.clone(), true)),
                None => show.up_next.as_ref().map(|next| (next.id.clone(), false)),
            };
            match anchor {
                Some((id, take_focus)) => {
                    if let Some(list) = self.episodes() {
                        if let Some(index) = list.iter().position(|c| c.id == id) {
                            self.episode_focus = index;
                            self.episode_scroll = index.saturating_sub(2) as f32 * EP_STEP;
                            if take_focus {
                                self.zone = Zone::Episodes;
                            }
                        }
                        self.placed = true;
                    }
                }
                None => self.placed = true,
            }
        }

        let card = self.show.as_ref().map(|s| s.card.clone()).unwrap_or_else(|| self.card.clone());
        let preview = card.image.clone();
        ui.backdrop(&mut self.backdrop, card.backdrop.clone().or(card.image.clone()), preview, &DETAIL_SHADE);

        if self.failed {
            ui.gfx.text(Font::Bold, 48.0, PAD, 200.0, t("Couldn’t load"), TEXT, None);
            ui.gfx.text(Font::Regular, 26.0, PAD, 280.0, t("Press Back to return."), MUTED, None);
            return;
        }
        // an episode opened us: until the series arrives, its series' name and art stand in
        let hero_card = if self.show.is_none() && self.card.kind == Kind::Episode {
            Card { kind: Kind::Series, description: String::new(), episode: None, ..self.card.clone() }
        } else {
            card
        };
        let hero = HeroView {
            card: &hero_card,
            logo: hero_card.logo.as_deref(),
            logo_known: true,
            size: HeroSize::Detail,
            lines: 3,
            width: 980.0,
            // the genres and the actions keep their place under it, however long the description
            max_bottom: SHELF_TOP - 64.0 - 24.0 - 52.0 - if hero_card.genres.is_empty() { 0.0 } else { 6.0 },
        };
        let bottom = ui.hero(PAD, TOP, &hero, 1.0);
        if !hero_card.genres.is_empty() {
            ui.gfx.text(Font::Regular, 21.0, PAD, bottom + 10.0, &hero_card.genres.join(" · "), DIM, Some(980.0));
        }
        let actions_y = (bottom + 52.0).min(SHELF_TOP - 64.0 - 24.0);
        self.draw_actions(ui, actions_y, focused);
        self.draw_shelf(ui, focused);
    }
}

impl ShowPage {
    fn draw_actions(&mut self, ui: &mut Ui, y: f32, focused: bool) {
        let Some(show) = self.show.clone() else {
            ui.skeleton(Rect::new(PAD, y, 260.0, 64.0), 32.0);
            for index in 0..3 {
                ui.skeleton(Rect::new(PAD + 276.0 + index as f32 * 80.0, y, 64.0, 64.0), 32.0);
            }
            return;
        };
        let actions = self.actions();
        self.action = self.action.min(actions.len() - 1);
        let in_actions = focused && self.zone == Zone::Actions;
        let mut x = PAD;
        let mut hint = String::new();
        for (index, action) in actions.iter().enumerate() {
            let look = Look::new(in_actions && index == self.action, false);
            match action {
                Action::Play => {
                    let label = self.play_label();
                    let w = glass_pill(ui, x, y, &label, look);
                    ui.hit(Rect::new(x, y, w, 64.0), Spot::new(ACTION_AREA, 0, index));
                    x += w + 16.0;
                }
                other => {
                    let (icon, selected) = match other {
                        Action::Favourite => (Icon::Heart, show.card.favourite),
                        Action::Watched => (if show.card.watched { Icon::CheckCircle } else { Icon::Check }, show.card.watched),
                        other => {
                            let icon = match other {
                                Action::Cast => Icon::User,
                                Action::Extras => Icon::Film,
                                Action::Collection => Icon::Rows,
                                Action::About => Icon::Info,
                                _ => Icon::Grid,
                            };
                            let open = self.extra.as_ref().is_some_and(|e| Some(e.shelf) == other.shelf());
                            (icon, open && (self.is_series() || *other != Action::Similar))
                        }
                    };
                    glass_circle(ui, x + 32.0, y + 32.0, icon, Look::new(look.focused, selected));
                    ui.hit(Rect::new(x, y, 64.0, 64.0), Spot::new(ACTION_AREA, 0, index));
                    x += 64.0 + 16.0;
                }
            }
            if look.focused {
                hint = action.hint(show.card.favourite, show.card.watched);
            }
        }
        // the hint for the button with the focus, or how much is left of what play starts
        let hint_x = x + 14.0;
        if !hint.is_empty() {
            ui.gfx.text(Font::SemiBold, 20.0, hint_x, y + 20.0, &hint, MUTED, Some(1872.0 - hint_x));
        } else if let Some(next) = self.to_play() {
            ui.resume_line(&next, hint_x, y + 20.0, 140.0, 1.0);
        }
    }

    fn draw_shelf(&mut self, ui: &mut Ui, focused: bool) {
        let head_y = SHELF_TOP;
        let cards_y = head_y + 48.0 + 6.0 + 24.0;
        let title = self.extra.as_ref().map(|e| self.shelf_title(e.shelf));
        if let Some(extra) = self.extra.as_mut() {
            let title = title.unwrap_or_default();
            ui.gfx.text(Font::SemiBold, 28.0, PAD, head_y + 6.0, &title, Color(0.96, 0.96, 0.97, 0.92), None);
            let people = extra.shelf == Shelf::Cast;
            let step = if people { PERSON_STEP } else { CARD_STEP };
            match &extra.cards {
                None => {
                    for slot in 0..4 {
                        ui.skeleton(Rect::new(PAD + slot as f32 * CARD_STEP, cards_y, CARD_W, CARD_H), RADIUS);
                    }
                }
                Some(cards) if cards.is_empty() => {
                    ui.text_centered(Font::SemiBold, 28.0, 960.0, cards_y + 80.0, t("Nothing here yet"), DIM);
                }
                Some(cards) => {
                    let (shown, lead) = if people { (8, 6) } else { (4, 3) };
                    extra.scroll = row_scroll(extra.scroll, extra.focus, lead, step, ui.dt);
                    for (index, card) in cards.iter().enumerate() {
                        let x = PAD + index as f32 * step - extra.scroll;
                        if x < -step || x > 1920.0 {
                            continue;
                        }
                        let focus = focused && self.zone == Zone::Extra && index == extra.focus;
                        if people {
                            ui.hit(Rect::new(x, cards_y, PERSON_D, PERSON_D + 84.0), Spot::new(EXTRA_AREA, 0, index));
                            draw_person(ui, card, x, cards_y, focus);
                        } else {
                            ui.hit(Rect::new(x, cards_y, CARD_W, CARD_H + 84.0), Spot::new(EXTRA_AREA, 0, index));
                            ui.card(card, Rect::new(x, cards_y, CARD_W, CARD_H), focus, 1.0);
                        }
                    }
                    let (left, right) = row_arrow_spots(cards.len(), extra.scroll, step, shown, lead);
                    let spot = |index| Spot::new(EXTRA_AREA, 0, index);
                    let mid = if people { PERSON_D / 2.0 } else { CARD_H / 2.0 };
                    ui.row_arrows(cards_y + mid, left.map(spot), right.map(spot));
                }
            }
            return;
        }
        if self.show.is_none() {
            return;
        }
        self.draw_season_head(ui, head_y, focused);
        match self.episodes() {
            None => {
                if self.show.as_ref().is_some_and(|s| s.seasons.is_empty()) {
                    ui.text_centered(Font::SemiBold, 28.0, 960.0, cards_y + 80.0, t("Nothing here yet"), DIM);
                    return;
                }
                for slot in 0..4 {
                    let x = PAD + slot as f32 * EP_STEP;
                    ui.skeleton(Rect::new(x, cards_y, EP_W, EP_H), RADIUS);
                    ui.skeleton(Rect::new(x, cards_y + EP_H + 22.0, EP_W * 0.72, 20.0), 6.0);
                    ui.skeleton(Rect::new(x, cards_y + EP_H + 54.0, EP_W * 0.86, 16.0), 6.0);
                }
            }
            Some(list) if list.is_empty() => {
                ui.text_centered(Font::SemiBold, 28.0, 960.0, cards_y + 80.0, t("Nothing here yet"), DIM);
            }
            Some(list) => {
                self.episode_focus = self.episode_focus.min(list.len() - 1);
                self.episode_scroll = row_scroll(self.episode_scroll, self.episode_focus, 2, EP_STEP, ui.dt);
                for (index, card) in list.iter().enumerate() {
                    let x = PAD + index as f32 * EP_STEP - self.episode_scroll;
                    if x < -EP_STEP || x > 1920.0 {
                        continue;
                    }
                    let focus = focused && self.zone == Zone::Episodes && index == self.episode_focus;
                    ui.hit(Rect::new(x, cards_y, EP_W, EP_H + 110.0), Spot::new(EPISODE_AREA, 0, index));
                    ui.episode(card, Rect::new(x, cards_y, EP_W, EP_H), focus, 1.0);
                }
                let (left, right) = row_arrow_spots(list.len(), self.episode_scroll, EP_STEP, 4, 2);
                let spot = |index| Spot::new(EPISODE_AREA, 0, index);
                ui.row_arrows(cards_y + EP_H / 2.0, left.map(spot), right.map(spot));
                for card in list.iter().skip((self.episode_scroll / EP_STEP) as usize + 4).take(2) {
                    if let Some(url) = &card.image {
                        ui.images.prefetch(ui.worker, url, super::ui::CARD_PICTURE);
                    }
                }
            }
        }
    }

    fn draw_season_head(&mut self, ui: &mut Ui, y: f32, focused: bool) {
        let Some(show) = self.show.clone() else { return };
        // the tools on the right first: the tabs get what's left
        let all_watched = self.episodes().is_some_and(|list| !list.is_empty() && list.iter().all(|c| c.watched));
        let mark_label = if all_watched { t("Mark season as unwatched") } else { t("Mark season as watched") };
        let sort_label = if self.newest_first { t("Newest first") } else { t("Oldest first") };
        let tool_w = |ui: &mut Ui, label: &str| ui.gfx.measure(Font::SemiBold, 22.0, label) + 2.0 * 20.0 + 22.0 * 1.1 + 12.0;
        let mark_w = tool_w(ui, mark_label);
        let sort_w = tool_w(ui, sort_label);
        let tools_x = 1872.0 - sort_w - 6.0 - mark_w;
        let in_tools = focused && self.zone == Zone::Tools;
        ui.pill_plain(tools_x, y, 48.0, mark_label, Some(Icon::Check), 22.0, Look::new(in_tools && self.tool == 0, false));
        ui.pill_plain(tools_x + mark_w + 6.0, y, 48.0, sort_label, Some(Icon::Sort), 22.0, Look::new(in_tools && self.tool == 1, false));
        ui.hit(Rect::new(tools_x, y, mark_w, 48.0), Spot::new(TOOL_AREA, 0, 0));
        ui.hit(Rect::new(tools_x + mark_w + 6.0, y, sort_w, 48.0), Spot::new(TOOL_AREA, 0, 1));

        // season tabs, sliding to keep the focused one in view; one with episodes not seen has a dot
        let strip_w = tools_x - 24.0 - PAD;
        let labels: Vec<String> = (0..show.seasons.len()).map(|i| self.label_for_season(i)).collect();
        let mut starts = Vec::with_capacity(labels.len());
        let mut at = 0.0;
        for label in &labels {
            starts.push(at);
            at += (ui.gfx.measure(Font::SemiBold, 22.0, label) + 44.0).min(420.0) + 6.0;
        }
        let total = at;
        let in_tabs = focused && self.zone == Zone::Seasons;
        let anchor = if in_tabs { self.season_focus } else { self.season };
        if let Some(start) = starts.get(anchor).copied() {
            let end = starts.get(anchor + 1).copied().unwrap_or(total) - 6.0;
            let mut target = self.tabs_scroll;
            if start - target < 64.0 {
                target = (start - 64.0).max(0.0);
            }
            if end - target > strip_w - 64.0 {
                target = end - strip_w + 64.0;
            }
            let target = target.clamp(0.0, (total - strip_w).max(0.0));
            self.tabs_scroll = approach(self.tabs_scroll, pointer::follow(self.tabs_scroll, target), ui.dt, 14.0);
        }
        ui.gfx.clip(Some(Rect::new(PAD, y - 6.0, strip_w, 60.0)));
        for (index, label) in labels.iter().enumerate() {
            let x = PAD + starts[index] - self.tabs_scroll;
            let look = Look::new(in_tabs && index == self.season_focus, index == self.season);
            let w = (ui.gfx.measure(Font::SemiBold, 22.0, label) + 44.0).min(420.0);
            let (fill, ink) = if look.focused {
                (Some(TEXT), BG)
            } else if look.selected {
                (Some(VEIL_STRONG), TEXT)
            } else {
                (None, MUTED)
            };
            if let Some(fill) = fill {
                ui.gfx.rect(Rect::new(x, y, w, 48.0), 24.0, fill);
            }
            ui.hit(Rect::new(x, y, w, 48.0), Spot::new(SEASON_AREA, 0, index));
            ui.gfx.text(Font::SemiBold, 22.0, x + 22.0, y + 10.0, label, ink, Some(w - 44.0));
        }
        ui.gfx.clip(None);
        if self.tabs_scroll > 1.0 {
            ui.gfx.gradient(Rect::new(PAD, y - 6.0, 64.0, 60.0), BG, BG.alpha(0.0), false);
        }
        if total - self.tabs_scroll > strip_w + 1.0 {
            ui.gfx.gradient(Rect::new(PAD + strip_w - 64.0, y - 6.0, 64.0, 60.0), BG.alpha(0.0), BG, false);
        }
    }
}

/// The play pill over art: a light glass at rest, white with focus. Returns its width.
pub fn glass_pill(ui: &mut Ui, x: f32, y: f32, label: &str, look: Look) -> f32 {
    let w = ui.gfx.measure(Font::SemiBold, 23.0, label) + 60.0 + 26.0 + 12.0;
    let mut r = Rect::new(x, y, w, 64.0);
    if look.focused {
        r = r.scaled(1.06);
        ui.gfx.rect(r, 32.0, TEXT);
    } else {
        ui.gfx.rect(r.inset(-1.0), 33.0, Color(1.0, 1.0, 1.0, 0.10));
        ui.gfx.rect(r, 32.0, Color(0.3, 0.3, 0.33, 0.72));
    }
    let ink = if look.focused { BG } else { TEXT };
    ui.gfx.icon(Icon::Play, r.x + 30.0, r.y + (r.h - 26.0) / 2.0, 26.0, ink);
    ui.gfx.text(Font::SemiBold, 23.0, r.x + 30.0 + 26.0 + 12.0, r.y + r.h / 2.0 - 15.0, label, ink, None);
    w
}

/// A round button over art; `selected` (a favourite, a watched title) tints it with the accent.
pub fn glass_circle(ui: &mut Ui, cx: f32, cy: f32, icon: Icon, look: Look) {
    let d = if look.focused { 64.0 * 1.06 } else { 64.0 };
    let r = Rect::new(cx - d / 2.0, cy - d / 2.0, d, d);
    let ink = if look.focused {
        ui.gfx.rect(r, d / 2.0, TEXT);
        if look.selected { Color::rgb(0x0f7a70) } else { BG }
    } else {
        ui.gfx.rect(r.inset(-1.0), d / 2.0 + 1.0, Color(1.0, 1.0, 1.0, 0.10));
        ui.gfx.rect(r, d / 2.0, Color(0.3, 0.3, 0.33, 0.72));
        if look.selected { ACCENT } else { TEXT }
    };
    ui.gfx.icon_centered(icon, cx, cy, 26.0, ink);
}

/// Everything about a series or film: the whole synopsis (it scrolls), and the facts and cast beside it.
pub struct AboutPage {
    show: Show,
    backdrop: Backdrop,
    scroll: f32,
    target: f32,
    /// how far it can scroll, as last drawn
    max_scroll: f32,
}

impl AboutPage {
    pub fn new(show: Show) -> AboutPage {
        AboutPage { show, backdrop: Backdrop::default(), scroll: 0.0, target: 0.0, max_scroll: 0.0 }
    }

    fn step(&mut self, down: bool) -> bool {
        let before = self.target;
        self.target = (self.target + if down { 160.0 } else { -160.0 }).clamp(0.0, self.max_scroll);
        self.target != before
    }
}

/// "2019-04-06T00:00:00Z" as 06/04/2019.
fn short_date(iso: &str) -> Option<String> {
    let (y, m, d) = (iso.get(0..4)?, iso.get(5..7)?, iso.get(8..10)?);
    Some(format!("{d}/{m}/{y}"))
}

impl Page for AboutPage {
    fn wants_bar(&self) -> bool {
        true
    }

    fn key(&mut self, key: Key, _env: &mut Env) -> Nav {
        match key {
            Key::Up if self.target <= 0.0 => return Nav::Bar,
            Key::Up => {
                self.step(false);
            }
            Key::Down => {
                self.step(true);
            }
            Key::Back | Key::Left => return Nav::Back,
            _ => {}
        }
        Nav::Stay
    }

    fn wheel(&mut self, down: bool, _env: &mut Env) -> Option<Nav> {
        self.step(down);
        Some(Nav::Stay)
    }

    fn draw(&mut self, ui: &mut Ui, _state: &State, _focused: bool) {
        let card = self.show.card.clone();
        ui.backdrop(&mut self.backdrop, card.backdrop.clone().or(card.image.clone()), card.image.clone(), &DETAIL_SHADE);
        ui.gfx.rect(Rect::new(0.0, 0.0, 1920.0, 1080.0), 0.0, BG.alpha(0.78));
        self.scroll = super::theme::approach(self.scroll, self.target, ui.dt, 12.0);

        // left: what it is, at a glance
        let (x, w) = (PAD, 600.0);
        let mut y = 150.0;
        y += ui.eyebrow(super::theme::eyebrow(card.kind), x, y, 1.0);
        y += ui.gfx.paragraph(Font::Bold, 52.0, x, y, &card.title, TEXT, w, 3, 58.0) + 8.0;
        let d = &self.show.details;
        if let Some(tagline) = &d.tagline {
            y += ui.gfx.paragraph(Font::Regular, 25.0, x, y, tagline, MUTED, w, 2, 34.0) + 8.0;
        }
        ui.meta_line(&card, x, y, 22.0, 1.0);
        y += 22.0 * 1.6 + 28.0;
        let series = card.kind == Kind::Series;
        let mut facts: Vec<(&str, String)> = Vec::new();
        if let Some(date) = d.premiere.as_deref().and_then(short_date) {
            facts.push((if series { t("FIRST AIRED") } else { t("RELEASED") }, date));
        }
        if let Some(date) = d.ended.as_deref().and_then(short_date).filter(|_| series) {
            facts.push((t("LAST AIRED"), date));
        }
        if let Some(status) = d.status.as_deref().filter(|_| series) {
            facts.push((t("STATUS"), if status == "Ended" { t("Ended") } else { t("Continuing") }.into()));
        }
        if series && !self.show.seasons.is_empty() {
            let mut line = tr!("{} seasons", self.show.seasons.len());
            if let Some(n) = card.episode_count.filter(|n| *n > 0) {
                line = format!("{line} · {}", tr!("{} episodes", n));
            }
            facts.push((t("SEASONS"), line));
        }
        if let Some(mins) = d.runtime_mins.filter(|m| *m > 0) {
            facts.push((t("RUNTIME"), tr!("{} min", mins)));
        }
        if !card.genres.is_empty() {
            facts.push((t("GENRES"), card.genres.join(" · ")));
        }
        if !d.studios.is_empty() {
            facts.push((t("STUDIO"), d.studios.join(" · ")));
        }
        if let Some(original) = &d.original_title {
            facts.push((t("ORIGINAL TITLE"), original.clone()));
        }
        for (label, value) in facts {
            ui.gfx.text(Font::SemiBold, 17.0, x, y, label, DIM, None);
            y += 26.0;
            y += ui.gfx.paragraph(Font::Regular, 24.0, x, y, &value, TEXT, w, 2, 32.0) + 18.0;
            if y > 1000.0 {
                break;
            }
        }

        // right: the whole synopsis, then the cast; Up and Down scroll it
        let (rx, rw) = (760.0, 1920.0 - 760.0 - PAD);
        let (top, bottom) = (150.0, 1050.0);
        ui.gfx.clip(Some(Rect::new(rx - 8.0, top, rw + 16.0, bottom - top)));
        let mut ry = top - self.scroll;
        ui.gfx.text(Font::SemiBold, 17.0, rx, ry, t("SYNOPSIS"), DIM, None);
        ry += 34.0;
        let text = if card.description.is_empty() { t("No synopsis for this one.").to_string() } else { card.description.clone() };
        for para in text.split('\n').map(str::trim).filter(|p| !p.is_empty()) {
            ry += ui.gfx.paragraph(Font::Regular, 29.0, rx, ry, para, Color(0.92, 0.92, 0.94, 1.0), rw, 400, 44.0) + 18.0;
        }
        if !self.show.people.is_empty() {
            ry += 30.0;
            ui.gfx.text(Font::SemiBold, 17.0, rx, ry, t("CAST & CREW"), DIM, None);
            ry += 36.0;
            // two columns: who, and who they play (or what they did)
            for (i, person) in self.show.people.iter().enumerate() {
                let col = (i % 2) as f32;
                let cx = rx + col * (rw / 2.0);
                ui.gfx.text(Font::SemiBold, 24.0, cx, ry, &person.title, TEXT, Some(rw / 2.0 - 24.0));
                if !person.description.is_empty() {
                    ui.gfx.text(Font::Regular, 20.0, cx, ry + 32.0, &person.description, MUTED, Some(rw / 2.0 - 24.0));
                }
                if i % 2 == 1 {
                    ry += 74.0;
                }
            }
            ry += 74.0;
        }
        ui.gfx.clip(None);
        let content = ry + self.scroll - top;
        self.max_scroll = (content - (bottom - top) + 40.0).max(0.0);
        if self.max_scroll > 0.0 {
            // where in it the view is
            let track = Rect::new(1920.0 - PAD + 18.0, top, 4.0, bottom - top);
            ui.gfx.rect(track, 2.0, Color(1.0, 1.0, 1.0, 0.12));
            let shown = (bottom - top) / content.max(1.0);
            let h = (track.h * shown).max(40.0);
            let at = track.y + (track.h - h) * (self.scroll / self.max_scroll).clamp(0.0, 1.0);
            ui.gfx.rect(Rect::new(track.x, at, 4.0, h), 2.0, TEXT.alpha(0.6));
            ui.gfx.gradient(Rect::new(rx - 8.0, bottom - 40.0, rw + 16.0, 40.0), BG.alpha(0.0), BG.alpha(0.78), true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::{sent, state};
    use crate::app::worker::Worker;
    use kipper_jf::model::Season;

    fn series() -> Show {
        Show {
            card: Card { id: "S".into(), kind: Kind::Series, ..Default::default() },
            seasons: vec![Season { id: "S1".into(), name: "Season 1".into(), number: Some(1), unplayed: None }],
            up_next: None,
            ..Default::default()
        }
    }

    #[test]
    fn a_season_that_failed_is_asked_for_again_later() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = state();
        let mut page = ShowPage::new("S".into(), Card { id: "S".into(), kind: Kind::Series, ..Default::default() }, None);
        page.shown(&mut Env { worker: &worker, state: &mut state });
        page.event(&Event::Show(series()), &mut Env { worker: &worker, state: &mut state });
        assert!(sent(&mut commands).iter().any(|c| matches!(c, Command::Episodes { season_id, .. } if season_id == "S1")));
        page.event(&Event::EpisodesFailed("S1".into()), &mut Env { worker: &worker, state: &mut state });
        let now = Instant::now();
        page.retry_list(&worker, now);
        assert!(sent(&mut commands).is_empty(), "not straight away");
        page.retry_list(&worker, now + Duration::from_secs(3600));
        assert!(matches!(&sent(&mut commands)[..], [Command::Episodes { season_id, .. }] if season_id == "S1"));
    }

    #[test]
    fn a_film_shows_more_like_it_in_place_of_episodes() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = state();
        let film = Card { id: "F".into(), kind: Kind::Movie, ..Default::default() };
        let mut page = ShowPage::new("F".into(), film.clone(), None);
        page.event(&Event::Show(Show { card: film, ..Default::default() }), &mut Env { worker: &worker, state: &mut state });
        assert!(sent(&mut commands).iter().any(|c| matches!(c, Command::Grid { query: Query::Similar(id), .. } if id == "F")));
        assert_eq!(page.to_play().map(|c| c.id), Some("F".to_string()), "play starts the film itself");
    }
}
