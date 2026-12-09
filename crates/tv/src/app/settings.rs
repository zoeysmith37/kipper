//! The app's settings (saved in `settings.json` in the data folder) and the Settings page: a side column with the
//! gear tile, and a list of sections and rows; a row with options opens them in place of the list. The playback rows
//! are kept for iteration 2's player, and not listed until it lands.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::gfx::{Color, Font, Icon, Rect};
use crate::platform::Key;

use super::alert::{Alert, AlertAction};
use super::grid::View;
use super::i18n::{self, Lang, Text, t, tr};
use super::pointer::{self, Spot};
use super::theme::*;
use super::topbar::Tab;
use super::ui::Ui;
use super::worker::{Command, Event, next_key};
use kipper_jf::model::{Card, Kind};
use super::{Env, Nav, Page, State};

/// A library pinned to the top bar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pin {
    pub id: String,
    pub name: String,
    /// the library's type (movies, tvshows, music…), which decides its cards' shape
    pub collection: Option<String>,
}

impl Pin {
    /// The card a pinned tab's page is made from.
    pub fn card(&self) -> Card {
        Card { id: self.id.clone(), kind: Kind::Library, title: self.name.clone(), collection: self.collection.clone(), ..Default::default() }
    }
}

/// Languages for the server's preferences, as ISO 639-2 (empty: any), each by its own name.
const LANGUAGES: [(&str, &str); 12] = [
    ("", ""),
    ("eng", "English"),
    ("jpn", "日本語"),
    ("fre", "Français"),
    ("ger", "Deutsch"),
    ("spa", "Español"),
    ("ita", "Italiano"),
    ("por", "Português"),
    ("chi", "中文"),
    ("kor", "한국어"),
    ("rus", "Русский"),
    ("dut", "Nederlands"),
];

/// The user's playback preferences from the server, once Settings has read them.
static PREFS: std::sync::Mutex<Option<kipper_jf::playback::Prefs>> = std::sync::Mutex::new(None);

fn prefs() -> Option<kipper_jf::playback::Prefs> {
    PREFS.lock().ok()?.clone()
}

/// The server's libraries, as Settings last loaded them (for its Pinned rows, which are made by index).
static LIBRARIES: std::sync::Mutex<Vec<(String, &'static str, Option<String>)>> = std::sync::Mutex::new(Vec::new());

fn library(i: u8) -> Option<(String, &'static str, Option<String>)> {
    LIBRARIES.lock().ok()?.get(i as usize).cloned()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(skip)]
    pub(crate) path: PathBuf,
    /// adaptive (follows the network, up to 1080p: Crunchyroll has nothing taller), 1080p, 720p, 480p, 360p, 240p
    pub video_quality: String,
    /// softsub (drawn by the app where its font has the language, else burned in) or hardsub (always burned in)
    pub subtitles: String,
    /// seek thumbnails (for the player)
    pub previews: bool,
    /// seconds "Saltar intro" (and the like) shows on its own; after them, it shows with the controls
    pub skip_for: u32,
    /// drawn subtitles' size: small, normal, large, huge
    pub subtitle_size: String,
    /// drawn subtitles shown this many milliseconds later (earlier when negative)
    pub subtitle_delay_ms: i32,
    /// the player's controls drawn smaller
    pub small_controls: bool,
    /// detailed log lines in kipper.log (also `KIPPER_DEBUG=1`)
    pub debug_log: bool,
    /// intros and recaps skipped without asking
    pub auto_skip: bool,
    /// the next episode starts after a countdown (else it waits for OK)
    pub auto_next: bool,
    /// mpv opens videos fullscreen (the desktop)
    pub mpv_fullscreen: bool,
    /// "continue watching" first on the home, else second
    pub continue_first: bool,
    /// the lite interface drops Mi Lista's poster and genres
    pub lite: bool,
    pub clock_24h: bool,
    /// tabs hidden from the top bar, by key
    pub hidden_tabs: Vec<String>,
    /// libraries pinned to the top bar, in order
    pub pinned: Vec<Pin>,
    /// the home's rows in the order chosen (by [`RowSpec::key`]); rows not in it follow in the server's order
    pub home_order: Vec<String>,
    /// home rows hidden
    pub hidden_rows: Vec<String>,
    /// the size the UI is drawn at: 1080p, 1440p or 2160p (the TV shows it at 1080p whatever it is)
    pub ui_resolution: String,
    /// the profile chosen last, focused first in the picker
    pub last_profile: Option<String>,
    /// at launch, straight to the profile chosen last instead of the profile picker
    pub open_last_profile: bool,
    /// the interface's language: "auto" (the TV's), or en, es, pt, fr, de or it
    pub ui_language: String,
    /// how each kind of library is laid out ("films", "series", "music" → "grid", "sections", "pages", "shelves", "list")
    pub views: std::collections::BTreeMap<String, String>,
    /// which of the one-time changes to saved settings ([`Settings::migrate`]) were made
    pub version: u32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            path: PathBuf::new(),
            video_quality: "original".into(),
            subtitles: "softsub".into(),
            previews: true,
            auto_skip: false,
            auto_next: true,
            mpv_fullscreen: true,
            skip_for: 10,
            subtitle_size: "normal".into(),
            subtitle_delay_ms: 0,
            small_controls: false,
            debug_log: false,
            continue_first: false,
            lite: false,
            clock_24h: true,
            hidden_tabs: Vec::new(),
            pinned: Vec::new(),
            home_order: Vec::new(),
            hidden_rows: Vec::new(),
            ui_resolution: "1080p".into(),
            last_profile: None,
            open_last_profile: false,
            ui_language: "auto".into(),
            views: Default::default(),
            version: 0,
        }
    }
}

/// The settings' current version: see [`Settings::migrate`].
const VERSION: u32 = 1;

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        let path = dir.join("settings.json");
        let mut settings: Settings =
            std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        settings.path = path;
        settings.migrate();
        settings
    }

    /// One-time changes to saved settings. 1: subtitles drawn by the app (the setting existed, but nothing read it:
    /// every choice played burned-in ones, so it's set to the new default), and 4K, never played (Crunchyroll's
    /// streams stop at 1080p), is 1080p.
    fn migrate(&mut self) {
        if self.version < 1 {
            self.subtitles = "softsub".into();
            if self.video_quality == "2160p" {
                self.video_quality = "1080p".into();
            }
        }
        self.version = VERSION;
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let tmp = self.path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(tmp, &self.path);
            }
        }
    }

    /// The surface size for [`Settings::ui_resolution`].
    pub fn surface_size(&self) -> (i32, i32) {
        match self.ui_resolution.as_str() {
            "1440p" => (2560, 1440),
            "2160p" => (3840, 2160),
            _ => (1920, 1080),
        }
    }

    /// The home's rows in the order chosen, hidden ones too.
    pub fn arrange_home(&self, specs: &[kipper_jf::api::RowSpec]) -> Vec<kipper_jf::api::RowSpec> {
        let mut out = specs.to_vec();
        out.sort_by_key(|spec| self.home_order.iter().position(|k| *k == spec.key()).unwrap_or(usize::MAX));
        out
    }

    /// How a kind of library ("films", "series", "music") is laid out.
    pub fn view(&self, kind: &str) -> View {
        self.views.get(kind).map_or(View::Grid, |key| View::from_key(key))
    }

    pub fn set_view(&mut self, kind: &str, view: View) {
        self.views.insert(kind.to_string(), view.key().to_string());
    }

    pub fn row_hidden(&self, key: &str) -> bool {
        self.hidden_rows.iter().any(|k| k == key)
    }

    pub fn tab_hidden(&self, tab: Tab) -> bool {
        self.hidden_tabs.iter().any(|key| key == tab.key())
    }
}

/// What a row does.
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum Row {
    Quality,
    Subtitles,
    Previews,
    SkipFor,
    SubtitleSize,
    SubtitleTiming,
    ControlsSize,
    DebugLog,
    FirstRow,
    Interface,
    Clock,
    Resolution,
    TabShown(Tab),
    AutoSkip,
    AutoNext,
    MpvFullscreen,
    /// kept on the server
    AudioLanguage,
    SubtitleLanguage,
    SubtitleMode,
    RefreshLibraries,
    /// a library of the server's, by its place in the list loaded
    Pinned(u8),
    /// a home row, by its place in the order chosen
    HomeRow(u8),
    /// a kind of library's layout, by its place in [`VIEW_KINDS`]
    View(u8),
    UiLanguage,
    /// where the log goes, to send when something goes wrong
    LogFile,
    /// who's signed in, and where
    Account,
    SignOut,
}

impl Row {
    fn label(self) -> &'static str {
        match self {
            Row::Quality => t("Video quality"),
            Row::Subtitles => t("Subtitles"),
            Row::Previews => t("Previews"),
            Row::SkipFor => t("Show “Skip intro”"),
            Row::SubtitleSize => t("Subtitle size"),
            Row::SubtitleTiming => t("Subtitle timing"),
            Row::ControlsSize => t("Controls size"),
            Row::DebugLog => t("Detailed log"),
            Row::LogFile => t("Log file"),
            Row::FirstRow => t("First row"),
            Row::Interface => t("Interface"),
            Row::Clock => t("Clock"),
            Row::Resolution => t("Interface resolution"),
            Row::TabShown(tab) => tab.label(),
            Row::Pinned(i) => library(i).map_or("", |(_, name, _)| name),
            Row::HomeRow(i) => super::home::row_label(i as usize),
            Row::View(0) => t("Films"),
            Row::View(1) => t("Series"),
            Row::View(_) => t("Music"),
            Row::UiLanguage => t("Interface language"),
            Row::Account => t("Signed in"),
            Row::SignOut => t("Sign Out"),
            Row::AutoSkip => t("Intros and recaps"),
            Row::AutoNext => t("Next episode"),
            Row::MpvFullscreen => t("Open videos fullscreen"),
            Row::AudioLanguage => t("Audio language"),
            Row::SubtitleLanguage => t("Subtitle language"),
            Row::SubtitleMode => t("When subtitles show"),
            Row::RefreshLibraries => t("Refresh libraries"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Row::Quality => Icon::Tv,
            Row::Subtitles => Icon::Bubble,
            Row::Previews => Icon::Photo,
            Row::SkipFor => Icon::Skip,
            Row::SubtitleSize => Icon::TextSize,
            Row::SubtitleTiming => Icon::Clock,
            Row::ControlsSize => Icon::TextSize,
            Row::DebugLog => Icon::Info,
            Row::LogFile => Icon::Edit,
            Row::FirstRow => Icon::Rows,
            Row::Interface => Icon::Sparkles,
            Row::Clock => Icon::Clock,
            Row::Resolution => Icon::Tv,
            Row::TabShown(Tab::Music) => Icon::Note,
            Row::TabShown(Tab::Favourites) => Icon::Heart,
            Row::Account => Icon::User,
            Row::TabShown(_) => Icon::Film,
            Row::Pinned(_) => Icon::Film,
            Row::HomeRow(_) => Icon::Rows,
            Row::View(_) => Icon::Rows,
            Row::UiLanguage => Icon::Tv,
            Row::SignOut => Icon::Logout,
            Row::AutoSkip | Row::AutoNext => Icon::Skip,
            Row::MpvFullscreen => Icon::Tv,
            Row::AudioLanguage => Icon::Speaker,
            Row::SubtitleLanguage | Row::SubtitleMode => Icon::Bubble,
            Row::RefreshLibraries => Icon::Rows,
        }
    }
}

/// The kinds of library with a layout to choose, as stored.
const VIEW_KINDS: [&str; 3] = ["films", "series", "music"];

/// Subtitle timing's steps, in milliseconds: earlier (negative) or later.
const SUBTITLE_DELAYS: [i32; 13] = [-1000, -750, -500, -300, -200, -100, 0, 100, 200, 300, 500, 750, 1000];

/// "0.25 s later", with the interface's decimal separator.
fn delay_label(ms: i32) -> String {
    if ms == 0 {
        return t("In sync").into();
    }
    let seconds = format!("{:.2}", ms.unsigned_abs() as f32 / 1000.0);
    let seconds = seconds.trim_end_matches('0').trim_end_matches('.').to_string();
    let seconds = if i18n::lang() == Lang::En { seconds } else { seconds.replace('.', ",") };
    if ms < 0 { tr!("{} s earlier", seconds) } else { tr!("{} s later", seconds) }
}

impl Settings {
    /// How much bigger than normal drawn subtitles are.
#[allow(dead_code)] // the player's subtitles (iteration 2)
    pub fn subtitle_scale(&self) -> f32 {
        subtitle_scale_of(&self.subtitle_size)
    }
}

/// How much bigger than normal a subtitle size is.
#[allow(dead_code)] // the player's subtitles (iteration 2)
pub fn subtitle_scale_of(size: &str) -> f32 {
    match size {
        "small" => 0.8,
        "large" => 1.25,
        "huge" => 1.5,
        _ => 1.0,
    }
}

/// Subtitle size's choices (as stored, as named), here and in the player's menu.
pub fn subtitle_sizes() -> Vec<(String, String)> {
    [("small", t("Small")), ("normal", t("Normal")), ("large", t("Large")), ("huge", t("Extra large"))]
        .iter()
        .map(|(value, label)| (value.to_string(), label.to_string()))
        .collect()
}

/// Subtitle timing's choices, here and in the player's menu.
pub fn subtitle_delays() -> Vec<(String, String)> {
    SUBTITLE_DELAYS.iter().map(|ms| (ms.to_string(), delay_label(*ms))).collect()
}

fn sections() -> Vec<(&'static str, Vec<Row>)> {
    let all = vec![
        (t("PLAYBACK"), {
            let mut rows = vec![Row::Quality, Row::Previews, Row::AutoSkip, Row::AutoNext];
            if !cfg!(webos) {
                rows.push(Row::MpvFullscreen);
            }
            rows
        }),
        (t("SUBTITLES AND AUDIO"), {
            let mut rows = Vec::new();
            if prefs().is_some() {
                rows.extend([Row::SubtitleMode, Row::SubtitleLanguage, Row::AudioLanguage]);
            }
            rows.extend([Row::SubtitleSize, Row::SubtitleTiming]);
            rows
        }),
        (t("HOME"), vec![Row::Clock]),
        (t("HOME ROWS"), (0..super::home::row_count().min(40) as u8).map(Row::HomeRow).collect()),
        (t("LIBRARY VIEWS"), (0..VIEW_KINDS.len() as u8).map(Row::View).collect()),
        (t("DISPLAY"), vec![Row::Resolution]),
        (t("TOP BAR"), vec![Tab::Movies, Tab::Series, Tab::Music, Tab::Favourites].into_iter().map(Row::TabShown).collect()),
        (t("PIN LIBRARIES TO THE TOP BAR"), (0..LIBRARIES.lock().map_or(0, |l| l.len().min(24)) as u8).map(Row::Pinned).collect()),
        (t("LANGUAGE"), vec![Row::UiLanguage]),
        (t("ADVANCED"), vec![Row::DebugLog, Row::LogFile]),
        (t("ACCOUNT"), vec![Row::Account, Row::RefreshLibraries, Row::SignOut]),
    ];
    all.into_iter().filter(|(_, rows)| !rows.is_empty()).collect()
}

/// The options of a row: (stored value, label).
fn options(row: Row, _state: &State) -> Vec<(String, String)> {
    let pairs = |list: &[(&str, &str)]| list.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect();
    match row {
        Row::Quality => pairs(&[("original", t("Original")), ("20", "20 Mbps"), ("10", "10 Mbps"), ("4", "4 Mbps"), ("1.5", "1.5 Mbps")]),
        Row::AutoSkip => pairs(&[("ask", t("Show a skip button")), ("auto", t("Skip them"))]),
        Row::AutoNext => pairs(&[("countdown", t("After a 10 s countdown")), ("ask", t("Wait for OK"))]),
        Row::MpvFullscreen => pairs(&[("yes", t("Yes")), ("no", t("No"))]),
        Row::AudioLanguage | Row::SubtitleLanguage => LANGUAGES.iter().map(|(code, name)| (code.to_string(), if code.is_empty() { t("Any").to_string() } else { name.to_string() })).collect(),
        Row::SubtitleMode => pairs(&[
            ("Default", t("When the file says")),
            ("Smart", t("When the audio isn’t my language")),
            ("Always", t("Always")),
            ("OnlyForced", t("Only forced (signs, songs)")),
            ("None", t("Never")),
        ]),
        Row::Subtitles => pairs(&[("hardsub", t("Burned into the video (Hardsub)")), ("softsub", t("Drawn by the app (Softsub)"))]),
        Row::Previews => pairs(&[("yes", t("Yes")), ("no", t("No"))]),
        Row::SkipFor => [5, 10, 15, 30].iter().map(|seconds| (seconds.to_string(), tr!("{} seconds", seconds))).collect(),
        Row::SubtitleSize => subtitle_sizes(),
        Row::SubtitleTiming => subtitle_delays(),
        Row::FirstRow => pairs(&[("suggestions", t("Suggestions")), ("continue", t("Continue watching"))]),
        Row::Interface => pairs(&[("full", t("Full")), ("lite", t("Lite"))]),
        Row::ControlsSize => pairs(&[("normal", t("Normal")), ("small", t("Small"))]),
        Row::DebugLog => pairs(&[("no", t("No")), ("yes", t("Yes"))]),
        Row::Clock => pairs(&[("24", t("24-hour")), ("12", t("12-hour (AM / PM)"))]),
        Row::Resolution => pairs(&[("1080p", t("1080p (recommended)")), ("1440p", "1440p"), ("2160p", "4K (2160p)")]),
        Row::TabShown(_) => pairs(&[("show", t("Show")), ("hide", t("Hide"))]),
        Row::Pinned(_) => pairs(&[("pin", t("Pinned")), ("unpin", t("Not pinned"))]),
        Row::View(i) => {
            let kind = VIEW_KINDS.get(i as usize).copied().unwrap_or_default();
            View::offered(kind).iter().map(|view| (view.key().to_string(), view.label().to_string())).collect()
        }
        Row::HomeRow(_) => pairs(&[("show", t("Show")), ("hide", t("Hide")), ("up", t("Move up")), ("down", t("Move down"))]),
        // the TV's language first, then each by its own name
        Row::UiLanguage => std::iter::once(("auto".to_string(), tr!("TV language ({})", i18n::tv_lang().endonym())))
            .chain(Lang::ALL.iter().map(|lang| (lang.code().to_string(), lang.endonym().to_string())))
            .collect(),
        Row::Account | Row::SignOut | Row::RefreshLibraries | Row::LogFile => Vec::new(),
    }
}

/// The row's current value, as stored.
fn value(row: Row, state: &State) -> Option<String> {
    let s = &state.settings;
    Some(match row {
        Row::Subtitles => s.subtitles.clone(),
        Row::Previews => if s.previews { "yes" } else { "no" }.into(),
        Row::Quality => if s.video_quality == "adaptive" { "original".into() } else { s.video_quality.clone() },
        Row::AutoSkip => if s.auto_skip { "auto" } else { "ask" }.into(),
        Row::AutoNext => if s.auto_next { "countdown" } else { "ask" }.into(),
        Row::MpvFullscreen => if s.mpv_fullscreen { "yes" } else { "no" }.into(),
        Row::AudioLanguage => prefs()?.audio_language,
        Row::SubtitleLanguage => prefs()?.subtitle_language,
        Row::SubtitleMode => prefs()?.subtitle_mode,
        Row::RefreshLibraries => return None,
        Row::SkipFor => s.skip_for.to_string(),
        Row::SubtitleSize => s.subtitle_size.clone(),
        Row::SubtitleTiming => s.subtitle_delay_ms.to_string(),
        Row::ControlsSize => if s.small_controls { "small" } else { "normal" }.into(),
        Row::DebugLog => if s.debug_log { "yes" } else { "no" }.into(),
        Row::FirstRow => if s.continue_first { "continue" } else { "suggestions" }.into(),
        Row::Interface => if s.lite { "lite" } else { "full" }.into(),
        Row::Clock => if s.clock_24h { "24" } else { "12" }.into(),
        Row::Resolution => s.ui_resolution.clone(),
        Row::TabShown(tab) => if s.tab_hidden(tab) { "hide" } else { "show" }.into(),
        Row::Pinned(i) => {
            let (id, ..) = library(i)?;
            if s.pinned.iter().any(|pin| pin.id == id) { "pin" } else { "unpin" }.into()
        }
        Row::UiLanguage => Lang::from_code(&s.ui_language).map_or("auto", Lang::code).into(),
        Row::View(i) => s.view(VIEW_KINDS.get(i as usize)?).key().to_string(),
        Row::HomeRow(i) => if s.row_hidden(super::home::row_keys().get(i as usize)?) { "hide" } else { "show" }.into(),
        Row::Account => state.account.as_ref().map(|a| tr!("{} on {}", a.user_name, a.server_name))?,
        Row::LogFile => {
            if cfg!(webos) {
                crate::platform::data_dir().join("kipper.log").display().to_string()
            } else {
                t("Printed in the terminal").to_string()
            }
        }
        Row::SignOut => return None,
    })
}

fn value_label(row: Row, state: &State) -> Option<String> {
    let value = value(row, state)?;
    let options = options(row, state);
    // a row with nothing to choose (who's signed in, where the log is) shows its value as it is
    if options.is_empty() {
        return Some(value);
    }
    options.into_iter().find(|(v, _)| *v == value).map(|(_, label)| label)
}

pub struct SettingsPage {
    libraries_key: u64,
    focus: usize,
    scroll: f32,
    /// the row whose options are open, the option focused, and the list's scroll
    open: Option<(Row, usize, f32)>,
}

const ROW_H: f32 = 76.0;
const ROW_GAP: f32 = 8.0;
const SECTION_GAP: f32 = 26.0;
const SECTION_TITLE: f32 = 38.0;
const LIST_X: f32 = 864.0;
const LIST_W: f32 = 1020.0;

impl SettingsPage {
    pub fn new() -> SettingsPage {
        SettingsPage { libraries_key: next_key(), focus: 0, scroll: 0.0, open: None }
    }

    fn rows() -> Vec<Row> {
        sections().into_iter().flat_map(|(_, rows)| rows).collect()
    }

    fn apply(&mut self, row: Row, chosen: &str, env: &mut Env) -> Nav {
        let s = &mut env.state.settings;
        match row {
            Row::Quality => s.video_quality = chosen.into(),
            Row::AutoSkip => s.auto_skip = chosen == "auto",
            Row::AutoNext => s.auto_next = chosen == "countdown",
            Row::MpvFullscreen => s.mpv_fullscreen = chosen == "yes",
            Row::AudioLanguage | Row::SubtitleLanguage | Row::SubtitleMode => {
                let Some(mut prefs) = prefs() else { return Nav::Stay };
                match row {
                    Row::AudioLanguage => prefs.audio_language = chosen.into(),
                    Row::SubtitleLanguage => prefs.subtitle_language = chosen.into(),
                    _ => prefs.subtitle_mode = chosen.into(),
                }
                if let Ok(mut held) = PREFS.lock() {
                    *held = Some(prefs.clone());
                }
                env.worker.send(Command::SetPrefs(prefs));
                return Nav::Stay;
            }
            Row::RefreshLibraries => return Nav::Stay,
            Row::Subtitles => s.subtitles = chosen.into(),
            Row::Previews => s.previews = chosen == "yes",
            Row::SkipFor => s.skip_for = chosen.parse().unwrap_or(10),
            Row::SubtitleSize => s.subtitle_size = chosen.into(),
            Row::SubtitleTiming => s.subtitle_delay_ms = chosen.parse().unwrap_or(0),
            Row::ControlsSize => s.small_controls = chosen == "small",
            Row::DebugLog => s.debug_log = chosen == "yes",
            Row::FirstRow => s.continue_first = chosen == "continue",
            Row::Interface => s.lite = chosen == "lite",
            Row::Clock => s.clock_24h = chosen == "24",
            Row::Resolution => s.ui_resolution = chosen.into(),
            Row::TabShown(tab) => {
                s.hidden_tabs.retain(|key| key != tab.key());
                if chosen == "hide" {
                    s.hidden_tabs.push(tab.key().to_string());
                }
            }
            Row::Pinned(i) => {
                let Some((id, name, collection)) = library(i) else { return Nav::Stay };
                s.pinned.retain(|pin| pin.id != id);
                if chosen == "pin" {
                    s.pinned.push(Pin { id, name: name.to_string(), collection });
                }
            }
            Row::View(i) => {
                let Some(kind) = VIEW_KINDS.get(i as usize) else { return Nav::Stay };
                s.set_view(kind, View::from_key(chosen));
            }
            Row::HomeRow(i) => {
                let mut keys = super::home::row_keys();
                let i = i as usize;
                let Some(key) = keys.get(i).cloned() else { return Nav::Stay };
                match chosen {
                    "up" | "down" => {
                        let to = if chosen == "up" { i.checked_sub(1) } else { Some(i + 1).filter(|j| *j < keys.len()) };
                        let Some(to) = to else { return Nav::Stay };
                        keys.swap(i, to);
                        super::home::arrange(&keys);
                        s.home_order = keys;
                        // the focus goes with the row
                        if let Some(at) = Self::rows().iter().position(|r| *r == Row::HomeRow(to as u8)) {
                            self.focus = at;
                        }
                    }
                    _ => {
                        s.hidden_rows.retain(|k| *k != key);
                        if chosen == "hide" {
                            s.hidden_rows.push(key);
                        }
                    }
                }
            }
            // at once: everything, this page too, draws in it from the next frame
            Row::UiLanguage => {
                s.ui_language = chosen.into();
                i18n::apply(chosen);
            }
            Row::Account | Row::SignOut | Row::LogFile => return Nav::Stay,
        }
        Nav::SettingsChanged
    }
}

impl Page for SettingsPage {
    fn shown(&mut self, env: &mut Env) {
        env.worker.send(Command::Libraries { key: self.libraries_key });
        env.worker.send(Command::GetPrefs { key: self.libraries_key });
    }

    fn event(&mut self, event: &Event, _env: &mut Env) {
        if let Event::Prefs { key, prefs } = event
            && *key == self.libraries_key
            && let Ok(mut held) = PREFS.lock()
        {
            *held = Some(prefs.clone());
        }
        if let Event::Libraries { key, cards } = event
            && *key == self.libraries_key
            && let Ok(mut libraries) = LIBRARIES.lock()
        {
            // names live as long as the app (a handful of short strings, kept once each)
            *libraries = cards
                .iter()
                .map(|card| {
                    let name: &'static str = libraries
                        .iter()
                        .find(|(id, name, _)| *id == card.id && *name == card.title)
                        .map_or_else(|| Box::leak(card.title.clone().into_boxed_str()) as &'static str, |(_, name, _)| *name);
                    (card.id.clone(), name, card.collection.clone())
                })
                .collect();
        }
    }

    /// The pointer: a setting (area 0) or one of the open setting's options (area 1).
    fn hover(&mut self, spot: Spot) {
        match (&mut self.open, spot.area) {
            (Some((_, focus, _)), 1) => *focus = spot.index,
            (None, 0) => self.focus = spot.index,
            _ => {}
        }
    }

    fn click(&mut self, spot: Spot, _at: (f32, f32), env: &mut Env) -> Option<Nav> {
        // a click beside the open options closes them
        (self.open.is_some() && spot.area != 1).then(|| self.key(Key::Back, env))
    }

    fn key(&mut self, key: Key, env: &mut Env) -> Nav {
        if let Some((row, focus, _)) = self.open.as_mut() {
            let count = options(*row, env.state).len();
            match key {
                Key::Up => *focus = focus.saturating_sub(1),
                Key::Down => *focus = (*focus + 1).min(count.saturating_sub(1)),
                Key::Back => self.open = None,
                Key::Ok => {
                    let row = *row;
                    let chosen = options(row, env.state).get(*focus).map(|(v, _)| v.clone());
                    self.open = None;
                    if let Some(chosen) = chosen {
                        return self.apply(row, &chosen, env);
                    }
                }
                _ => {}
            }
            return Nav::Stay;
        }
        let rows = Self::rows();
        match key {
            Key::Up => {
                if self.focus == 0 {
                    return Nav::Bar;
                }
                self.focus -= 1;
            }
            Key::Down => self.focus = (self.focus + 1).min(rows.len() - 1),
            Key::Back => return Nav::Back,
            Key::Ok => match rows[self.focus] {
                Row::Account => {}
                Row::RefreshLibraries => {
                    env.worker.send(Command::RefreshLibraries);
                    return Nav::Stay;
                }
                Row::SignOut => {
                    return Nav::Alert(Alert::new(
                        Text::Key("Sign Out"),
                        Some(Text::Key("Are you sure you want to sign out?")),
                        AlertAction::SignOut,
                    ));
                }
                row => {
                    let list = options(row, env.state);
                    let current = value(row, env.state);
                    let focus = list.iter().position(|(v, _)| Some(v) == current.as_ref()).unwrap_or(0);
                    self.open = Some((row, focus, 0.0));
                }
            },
            _ => {}
        }
        Nav::Stay
    }

    fn draw(&mut self, ui: &mut Ui, state: &State, focused: bool) {
        let (top, bottom) = (136.0, 1056.0);
        // side column, centred in the page's height
        let column_h = 300.0 + 40.0 + 68.0 + 10.0 + 28.0;
        let y0 = top + (bottom - top - column_h) / 2.0;
        let tile = Rect::new(48.0 + (620.0 - 300.0) / 2.0, y0, 300.0, 300.0);
        ui.gfx.gradient_rounded(tile, 66.0, Color::rgb(0x3a3a42), Color::rgb(0x1c1c21), true);
        ui.gfx.icon_centered(Icon::Gear, tile.x + 150.0, tile.y + 150.0, 190.0, Color::rgb(0xd1d1d6));
        ui.text_centered(Font::Bold, 56.0, 358.0, y0 + 340.0, t("Settings"), TEXT);
        let version = concat!("Kipper ", env!("CARGO_PKG_VERSION"));
        ui.text_centered(Font::Regular, 22.0, 358.0, y0 + 418.0, version, DIM);

        let list_top = 146.0;
        let list_bottom = 1056.0;
        ui.gfx.clip(Some(Rect::new(LIST_X - 20.0, list_top, LIST_W + 40.0, list_bottom - list_top)));
        if let Some((row, focus, scroll)) = self.open.as_mut() {
            let list = options(*row, state);
            let current = value(*row, state);
            let target = (*focus as f32 * (ROW_H + ROW_GAP) + SECTION_TITLE - (list_bottom - list_top) / 2.0).max(0.0);
            *scroll = approach(*scroll, pointer::follow(*scroll, target), ui.dt, 14.0);
            let mut y = list_top - *scroll;
            section_title(ui, &row.label().to_uppercase(), y);
            y += SECTION_TITLE;
            for (index, (v, label)) in list.iter().enumerate() {
                let look = focused && index == *focus;
                let r = row_rect(y, look);
                ui.hit(row_rect(y, false), Spot::new(1, 0, index));
                draw_row_box(ui, r, look);
                let ink = if look { BG } else { TEXT };
                ui.gfx.text(Font::Regular, 25.0, r.x + 26.0, r.y + 23.0, label, ink, Some(r.w - 100.0));
                if Some(v) == current.as_ref() {
                    ui.gfx.icon(Icon::Check, r.x + r.w - 26.0 - 26.0, r.y + 25.0, 26.0, ink);
                }
                y += ROW_H + ROW_GAP;
            }
        } else {
            let mut y = list_top;
            let mut index = 0;
            let mut focus_y = 0.0;
            // where the focused row sits, to scroll to it
            for (_, rows) in sections() {
                y += SECTION_TITLE;
                for _ in rows {
                    if index == self.focus {
                        focus_y = y - list_top;
                    }
                    y += ROW_H + ROW_GAP;
                    index += 1;
                }
                y += SECTION_GAP;
            }
            let target = (focus_y - (list_bottom - list_top) / 2.0 + ROW_H).clamp(0.0, (y - list_bottom).max(0.0));
            self.scroll = approach(self.scroll, pointer::follow(self.scroll, target), ui.dt, 14.0);
            let mut y = list_top - self.scroll;
            let mut index = 0;
            for (title, rows) in sections() {
                section_title(ui, title, y);
                y += SECTION_TITLE;
                for row in rows {
                    let look = focused && index == self.focus;
                    let r = row_rect(y, look);
                    ui.hit(row_rect(y, false), Spot::new(0, 0, index));
                    draw_row_box(ui, r, look);
                    let ink = if look { BG } else { TEXT };
                    let soft = if look { Color(0.043, 0.043, 0.055, 0.62) } else { MUTED };
                    ui.gfx.icon(row.icon(), r.x + 26.0, r.y + 24.0, 28.0, ink);
                    ui.gfx.text(Font::Regular, 25.0, r.x + 72.0, r.y + 23.0, row.label(), ink, Some(r.w - 600.0));
                    let has_options = !matches!(row, Row::SignOut | Row::Account | Row::RefreshLibraries | Row::LogFile);
                    let mut right = r.x + r.w - 26.0;
                    if has_options {
                        ui.gfx.icon(Icon::ChevronRight, right - 22.0, r.y + 27.0, 22.0, if look { soft } else { DIM });
                        right -= 22.0 + 14.0;
                    }
                    let shown = value_label(row, state);
                    match shown {
                        Some(text) => {
                            // as wide as the label leaves room for (a log's path is long)
                            let room = (right - (r.x + 72.0 + ui.gfx.measure(Font::Regular, 25.0, row.label()) + 32.0)).max(200.0);
                            let w = ui.gfx.measure(Font::Regular, 25.0, &text).min(room);
                            ui.gfx.text(Font::Regular, 25.0, right - w, r.y + 23.0, &text, soft, Some(room));
                        }
                        None if has_options => ui.skeleton(Rect::new(right - 140.0, r.y + 27.0, 140.0, 22.0), 6.0),
                        None => {}
                    }
                    y += ROW_H + ROW_GAP;
                    index += 1;
                }
                y += SECTION_GAP;
            }
        }
        ui.gfx.clip(None);
    }
}

fn section_title(ui: &mut Ui, title: &str, y: f32) {
    let mut x = LIST_X + 12.0 + 24.0;
    for ch in title.chars() {
        x += ui.gfx.text(Font::Bold, 20.0, x, y, &ch.to_string(), DIM, None) + 1.2;
    }
}

fn row_rect(y: f32, focused: bool) -> Rect {
    let r = Rect::new(LIST_X + 12.0, y, LIST_W - 24.0, ROW_H);
    if focused { r.scaled(1.02) } else { r }
}

fn draw_row_box(ui: &mut Ui, r: Rect, focused: bool) {
    ui.gfx.rect(r, 14.0, if focused { TEXT } else { Color(1.0, 1.0, 1.0, 0.07) });
}

#[cfg(test)]
mod tests {
    #[test]
    fn subtitle_size_and_timing_have_sensible_choices() {
        let mut settings = Settings::default();
        assert_eq!(settings.subtitle_scale(), 1.0);
        settings.subtitle_size = "huge".into();
        assert_eq!(settings.subtitle_scale(), 1.5);
        settings.subtitle_size = "nonsense".into();
        assert_eq!(settings.subtitle_scale(), 1.0, "an unknown size is normal");
        assert!(super::SUBTITLE_DELAYS.contains(&0));
        assert_eq!(super::delay_label(0), crate::app::i18n::t("In sync"));
        let later = super::delay_label(250);
        assert!(later.contains("25"), "{later}");
    }

    #[test]
    fn old_settings_get_drawn_subtitles_and_lose_4k_once() {
        let dir = std::env::temp_dir().join(format!("kipper-settings-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("settings.json"), r#"{"video_quality":"2160p","subtitles":"hardsub"}"#).unwrap();
        let mut settings = Settings::load(&dir);
        assert_eq!(settings.subtitles, "softsub", "the dead setting starts on the new default");
        assert_eq!(settings.video_quality, "1080p");
        assert_eq!(settings.version, super::VERSION);
        // chosen afterwards, it stays
        settings.subtitles = "hardsub".into();
        settings.save();
        assert_eq!(Settings::load(&dir).subtitles, "hardsub");
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::Settings;

    #[test]
    fn settings_saved_before_the_language_was_one_still_load() {
        let saved = r#"{"video_quality":"720p","subtitles":"softsub","previews":false,"continue_first":true,"lite":false,
            "clock_24h":false,"hidden_tabs":["music"],"ui_resolution":"1080p","last_profile":null}"#;
        let settings: Settings = serde_json::from_str(saved).unwrap();
        assert_eq!(settings.ui_language, "auto");
        assert_eq!((settings.video_quality.as_str(), settings.clock_24h), ("720p", false));
    }

    #[test]
    fn rows_with_nothing_to_choose_show_their_value() {
        use super::*;
        use crate::app::i18n::tr;
        let mut state = crate::app::testing::state();
        state.account = Some(crate::app::worker::Account { user_name: "Zoey".into(), server_name: "Attic".into(), ..Default::default() });
        assert_eq!(value_label(Row::Account, &state).as_deref(), Some(tr!("{} on {}", "Zoey", "Attic").as_str()));
        assert!(value_label(Row::LogFile, &state).is_some_and(|v| !v.is_empty()), "where the log is");
    }
}

