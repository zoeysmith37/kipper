//! The top bar: the mark and wordmark, a centred track of tabs (the search tab last, as an icon), the clock and the
//! user's avatar, whose menu has Settings and Exit. Left/Right move along it, OK switches the page.
//!
//! Styled after PlxNative's tab bar (the tvOS idiom): the tabs are 60-pixel pills with 28-pixel labels set in a
//! recessed near-black track, the current one on a light plate, the focused one solid white; the avatar sits in a
//! ring of the same material that unfurls into the profile's name when it has the focus.

use crate::gfx::{Color, Font, Icon, Rect};
use crate::platform::Key;

use super::i18n::{self, Text, t, tr};
use super::pointer::Spot;
use super::signin::AVATAR_PICTURE;
use super::theme::*;
use super::ui::{Look, Ui};
use super::{Nav, State};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Home,
    Movies,
    Series,
    Music,
    Favourites,
    Search,
    Settings,
    /// a library pinned in Settings, by its place in the pinned list
    Pinned(u8),
}

impl Tab {
    /// The tabs with a name in the capsule, in order (search follows as an icon).
    pub const NAMED: [Tab; 5] = [Tab::Home, Tab::Movies, Tab::Series, Tab::Music, Tab::Favourites];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Home => t("Home"),
            Tab::Movies => t("Films"),
            Tab::Series => t("Series"),
            Tab::Music => t("Music"),
            Tab::Favourites => t("Favourites"),
            Tab::Search => t("Search"),
            Tab::Settings => t("Settings"),
            Tab::Pinned(_) => "",
        }
    }

    /// The key it's saved under when hidden.
    pub fn key(self) -> &'static str {
        match self {
            Tab::Home => "home",
            Tab::Movies => "films",
            Tab::Series => "series",
            Tab::Music => "music",
            Tab::Favourites => "favourites",
            Tab::Search => "search",
            Tab::Settings => "config",
            Tab::Pinned(_) => "pinned",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Tab(Tab),
    /// the music playing: opens Now Playing
    Music,
    Avatar,
}

/// What a tab says in the bar: a pinned library's own name, else the tab's.
pub fn name(tab: Tab, state: &State) -> String {
    match tab {
        Tab::Pinned(i) => state.settings.pinned.get(i as usize).map(|pin| pin.name.clone()).unwrap_or_default(),
        tab => tab.label().to_string(),
    }
}

pub enum BarNav {
    Stay,
    /// OK on a tab: show it
    Show(Tab),
    /// focus goes down to the page
    Down,
    Back,
    Nav(Nav),
}

/// The avatar menu: icon and the tab it opens (`None` is Exit).
const MENU: [(Icon, Option<Tab>); 2] = [(Icon::Gear, Some(Tab::Settings)), (Icon::Power, None)];

pub struct TopBar {
    /// the tab shown
    pub tab: Tab,
    items: Vec<Item>,
    focus: usize,
    /// the avatar's menu, open, with its focus
    menu: Option<usize>,
    /// how far a full bar is folded into icons (0: not at all)
    folded: u8,
    /// how far the avatar's ring has unfurled into the profile's name, in pixels
    unfurl: f32,
}

/// The band the controls sit on: the track's top and height (the pills plus the track's inset all round).
const BAND_Y: f32 = 40.0;
const TRACK_PAD: f32 = 8.0;
const PILL_H: f32 = 60.0;
const BAND_H: f32 = PILL_H + 2.0 * TRACK_PAD;
const PILL_PAD: f32 = 18.0;
const PILL_GAP: f32 = 16.0;
/// the now-playing pill: cover, waveform (or pause), the song
const MUSIC_W: f32 = 330.0;
const TAB_FONT: f32 = 28.0;
const AVATAR_D: f32 = PILL_H;
/// The track's material: near-black, deeper at the bottom, held by a faint light rim.
const TRACK_TOP: Color = Color(0.07, 0.07, 0.08, 0.62);
const TRACK_BOTTOM: Color = Color(0.02, 0.02, 0.03, 0.76);
const TRACK_RIM: Color = Color(1.0, 1.0, 1.0, 0.12);
/// A tab at rest, and the current tab's plate.
const IDLE_INK: Color = Color(0.96, 0.96, 0.97, 0.74);
const CURRENT_PLATE: Color = Color(1.0, 1.0, 1.0, 0.20);

impl TopBar {
    pub fn new(state: &State) -> TopBar {
        let mut bar = TopBar { tab: Tab::Home, items: Vec::new(), focus: 0, menu: None, unfurl: 0.0, folded: 0 };
        bar.settings_changed(state);
        bar
    }

    /// Rebuilds the tabs after the hidden ones changed (the current tab stays while it's shown).
    pub fn settings_changed(&mut self, state: &State) {
        let focused = self.items.get(self.focus).copied();
        if let Tab::Pinned(i) = self.tab
            && i as usize >= state.settings.pinned.len()
        {
            self.tab = Tab::Home;
        }
        let tab = self.tab;
        self.items = Tab::NAMED
            .iter()
            .filter(|t| **t == Tab::Home || **t == tab || !state.settings.tab_hidden(**t))
            .map(|t| Item::Tab(*t))
            .collect();
        self.items.extend((0..state.settings.pinned.len().min(8)).map(|i| Item::Tab(Tab::Pinned(i as u8))));
        self.items.push(Item::Tab(Tab::Search));
        if state.music.is_some() {
            self.items.push(Item::Music);
        }
        self.items.push(Item::Avatar);
        self.focus = focused.and_then(|item| self.items.iter().position(|i| *i == item)).unwrap_or(0);
    }

    /// Makes `tab` the current one, with the focus on it.
    pub fn select(&mut self, tab: Tab, state: &State) {
        self.tab = tab;
        self.settings_changed(state);
        self.focus = self.items.iter().position(|item| *item == Item::Tab(tab)).unwrap_or(self.items.len() - 1);
    }

    /// Focus lands on the current tab when it comes up from the page.
    pub fn enter(&mut self) {
        self.menu = None;
        if let Some(index) = self.items.iter().position(|item| *item == Item::Tab(self.tab)) {
            self.focus = index;
        } else {
            // a tab from the avatar menu: the avatar
            self.focus = self.items.len() - 1;
        }
    }

    /// The focus is on the current tab with no menu open: a page may take it.
    pub fn idle(&self) -> bool {
        self.menu.is_none() && self.items.get(self.focus) == Some(&Item::Tab(self.tab))
    }

    /// The pointer is on a tab or the avatar (area 0, by position), or on the avatar menu's line (area 1).
    pub fn hover(&mut self, spot: Spot) {
        match spot.area {
            0 if spot.index < self.items.len() => {
                self.focus = spot.index;
                self.menu = None;
            }
            1 if spot.index < MENU.len() && self.menu.is_some() => self.menu = Some(spot.index),
            _ => {}
        }
    }

    /// The focus went down to the page: the avatar's menu closes.
    pub fn leave(&mut self) {
        self.menu = None;
    }

    pub fn key(&mut self, key: Key) -> BarNav {
        if let Some(focus) = self.menu.as_mut() {
            match key {
                Key::Up => *focus = focus.saturating_sub(1),
                Key::Down => *focus = (*focus + 1).min(MENU.len() - 1),
                Key::Back => self.menu = None,
                Key::Ok => {
                    let (_, tab) = MENU[*focus];
                    self.menu = None;
                    return match tab {
                        Some(tab) => BarNav::Show(tab),
                        None => BarNav::Nav(Nav::Alert(super::alert::Alert::new(
                            Text::Key("Exit the app?"),
                            None,
                            super::alert::AlertAction::Quit,
                        ))),
                    };
                }
                _ => {}
            }
            return BarNav::Stay;
        }
        match key {
            Key::Left => self.focus = self.focus.saturating_sub(1),
            Key::Right => self.focus = (self.focus + 1).min(self.items.len() - 1),
            Key::Down => return BarNav::Down,
            Key::Ok => match self.items[self.focus] {
                Item::Tab(tab) if tab == self.tab => return BarNav::Down,
                Item::Tab(tab) => return BarNav::Show(tab),
                Item::Avatar => self.menu = Some(0),
                Item::Music => return BarNav::Nav(Nav::Push(Box::new(super::music::NowPlayingPage::new(super::music::Panel::Queue)))),
            },
            Key::Back => return BarNav::Back,
            _ => {}
        }
        BarNav::Stay
    }

    pub fn draw(&mut self, ui: &mut Ui, state: &State, focused: bool) {
        let mid = BAND_Y + BAND_H / 2.0;
        brand(ui, mid);

        // the pills' widths first, to centre the track (labels measured in the heavier weight, so a tab turning
        // current doesn't move the others)
        let names: Vec<String> = self.items.iter().map(|item| match item {
            Item::Tab(tab) => name(*tab, state),
            Item::Music | Item::Avatar => String::new(),
        }).collect();
        // the room between the wordmark and the clock; a bar too full for it folds tabs into icons, pinned
        // libraries first, then the others (Home keeps its name), then the music pill down to its cover
        let left_limit = PAD + 52.0 + ui.gfx.measure(Font::Bold, 38.0, "kipper") + 28.0;
        let (clock, suffix) = clock_text(state.settings.clock_24h);
        let clock_w = ui.gfx.measure(Font::Regular, 28.0, &clock) + if suffix.is_empty() { 0.0 } else { 40.0 };
        let right_limit = 1872.0 - AVATAR_D - 2.0 * TRACK_PAD - 22.0 - clock_w - 28.0;
        let widths_at = |ui: &mut Ui, level: u8| -> Vec<f32> {
            self.items
                .iter()
                .zip(&names)
                .filter_map(|(item, name)| match item {
                    Item::Tab(tab) if tab_folded(*tab, level) => Some(PILL_H),
                    Item::Music if level >= 3 => Some(PILL_H),
                    Item::Music => Some(MUSIC_W),
                    Item::Tab(_) => Some(ui.gfx.measure(Font::SemiBold, TAB_FONT, name) + 2.0 * PILL_PAD),
                    Item::Avatar => None,
                })
                .collect()
        };
        let inner_of = |widths: &[f32]| widths.iter().sum::<f32>() + PILL_GAP * (widths.len().saturating_sub(1)) as f32;
        let mut level = 0;
        let mut widths = widths_at(ui, 0);
        while level < 3 {
            let inner = inner_of(&widths);
            let x0 = (1920.0 - inner) / 2.0 - TRACK_PAD;
            if x0 >= left_limit && x0 + inner + 2.0 * TRACK_PAD <= right_limit {
                break;
            }
            level += 1;
            widths = widths_at(ui, level);
        }
        self.folded = level;
        let inner = inner_of(&widths);
        // still too wide: it starts after the wordmark rather than running under it
        let x0 = ((1920.0 - inner) / 2.0 - TRACK_PAD).max(left_limit.min((right_limit - inner - 2.0 * TRACK_PAD).max(PAD)));
        let track = Rect::new(x0, BAND_Y, inner + 2.0 * TRACK_PAD, BAND_H);
        material(ui, track, false);
        let mut x = track.x + TRACK_PAD;
        for (index, (item, w)) in self.items.iter().zip(&widths).enumerate() {
            if *item == Item::Music {
                // what's playing, always in reach: the cover, a waveform while it plays (a pause sign when it
                // doesn't), and the song; OK opens Now Playing
                let pill = Rect::new(x, BAND_Y + TRACK_PAD, *w, PILL_H);
                ui.hit(pill, Spot::new(0, 0, index));
                let look = Look::new(focused && index == self.focus && self.menu.is_none(), false);
                let (fill, ink) = tab_colors(look);
                ui.gfx.rect(pill, PILL_H / 2.0, fill.unwrap_or(Color(1.0, 1.0, 1.0, 0.08)));
                if let Some(now) = &state.music {
                    let card = now.card();
                    let cover = Rect::new(pill.x + 8.0, pill.y + 8.0, 44.0, 44.0);
                    ui.picture_blurred(card.poster.as_deref(), card.blur.as_deref(), cover, 22.0, 1.0, 96);
                    if *w < MUSIC_W {
                        // folded: the cover alone, dimmed while paused
                        if now.paused {
                            ui.gfx.rect(cover, 22.0, Color(0.0, 0.0, 0.0, 0.5));
                            ui.gfx.icon_centered(Icon::Pause, cover.x + 22.0, mid, 18.0, TEXT);
                        }
                        x += w + PILL_GAP;
                        continue;
                    }
                    let cx = pill.x + 74.0;
                    let accent = if look.focused { ink } else { ACCENT };
                    if now.paused || now.loading {
                        ui.gfx.icon_centered(if now.loading { Icon::Note } else { Icon::Pause }, cx + 4.0, mid, 22.0, accent);
                    } else {
                        // four bars, each to its own beat, moving 12 times a second: the frames between are the same as
                        // the last, so they aren't drawn (at 60 they had the whole screen drawn every frame a song played)
                        let t = (ui.t * 12.0).floor() / 12.0;
                        for i in 0..4 {
                            let phase = t * (5.0 + i as f32 * 1.7) + i as f32 * 1.3;
                            let h = 8.0 + 18.0 * (0.5 + 0.5 * phase.sin()).powf(1.4);
                            ui.gfx.rect(Rect::new(cx - 10.0 + i as f32 * 7.0, mid - h / 2.0, 4.5, h), 2.25, accent);
                        }
                    }
                    let title_x = pill.x + 104.0;
                    ui.gfx.text(Font::SemiBold, 22.0, title_x, mid - 22.0, &card.title, ink, Some(pill.x + pill.w - title_x - 22.0));
                    let artist = card.artist.clone().unwrap_or_default();
                    let dim = if look.focused { ink } else { Color(ink.0, ink.1, ink.2, 0.62) };
                    ui.gfx.text(Font::Regular, 18.0, title_x, mid + 2.0, &artist, dim, Some(pill.x + pill.w - title_x - 22.0));
                }
                x += w + PILL_GAP;
                continue;
            }
            let Item::Tab(tab) = item else { continue };
            let look = Look::new(focused && index == self.focus && self.menu.is_none(), *tab == self.tab);
            let pill = Rect::new(x, BAND_Y + TRACK_PAD, *w, PILL_H);
            ui.hit(pill, Spot::new(0, 0, index));
            let (fill, ink) = tab_colors(look);
            if let Some(fill) = fill {
                ui.gfx.rect(pill, PILL_H / 2.0, fill);
            }
            if *tab == Tab::Search {
                ui.gfx.icon_centered(Icon::Search, pill.x + PILL_H / 2.0, mid, 30.0, ink);
            } else if tab_folded(*tab, self.folded) {
                ui.gfx.icon_centered(tab_icon(*tab, state), pill.x + PILL_H / 2.0, mid, 28.0, ink);
                // its name under it while it has the focus
                if look.focused {
                    let label = &names[index];
                    let lw = ui.gfx.measure(Font::SemiBold, 22.0, label) + 28.0;
                    let tip = Rect::new(pill.x + PILL_H / 2.0 - lw / 2.0, BAND_Y + BAND_H + 10.0, lw, 40.0);
                    ui.gfx.rect(tip, 20.0, Color(0.10, 0.10, 0.12, 0.96));
                    ui.gfx.text(Font::SemiBold, 22.0, tip.x + 14.0, tip.y + 8.0, label, TEXT, None);
                }
            } else {
                let font = if look.focused || look.selected { Font::SemiBold } else { Font::Regular };
                let label = &names[index];
                let label_w = ui.gfx.measure(font, TAB_FONT, label);
                ui.gfx.text(font, TAB_FONT, pill.x + (w - label_w) / 2.0, pill.y + 13.0, label, ink, None);
            }
            x += w + PILL_GAP;
        }

        // the avatar in its ring, unfurling leftward into the profile's name while it has the focus (or its menu
        // is open), and the clock to the left of that
        let avatar_focus = focused && self.items[self.focus] == Item::Avatar && self.menu.is_none();
        let name = state.account.as_ref().map(|a| a.user_name.clone()).unwrap_or_default();
        let name_w = ui.gfx.measure(Font::SemiBold, 26.0, &name).min(280.0);
        let avatar = Rect::new(1872.0 - TRACK_PAD - AVATAR_D, BAND_Y + TRACK_PAD, AVATAR_D, AVATAR_D);
        // the name never runs into the tabs: with a full bar it gets what room there is (cut short), or none
        let room = (avatar.x - TRACK_PAD - (track.x + track.w) - 24.0).max(0.0);
        let open = if (avatar_focus || self.menu.is_some()) && !name.is_empty() { (name_w + 16.0 + 22.0).min(room) } else { 0.0 };
        let open = if open < 80.0 { 0.0 } else { open };
        self.unfurl = approach(self.unfurl, open, ui.dt, 16.0);
        let chip = Rect::new(avatar.x - TRACK_PAD - self.unfurl, BAND_Y, AVATAR_D + 2.0 * TRACK_PAD + self.unfurl, BAND_H);
        material(ui, chip, avatar_focus);
        ui.hit(chip, Spot::new(0, 0, self.items.len() - 1));
        if self.unfurl > 1.0 && name_w + 38.0 > 0.0 {
            let shown = ((self.unfurl / (name_w + 38.0) - 0.4) / 0.6).clamp(0.0, 1.0);
            ui.gfx.clip(Some(chip));
            let ink = TEXT.alpha(shown);
            let shown_w = name_w.min(self.unfurl - 38.0).max(0.0);
            ui.gfx.text(Font::SemiBold, 26.0, avatar.x - 16.0 - shown_w, mid - 15.0, &name, ink, Some(shown_w));
            ui.gfx.clip(None);
        }
        let url = state.account.as_ref().and_then(|a| a.avatar.clone());
        if !ui.picture(url.as_deref(), avatar, AVATAR_D / 2.0, 1.0, AVATAR_PICTURE / 2) {
            // no picture: the name's first letter on the disc
            let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            ui.text_centered(Font::SemiBold, 28.0, avatar.x + AVATAR_D / 2.0, avatar.y + 13.0, &initial, TEXT);
        }
        let clock_right = chip.x - 22.0;
        let (clock, suffix) = clock_text(state.settings.clock_24h);
        let suffix_w = if suffix.is_empty() { 0.0 } else { ui.gfx.measure(Font::SemiBold, 20.0, suffix) + 6.0 };
        let w = ui.gfx.measure(Font::Regular, 28.0, &clock);
        let x = clock_right - suffix_w - w;
        // pushed into the tabs by the name: the clock steps aside until it's folded away again
        let clock_fits = x >= track.x + track.w + 20.0;
        if clock_fits {
            ui.gfx.text(Font::Regular, 28.0, x, mid - 17.0, &clock, TEXT, None);
        }
        if clock_fits && !suffix.is_empty() {
            ui.gfx.text(Font::SemiBold, 20.0, x + w + 6.0, mid - 10.0, suffix, TEXT, None);
        }

        if let Some(menu_focus) = self.menu {
            let panel = Rect::new(1872.0 - 324.0, BAND_Y + BAND_H + 12.0, 324.0, 24.0 + 8.0 + MENU.len() as f32 * 68.0 - 4.0);
            ui.gfx.rect(panel, 24.0, Color(0.10, 0.10, 0.12, 0.97));
            ui.gfx.ring(panel, 24.0, 1.5, TRACK_RIM);
            for (index, (icon, tab)) in MENU.iter().enumerate() {
                let label = tab.map_or(t("Exit"), Tab::label);
                let r = Rect::new(panel.x + 16.0, panel.y + 16.0 + index as f32 * 68.0, panel.w - 32.0, 64.0);
                ui.hit(r, Spot::new(1, 0, index));
                let look = index == menu_focus;
                let r = if look { r.scaled(1.03) } else { r };
                if look {
                    ui.gfx.rect(r, 32.0, TEXT);
                }
                let ink = if look { BG } else { MUTED };
                ui.gfx.icon(*icon, r.x + 26.0, r.y + 19.0, 26.0, ink);
                ui.gfx.text(Font::SemiBold, 23.0, r.x + 66.0, r.y + 17.0, label, ink, None);
            }
        }
    }
}

/// Whether a tab shows as an icon at fold `level`: pinned libraries from 1, every tab but Home from 2.
fn tab_folded(tab: Tab, level: u8) -> bool {
    match tab {
        Tab::Home | Tab::Search | Tab::Settings => false,
        Tab::Pinned(_) => level >= 1,
        _ => level >= 2,
    }
}

/// A tab's icon, folded: a pinned library's by its kind.
fn tab_icon(tab: Tab, state: &State) -> Icon {
    match tab {
        Tab::Movies => Icon::Film,
        Tab::Series => Icon::Tv,
        Tab::Music => Icon::Note,
        Tab::Favourites => Icon::Heart,
        Tab::Pinned(i) => match state.settings.pinned.get(i as usize).and_then(|p| p.collection.as_deref()) {
            Some("movies") => Icon::Film,
            Some("tvshows") => Icon::Tv,
            Some("music") => Icon::Note,
            Some("boxsets") => Icon::Rows,
            _ => Icon::Grid,
        },
        _ => Icon::Grid,
    }
}

/// Kipper's mark and wordmark, where the top bar has them (`mid`: the bar's middle).
/// The desktop's way out of a page for a mouse: a round arrow where the brand sits (Escape does the same).
#[cfg(not(webos))]
pub fn back_button(ui: &mut Ui) {
    let mid = BAND_Y + BAND_H / 2.0;
    // over the logo mark, the same size, so the wordmark stays put
    let r = Rect::new(PAD - 4.0, mid - 26.0, 52.0, 52.0);
    ui.hit_as(r, Spot::new(9, 0, 0), crate::app::pointer::Act::Press(crate::platform::Key::Back));
    let over = ui.over(r);
    ui.gfx.rect(r, r.h / 2.0, if over { Color(0.22, 0.22, 0.25, 1.0) } else { Color(0.10, 0.10, 0.12, 1.0) });
    ui.gfx.icon_centered(Icon::Back, r.x + r.w / 2.0, mid, 26.0, if over { TEXT } else { IDLE_INK });
}

pub fn brand(ui: &mut Ui, mid: f32) {
    match ui.images.logo(ui.gfx) {
        Some(mark) => ui.gfx.image(&mark, Rect::new(PAD - 4.0, mid - 26.0, 52.0, 52.0), 0.0, 1.0),
        None => {
            ui.gfx.icon(Icon::Logo, PAD, mid - 21.0, 42.0, ACCENT);
        }
    }
    ui.gfx.text(Font::Bold, 38.0, PAD + 52.0, mid - 24.0, "kipper", TEXT, None);
}

/// The bar's material: the recessed track (and the avatar's ring); its rim turns white with the focus.
fn material(ui: &mut Ui, r: Rect, focused: bool) {
    ui.gfx.gradient_rounded(r, r.h / 2.0, TRACK_TOP, TRACK_BOTTOM, true);
    if focused {
        ui.gfx.ring(r, r.h / 2.0, 2.5, TEXT);
    } else {
        ui.gfx.ring(r, r.h / 2.0, 1.5, TRACK_RIM);
    }
}

fn tab_colors(look: Look) -> (Option<Color>, Color) {
    if look.focused {
        (Some(TEXT), BG)
    } else if look.selected {
        (Some(CURRENT_PLATE), TEXT)
    } else {
        (None, IDLE_INK)
    }
}

/// The time now on the TV's clock and time zone, and the 12-hour suffix ("PM") when there is one.
pub fn clock_text(h24: bool) -> (String, &'static str) {
    let (hour, minute) = local_time();
    if h24 {
        (format!("{hour:02}:{minute:02}"), "")
    } else {
        let h = match hour % 12 {
            0 => 12,
            h => h,
        };
        (format!("{h}:{minute:02}"), if hour < 12 { t("AM") } else { t("PM") })
    }
}

fn local_time() -> (i32, i32) {
    let tm = local(None);
    (tm.3, tm.4)
}

/// Today: (year, month 1..=12, day).
#[allow(dead_code)] // for air and premiere dates (iteration 2)
pub fn local_date() -> (i32, u32, u32) {
    let tm = local(None);
    (tm.0, tm.1, tm.2)
}

/// "10/04/25, 7:30 PM" for an RFC 3339 time, in the TV's time zone (always 12-hour, like the web app's simulcast).
#[allow(dead_code)] // for air and premiere dates (iteration 2)
pub fn short_datetime(iso: &str) -> Option<String> {
    let secs = parse_iso(iso)?;
    let (year, month, day, hour, minute) = local(Some(secs));
    let h = match hour % 12 {
        0 => 12,
        h => h,
    };
    let (date, minute) = (i18n::short_date(year, month, day), format!("{minute:02}"));
    Some(if hour < 12 { tr!("{}, {}:{} AM", date, h, minute) } else { tr!("{}, {}:{} PM", date, h, minute) })
}

/// Seconds since 1970 of "2026-10-19T13:00:00.000Z" (UTC).
#[allow(dead_code)] // for air and premiere dates (iteration 2)
pub fn parse_iso(iso: &str) -> Option<i64> {
    let n = |range: std::ops::Range<usize>| iso.get(range)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13).unwrap_or(0), n(14..16).unwrap_or(0), n(17..19).unwrap_or(0));
    // days from the civil date (Howard Hinnant's algorithm)
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + hh * 3600 + mm * 60 + ss)
}

/// (year, month, day, hour, minute) of a time (now when `None`) in the TV's time zone.
fn local(at: Option<i64>) -> (i32, u32, u32, i32, i32) {
    use std::ffi::{c_char, c_int, c_long};
    #[repr(C)]
    struct Tm {
        sec: c_int,
        min: c_int,
        hour: c_int,
        mday: c_int,
        mon: c_int,
        year: c_int,
        wday: c_int,
        yday: c_int,
        isdst: c_int,
        gmtoff: c_long,
        zone: *const c_char,
    }
    unsafe extern "C" {
        fn time(out: *mut c_long) -> c_long;
        fn localtime_r(now: *const c_long, out: *mut Tm) -> *mut Tm;
    }
    unsafe {
        let now: c_long = match at {
            Some(secs) => secs as c_long,
            None => time(std::ptr::null_mut()),
        };
        let mut tm: Tm = std::mem::zeroed();
        if localtime_r(&now, &mut tm).is_null() {
            return (1970, 1, 1, 0, 0);
        }
        (tm.year + 1900, (tm.mon + 1) as u32, tm.mday as u32, tm.hour, tm.min)
    }
}
