//! The app: a screen at a time before the catalog (starting, then signing in), then the catalog: a top bar of tabs
//! over the tab's page. Pages opened from them (a series, an album, a library) stack on top, and a dialog can cover
//! everything. Driven by the remote (or a keyboard and mouse) and by what the worker sends back; drawing is
//! immediate mode, each frame draws the current state. docs/state-machines.md has the screens' transitions.

mod album;
mod alert;
mod blurhash;
mod controls;
mod feed;
mod grid;
mod home;
pub mod i18n;
mod images;
mod keyboard;
#[cfg(not(webos))]
mod mpv;
pub mod music;
mod player;
pub mod pointer;
mod settings;
mod shelves;
mod show;
mod signin;
mod theme;
mod topbar;
mod ui;
pub mod worker;

use std::collections::HashMap;
use std::time::Instant;

use kipper_jf::model::{Card, Kind};

use crate::gfx::{Color, Font, Rect, Renderer};
use crate::platform::{self, Input, Key};
use alert::{Alert, AlertAction, Choice};
use i18n::Text;
use images::Images;
use pointer::{Act, Hit, Hits, Layer, Spot};
use settings::Settings;
use signin::{SignIn, SignInNav};
use theme::*;
use topbar::{BarNav, Tab, TopBar};
use ui::Ui;
use worker::{Account, Command, Event, Worker};

/// What a page asks of the app after a key.
pub enum Nav {
    Stay,
    /// focus goes up to the top bar
    Bar,
    /// the page has nothing to do with Back: the app goes back
    Back,
    /// open what a card shows (a series' page, an album, a library)
    Open(Card),
    /// a page over the current one
    Push(Box<dyn Page>),
    /// the settings changed: save them and let every page know
    SettingsChanged,
    Alert(Alert),
    #[allow(dead_code)] // pages may say something passing; none does just now
    Toast(Text),
    /// play an episode, film or song (from where it was left); iteration 1 shows a toast instead
    Play(Card),
    /// play songs in turn, from the one at the index
    PlayQueue(Vec<Card>, usize),
    /// steer the music playing
    Music(music::MusicAction),
    /// down past the page's end (nothing below it)
    Below,
}

pub struct State {
    pub settings: Settings,
    /// who's signed in, once someone is
    pub account: Option<Account>,
    /// bumped when something was marked watched or played: pages showing progress reload when it moves
    pub watched: u64,
    /// the music playing, as it stands this frame
    pub music: Option<music::NowPlaying>,
}

/// What a page gets to act with.
pub struct Env<'a> {
    pub worker: &'a Worker,
    pub state: &'a mut State,
}

pub trait Page {
    /// Draws the page. `focused` is false while the top bar has the focus.
    fn draw(&mut self, ui: &mut Ui, state: &State, focused: bool);
    fn key(&mut self, key: Key, env: &mut Env) -> Nav;
    /// A character typed on a real keyboard (backspace as `\u{8}`). Returns whether the page took it.
    fn text(&mut self, _c: char) -> bool {
        false
    }
    /// The pointer is on something the page drew with `spot`: the focus goes there.
    fn hover(&mut self, _spot: Spot) {}
    /// The pointer moved (anywhere). Returns whether that brought something up (what's under it is looked at again).
    fn moved(&mut self) -> bool {
        false
    }
    /// A click on something the page drew (after `hover`), `at` where in it (0 to 1 across and down). `None`: the
    /// click is OK.
    fn click(&mut self, _spot: Spot, _at: (f32, f32), _env: &mut Env) -> Option<Nav> {
        None
    }
    /// A notch of the wheel. `None`: it's Down (or Up), as the arrows.
    fn wheel(&mut self, _down: bool, _env: &mut Env) -> Option<Nav> {
        None
    }
    fn event(&mut self, _event: &Event, _env: &mut Env) {}
    /// The page became the one shown (to load what it needs the first time).
    fn shown(&mut self, _env: &mut Env) {}
    /// The settings changed.
    fn settings_changed(&mut self, _env: &mut Env) {}

    /// The page is leaving the stack, however it goes (Back, a tab, signing out): what it holds (a player's
    /// stream) is let go and the server told.
    fn closing(&mut self, _env: &mut Env) {}

    /// A page there's only ever one of on top (Now Playing): opening it again from the bar just goes back to it.
    fn single(&self) -> Option<&'static str> {
        None
    }
    /// Asked each frame while the top bar has the focus: the page wants it (its content just arrived).
    fn take_focus(&mut self) -> bool {
        false
    }
    /// The top bar shows over this page (a library's grid), and Up from its top goes there.
    fn wants_bar(&self) -> bool {
        false
    }
    /// The page shows video under it (the TV's video window): the frame is cleared to transparent.
    fn transparent(&self) -> bool {
        false
    }
    /// Each frame, before drawing.
    fn tick(&mut self, _env: &mut Env) {}
    /// The focused field's text, for Ctrl+C.
    fn copy_text(&self) -> Option<String> {
        None
    }
    /// The video player (music waits while one's open).
    fn is_player(&self) -> bool {
        false
    }
    /// The page is done (a form saved): the app closes it.
    fn finished(&self) -> bool {
        false
    }
}

enum Screen {
    /// launch: the saved session is being checked. When that fails (no network yet, the server down) it says so and
    /// goes again by itself, sooner with OK; Back gives up on it and goes to choosing a server.
    Starting { failed: Option<Text>, failures: u32, retry_at: Option<Instant> },
    SignIn(Box<SignIn>),
    Main(Box<Main>),
}

impl Screen {
    fn starting() -> Screen {
        Screen::Starting { failed: None, failures: 0, retry_at: None }
    }
}

struct Main {
    bar: TopBar,
    /// the bar has the focus (else the page does)
    in_bar: bool,
    pages: HashMap<Tab, Box<dyn Page>>,
}

pub struct KipperApp {
    worker: Worker,
    images: Images,
    screen: Screen,
    state: State,
    /// pages over the screen, the last one shown
    stack: Vec<Box<dyn Page>>,
    music: music::Music,
    alert: Option<Alert>,
    message: Option<(Text, Instant)>,
    last: Instant,
    started: Instant,
    /// when the catalog opened, to log how long the home's first row took
    signed_in_at: Option<Instant>,
    frame: u64,
    /// what can be clicked, as drawn: this frame's being filled, the last one's looked in
    hits: Hits,
    drawn: Vec<Hit>,
    /// what the pointer last focused, so standing still on it doesn't focus it again
    hovered: Option<(Layer, Spot)>,
    /// the last OK and whether it came as a click: one press can come as both the pointer's button and the key
    pressed: Option<(Instant, bool)>,
}

impl KipperApp {
    pub fn new() -> KipperApp {
        let dir = platform::data_dir();
        eprintln!("kipper: data in {}", dir.display());
        let worker = Worker::start(dir.clone());
        KipperApp::with_worker(worker, &dir)
    }

    fn with_worker(worker: Worker, dir: &std::path::Path) -> KipperApp {
        let settings = Settings::load(dir);
        crate::debug::set_debug(settings.debug_log || std::env::var("KIPPER_DEBUG").is_ok_and(|v| v != "0"));
        // before the first frame, which is drawn in it
        i18n::apply(&settings.ui_language);
        let (width, height) = settings.surface_size();
        platform::set_surface_size(width, height);
        worker.send(Command::Start);
        KipperApp {
            worker,
            images: Images::default(),
            screen: Screen::starting(),
            state: State { settings, account: None, watched: 0, music: None },
            stack: Vec::new(),
            music: music::Music::default(),
            alert: None,
            message: None,
            last: Instant::now(),
            started: Instant::now(),
            signed_in_at: None,
            frame: 0,
            hits: Hits::default(),
            drawn: Vec::new(),
            hovered: None,
            pressed: None,
        }
    }

    fn toast(&mut self, message: Text) {
        self.message = Some((message, Instant::now()));
    }

    fn open_main(&mut self) {
        let mut main = Main { bar: TopBar::new(&self.state), in_bar: false, pages: HashMap::new() };
        let mut env = Env { worker: &self.worker, state: &mut self.state };
        show_tab(&mut main, Tab::Home, &mut env);
        self.screen = Screen::Main(Box::new(main));
    }

    /// Signing out or in: every page closes (a player tells the server where it stopped) and the music stops.
    fn close_everything(&mut self) {
        close_all(&mut self.stack, &mut Env { worker: &self.worker, state: &mut self.state });
        self.music.stop(&self.worker);
        self.state.music = None;
    }

    fn handle_event(&mut self, event: Event) {
        if self.music.event(&event, &self.worker) {
            return;
        }
        match event {
            Event::NeedsServer { last } => {
                self.close_everything();
                self.state.account = None;
                self.screen = Screen::SignIn(Box::new(SignIn::new(last, &self.worker)));
            }
            Event::StartFailed(message) => {
                if let Screen::Starting { failed, failures, retry_at } = &mut self.screen {
                    *failures += 1;
                    *retry_at = Some(Instant::now() + feed::retry_delay(*failures));
                    *failed = Some(message);
                }
            }
            Event::SignedIn(account) => {
                eprintln!("kipper: signed in as {} on {} {:.2} s after start", account.user_name, account.server_name, self.started.elapsed().as_secs_f32());
                self.close_everything();
                self.state.account = Some(account);
                self.signed_in_at = Some(Instant::now());
                self.open_main();
            }
            Event::Image { url, width, height, format, pixels } => self.images.arrived(url, width, height, format, pixels),
            Event::ImageFailed(url) => self.images.failed(url),
            Event::Error(message) => self.toast(message),
            Event::Info(message) => self.toast(message),
            Event::Played(..) => {
                self.state.watched += 1;
                self.route(&event);
            }
            other => {
                if let Event::Row { index: 0, .. } = &other
                    && let Some(at) = self.signed_in_at.take()
                {
                    eprintln!("kipper: the home's first row {:.2} s after signing in", at.elapsed().as_secs_f32());
                }
                if let Screen::SignIn(sign_in) = &mut self.screen {
                    sign_in.event(&other, &self.worker);
                }
                self.route(&other);
            }
        }
    }

    /// Hands an event to every page open (each takes what's its own).
    fn route(&mut self, event: &Event) {
        let mut env = Env { worker: &self.worker, state: &mut self.state };
        if let Screen::Main(main) = &mut self.screen {
            for page in main.pages.values_mut() {
                page.event(event, &mut env);
            }
        }
        for page in self.stack.iter_mut() {
            page.event(event, &mut env);
        }
    }

    /// Returns `false` to quit.
    fn handle_key(&mut self, key: Key) -> bool {
        if let Some(alert) = self.alert.as_mut() {
            match alert.key(key) {
                Choice::Open => {}
                Choice::Cancel => self.alert = None,
                Choice::Accept(action) => {
                    self.alert = None;
                    match action {
                        AlertAction::Quit => return false,
                        AlertAction::SignOut => {
                            // the music and any player tell the server where they stopped before the session goes
                            self.close_everything();
                            self.screen = Screen::starting();
                            self.worker.send(Command::SignOut);
                        }
                        AlertAction::Close => {}
                    }
                }
            }
            return true;
        }
        let mut env = Env { worker: &self.worker, state: &mut self.state };
        let bar_over = self.stack.last().is_some_and(|page| page.wants_bar());
        let nav = if let (true, Screen::Main(main)) = (bar_over, &mut self.screen)
            && main.in_bar
        {
            // the bar over a library's page: a tab leaves the page for it, Down goes back into it
            match main.bar.key(key) {
                BarNav::Stay => Nav::Stay,
                BarNav::Show(tab) => {
                    close_all(&mut self.stack, &mut env);
                    main.bar.select(tab, env.state);
                    show_tab(main, tab, &mut env);
                    Nav::Stay
                }
                BarNav::Down => {
                    main.in_bar = false;
                    Nav::Stay
                }
                BarNav::Back => {
                    main.in_bar = false;
                    close_top(&mut self.stack, &mut env);
                    Nav::Stay
                }
                BarNav::Nav(nav) => nav,
            }
        } else if let Some(page) = self.stack.last_mut() {
            match page.key(key, &mut env) {
                Nav::Bar if bar_over && let Screen::Main(main) = &mut self.screen => {
                    main.in_bar = true;
                    main.bar.enter();
                    Nav::Stay
                }
                Nav::Back | Nav::Bar => {
                    close_top(&mut self.stack, &mut env);
                    Nav::Stay
                }
                other => other,
            }
        } else {
            match &mut self.screen {
                Screen::Starting { failed, retry_at, .. } => {
                    match key {
                        // OK after a failure: again now rather than when it's due
                        Key::Ok if failed.is_some() => {
                            *retry_at = None;
                            self.worker.send(Command::Start);
                        }
                        // give up on the saved server and choose another
                        Key::Back if failed.is_some() => self.worker.send(Command::SignOut),
                        Key::Back => return false,
                        _ => {}
                    }
                    return true;
                }
                Screen::SignIn(sign_in) => match sign_in.key(key, &self.worker) {
                    SignInNav::Stay => Nav::Stay,
                    SignInNav::Quit => Nav::Alert(Alert::new(Text::Key("Exit Kipper?"), None, AlertAction::Quit)),
                },
                Screen::Main(main) => {
                    if main.in_bar {
                        match main.bar.key(key) {
                            BarNav::Stay => Nav::Stay,
                            BarNav::Show(tab) => {
                                main.bar.select(tab, env.state);
                                show_tab(main, tab, &mut env);
                                Nav::Stay
                            }
                            BarNav::Down => {
                                main.in_bar = false;
                                Nav::Stay
                            }
                            BarNav::Back => back_to_home(main, &mut env),
                            BarNav::Nav(nav) => nav,
                        }
                    } else {
                        let tab = main.bar.tab;
                        match main.pages.get_mut(&tab).map(|page| page.key(key, &mut env)).unwrap_or(Nav::Bar) {
                            Nav::Bar => {
                                main.in_bar = true;
                                main.bar.enter();
                                Nav::Stay
                            }
                            // Back in a tab's page goes up to its tab in the bar first; Back again there goes Home
                            Nav::Back if main.bar.tab != Tab::Home => {
                                main.in_bar = true;
                                main.bar.enter();
                                Nav::Stay
                            }
                            Nav::Back => back_to_home(main, &mut env),
                            other => other,
                        }
                    }
                }
            }
        };
        self.apply(nav);
        true
    }

    /// A character typed on a real keyboard: the page (or sign-in step) with a field takes it; anywhere else in the
    /// catalog a letter starts a search, and a backspace is Back. Returns `false` to quit.
    fn handle_text(&mut self, c: char) -> bool {
        if self.alert.is_some() {
            return true;
        }
        let taken = match (self.stack.last_mut(), &mut self.screen) {
            (Some(page), _) => page.text(c),
            (None, Screen::SignIn(sign_in)) => sign_in.text(c),
            (None, Screen::Main(main)) => {
                let tab = main.bar.tab;
                let taken = main.pages.get_mut(&tab).is_some_and(|page| page.text(c));
                if !taken && c.is_alphanumeric() {
                    // typing anywhere searches
                    let mut env = Env { worker: &self.worker, state: &mut self.state };
                    main.bar.select(Tab::Search, env.state);
                    show_tab(main, Tab::Search, &mut env);
                    main.in_bar = false;
                    main.pages.get_mut(&Tab::Search).is_some_and(|page| page.text(c))
                } else {
                    taken
                }
            }
            _ => false,
        };
        if !taken && c == '\u{8}' {
            return self.handle_key(Key::Back);
        }
        true
    }

    fn apply(&mut self, nav: Nav) {
        match nav {
            Nav::Stay | Nav::Bar | Nav::Back => {}
            Nav::Open(card) => self.open(card),
            Nav::Push(mut page) => {
                if let Screen::Main(main) = &mut self.screen {
                    main.in_bar = false;
                }
                if page.single().is_some() && self.stack.last().and_then(|top| top.single()) == page.single() {
                    return;
                }
                page.shown(&mut Env { worker: &self.worker, state: &mut self.state });
                self.stack.push(page);
            }
            Nav::SettingsChanged => {
                self.state.settings.save();
                crate::debug::set_debug(self.state.settings.debug_log || std::env::var("KIPPER_DEBUG").is_ok_and(|v| v != "0"));
                let (width, height) = self.state.settings.surface_size();
                platform::set_surface_size(width, height);
                if let Screen::Main(main) = &mut self.screen {
                    // pinned tabs are made again (their places may have moved)
                    main.pages.retain(|tab, _| !matches!(tab, Tab::Pinned(_)));
                    main.bar.settings_changed(&self.state);
                    let mut env = Env { worker: &self.worker, state: &mut self.state };
                    for page in main.pages.values_mut() {
                        page.settings_changed(&mut env);
                    }
                }
            }
            Nav::Alert(alert) => self.alert = Some(alert),
            Nav::Toast(text) => self.toast(text),
            Nav::Play(card) if card.kind == Kind::Song => self.music.play(vec![card], 0, &self.worker),
            Nav::Play(card) => {
                // a video takes over from the music, which goes on when it's done
                self.music.suspend(&self.worker);
                self.apply(Nav::Push(Box::new(player::PlayerPage::new(vec![card], 0))));
            }
            Nav::PlayQueue(cards, at) => self.music.play(cards, at, &self.worker),
            Nav::Music(action) => self.music.act(action, &self.worker),
            Nav::Below => {}
        }
    }

    /// Opens what a card stands for.
    fn open(&mut self, card: Card) {
        let page: Box<dyn Page> = match card.kind {
            Kind::Series | Kind::Movie => Box::new(show::ShowPage::new(card.id.clone(), card, None)),
            Kind::Episode | Kind::Season => match card.series_id.clone() {
                Some(id) => Box::new(show::ShowPage::new(id, card.clone(), Some(card).filter(|c| c.kind == Kind::Episode))),
                None => return,
            },
            Kind::Album | Kind::Playlist => Box::new(album::AlbumPage::new(card)),
            // a song plays (its album is a step away, in Now Playing)
            Kind::Song => return self.apply(Nav::Play(card)),
            Kind::Library => {
                // a pinned library is its tab
                if let Some(i) = self.state.settings.pinned.iter().position(|pin| pin.id == card.id)
                    && let Screen::Main(main) = &mut self.screen
                {
                    let tab = Tab::Pinned(i as u8);
                    let mut env = Env { worker: &self.worker, state: &mut self.state };
                    main.bar.select(tab, env.state);
                    show_tab(main, tab, &mut env);
                    main.in_bar = false;
                    return;
                }
                Box::new(grid::GridPage::folder(&card))
            }
            Kind::BoxSet | Kind::Artist | Kind::Person => Box::new(grid::GridPage::folder(&card)),
            Kind::Video => return self.apply(Nav::Play(card)),
        };
        self.apply(Nav::Push(page));
    }
}

/// Takes the top page off the stack, letting it close.
fn close_top(stack: &mut Vec<Box<dyn Page>>, env: &mut Env) {
    if let Some(mut page) = stack.pop() {
        page.closing(env);
    }
}

/// Takes every page off the stack, top first.
fn close_all(stack: &mut Vec<Box<dyn Page>>, env: &mut Env) {
    while let Some(mut page) = stack.pop() {
        page.closing(env);
    }
}

/// One press of OK can arrive both as the pointer's button and as the key: the second within this is the same press.
const SAME_PRESS: std::time::Duration = std::time::Duration::from_millis(250);

impl KipperApp {
    /// What the remote did. Returns `false` to quit.
    fn handle_input(&mut self, input: Input, now: Instant) -> bool {
        match input {
            Input::Key(key) => {
                if key == Key::Ok {
                    let clicked = self.pressed.is_some_and(|(at, click)| click && now.duration_since(at) < SAME_PRESS);
                    self.pressed = Some((now, false));
                    if clicked {
                        return true;
                    }
                    // OK while the pointer shows is a click where it is
                    if let Some((x, y)) = self.hits.at
                        && pointer::under(&self.drawn, x, y, self.alert.is_some()).is_some()
                    {
                        return self.click(x, y);
                    }
                } else if matches!(key, Key::Up | Key::Down | Key::Left | Key::Right) {
                    // the remote's arrows hide the pointer
                    self.pointer_gone();
                }
                pointer::set_led(false);
                self.handle_key(key)
            }
            Input::Text(c) => self.handle_text(c),
            Input::Copy => {
                let text = match (self.stack.last(), &self.screen) {
                    (Some(page), _) => page.copy_text(),
                    (None, Screen::SignIn(sign_in)) => sign_in.copy_text(),
                    (None, Screen::Main(main)) => main.pages.get(&main.bar.tab).and_then(|page| page.copy_text()),
                    _ => None,
                };
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    platform::set_clipboard(&text);
                    self.toast(Text::Key("Copied"));
                }
                true
            }
            Input::Move(x, y) => {
                self.hits.at = Some((x, y));
                if self.alert.is_none()
                    && let Some(page) = self.stack.last_mut()
                    && page.moved()
                {
                    self.hovered = None;
                }
                self.hover(x, y);
                true
            }
            Input::Click => {
                let keyed = self.pressed.is_some_and(|(at, click)| !click && now.duration_since(at) < SAME_PRESS);
                self.pressed = Some((now, true));
                if keyed {
                    return true;
                }
                match self.hits.at {
                    Some((x, y)) => self.click(x, y),
                    None => true,
                }
            }
            Input::Wheel(notches) => {
                // the wheel moves the focus as the arrows do, and lists follow it
                pointer::set_led(false);
                self.hovered = None;
                let down = notches > 0;
                for _ in 0..notches.unsigned_abs().min(5) {
                    if !self.wheel(down) {
                        return false;
                    }
                }
                true
            }
            Input::Leave => {
                self.pointer_gone();
                true
            }
        }
    }

    /// A notch of the wheel: the page's own scrolling, else Down or Up. Returns `false` to quit.
    fn wheel(&mut self, down: bool) -> bool {
        if self.alert.is_none() {
            let mut env = Env { worker: &self.worker, state: &mut self.state };
            let page = match (self.stack.last_mut(), &mut self.screen) {
                (Some(page), _) => Some(page),
                (None, Screen::Main(main)) if !main.in_bar => main.pages.get_mut(&main.bar.tab),
                _ => None,
            };
            if let Some(nav) = page.and_then(|page| page.wheel(down, &mut env)) {
                self.apply(nav);
                return true;
            }
        }
        self.handle_key(if down { Key::Down } else { Key::Up })
    }

    fn pointer_gone(&mut self) {
        self.hits.at = None;
        self.hovered = None;
    }

    /// The pointer is at `(x, y)`: whatever it's on takes the focus.
    fn hover(&mut self, x: f32, y: f32) {
        let Some(hit) = pointer::under(&self.drawn, x, y, self.alert.is_some()) else {
            self.hovered = None;
            return;
        };
        if hit.act != Act::Focus || self.hovered == Some((hit.layer, hit.spot)) {
            return;
        }
        self.hovered = Some((hit.layer, hit.spot));
        pointer::set_led(true);
        self.focus(hit);
    }

    /// Moves the focus to what `hit` is.
    fn focus(&mut self, hit: Hit) {
        match hit.layer {
            Layer::Alert => {
                if let Some(alert) = self.alert.as_mut() {
                    alert.hover(hit.spot);
                }
            }
            Layer::Bar => {
                if self.stack.last().is_none_or(|page| page.wants_bar())
                    && let Screen::Main(main) = &mut self.screen
                {
                    main.in_bar = true;
                    main.bar.hover(hit.spot);
                }
            }
            Layer::Page => {
                if let Some(page) = self.stack.last_mut() {
                    if let Screen::Main(main) = &mut self.screen {
                        main.in_bar = false;
                        main.bar.leave();
                    }
                    page.hover(hit.spot);
                } else {
                    match &mut self.screen {
                        Screen::SignIn(sign_in) => sign_in.hover(hit.spot),
                        Screen::Main(main) => {
                            main.in_bar = false;
                            main.bar.leave();
                            if let Some(page) = main.pages.get_mut(&main.bar.tab) {
                                page.hover(hit.spot);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// A click at `(x, y)`. Returns `false` to quit.
    fn click(&mut self, x: f32, y: f32) -> bool {
        let Some(hit) = pointer::under(&self.drawn, x, y, self.alert.is_some()) else {
            // the starting screen has nothing to point at: a click anywhere is OK (try again)
            if self.alert.is_none() && self.stack.is_empty() && matches!(self.screen, Screen::Starting { .. }) {
                return self.handle_key(Key::Ok);
            }
            return true;
        };
        let keep = match hit.act {
            Act::Nothing => true,
            Act::Press(key) => self.handle_key(key),
            Act::Scroll => {
                self.focus(hit);
                true
            }
            Act::Focus => {
                self.hovered = Some((hit.layer, hit.spot));
                self.focus(hit);
                let at = ((x - hit.rect.x) / hit.rect.w.max(1.0), (y - hit.rect.y) / hit.rect.h.max(1.0));
                let mut env = Env { worker: &self.worker, state: &mut self.state };
                let page = match hit.layer {
                    Layer::Page if self.alert.is_none() => match (self.stack.last_mut(), &mut self.screen) {
                        (Some(page), _) => Some(page),
                        (None, Screen::Main(main)) => main.pages.get_mut(&main.bar.tab),
                        _ => None,
                    },
                    _ => None,
                };
                match page.and_then(|page| page.click(hit.spot, at, &mut env)) {
                    Some(nav) => {
                        self.apply(nav);
                        true
                    }
                    None => self.handle_key(Key::Ok),
                }
            }
        };
        // what was clicked may have moved the focus: lists catch up with it
        pointer::set_led(false);
        keep
    }

    /// What happens each frame before the keys: the worker's answers, and a start that's due to go again.
    fn tick(&mut self, now: Instant) {
        while let Ok(event) = self.worker.events.try_recv() {
            self.handle_event(event);
        }
        if let Screen::Starting { retry_at, .. } = &mut self.screen
            && retry_at.is_some_and(|at| now >= at)
        {
            *retry_at = None;
            self.worker.send(Command::Start);
        }
    }
}

/// Back on a tab: from any tab to Home, and from Home it asks before leaving.
fn back_to_home(main: &mut Main, env: &mut Env) -> Nav {
    if main.bar.tab == Tab::Home {
        return Nav::Alert(Alert::new(Text::Key("Exit Kipper?"), None, AlertAction::Quit));
    }
    main.bar.select(Tab::Home, env.state);
    show_tab(main, Tab::Home, env);
    main.in_bar = false;
    Nav::Stay
}

/// Makes a tab the one shown, creating its page the first time.
fn show_tab(main: &mut Main, tab: Tab, env: &mut Env) {
    let page = main.pages.entry(tab).or_insert_with(|| new_page(tab, env.state));
    page.shown(env);
}

fn new_page(tab: Tab, state: &State) -> Box<dyn Page> {
    match tab {
        Tab::Pinned(i) => match state.settings.pinned.get(i as usize) {
            Some(pin) => Box::new(grid::GridPage::folder(&pin.card())),
            None => Box::new(home::HomePage::new()),
        },
        Tab::Home => Box::new(home::HomePage::new()),
        Tab::Settings => Box::new(settings::SettingsPage::new()),
        other => Box::new(grid::GridPage::tab(other)),
    }
}

impl platform::App for KipperApp {
    fn frame(&mut self, gfx: &mut Renderer, input: &[Input]) -> bool {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.1);
        self.last = now;
        // the screen's size decides how big pictures are asked for
        let (_, fb_height) = gfx.framebuffer();
        let scale = fb_height as f32 / 1080.0;
        if (scale - kipper_jf::model::display_scale()).abs() > 0.01 || self.frame == 0 {
            kipper_jf::model::set_display_scale(scale);
            self.images.set_scale(scale);
        }
        self.frame += 1;
        self.images.next_frame(gfx);
        self.tick(now);
        for input in input {
            if !self.handle_input(*input, now) {
                return false;
            }
        }
        if let Some(page) = self.stack.last_mut() {
            page.tick(&mut Env { worker: &self.worker, state: &mut self.state });
        }
        if self.stack.last().is_some_and(|page| page.finished()) {
            close_top(&mut self.stack, &mut Env { worker: &self.worker, state: &mut self.state });
        }
        // the music moves on, and every page sees where it is; set aside for a video, it goes on once that's gone
        if self.music.suspended() && !self.stack.iter().any(|page| page.is_player()) {
            self.music.resume(&self.worker);
        }
        self.music.tick(&self.worker);
        let music = self.music.snapshot();
        let changed = music.is_some() != self.state.music.is_some();
        self.state.music = music;
        if changed && let Screen::Main(main) = &mut self.screen {
            main.bar.settings_changed(&self.state);
        }

        let transparent = self.alert.is_none() && self.stack.last().is_some_and(|page| page.transparent());
        gfx.begin(if transparent { Color(0.0, 0.0, 0.0, 0.0) } else { BG });
        let t = (now - self.started).as_secs_f32();
        self.drawn = self.hits.take();
        let mut ui = Ui { gfx, images: &mut self.images, worker: &self.worker, dt, t, hits: &mut self.hits };
        if let Some(page) = self.stack.last_mut() {
            match &mut self.screen {
                Screen::Main(main) if page.wants_bar() => {
                    page.draw(&mut ui, &self.state, !main.in_bar && self.alert.is_none());
                    ui.hits.layer = Layer::Bar;
                    main.bar.draw(&mut ui, &self.state, main.in_bar && self.alert.is_none());
                    ui.hits.layer = Layer::Page;
                }
                _ => page.draw(&mut ui, &self.state, self.alert.is_none()),
            }
            #[cfg(not(webos))]
            if !page.is_player() {
                ui.hits.layer = Layer::Bar;
                topbar::back_button(&mut ui);
                ui.hits.layer = Layer::Page;
            }
        } else {
            match &mut self.screen {
                Screen::Starting { failed, .. } => {
                    let failed = failed.as_ref().map(|message| message.get());
                    signin::draw_starting(&mut ui, failed.as_deref());
                }
                Screen::SignIn(sign_in) => sign_in.draw(&mut ui),
                Screen::Main(main) => {
                    let tab = main.bar.tab;
                    if main.in_bar && main.bar.idle() && main.pages.get_mut(&tab).is_some_and(|page| page.take_focus()) {
                        main.in_bar = false;
                    }
                    if let Some(page) = main.pages.get_mut(&tab) {
                        page.draw(&mut ui, &self.state, !main.in_bar && self.alert.is_none());
                    }
                    ui.hits.layer = Layer::Bar;
                    main.bar.draw(&mut ui, &self.state, main.in_bar && self.alert.is_none());
                    ui.hits.layer = Layer::Page;
                }
            }
        }
        if let Some(alert) = &self.alert {
            ui.hits.layer = Layer::Alert;
            alert.draw(&mut ui);
        }
        if let Some((message, at)) = &self.message {
            if now.duration_since(*at).as_secs_f32() < 3.5 {
                let message = message.get();
                let w = (ui.gfx.measure(Font::Regular, 24.0, &message) + 64.0).min(1920.0 - 96.0);
                let r = Rect::new((1920.0 - w) / 2.0, 1080.0 - 120.0, w, 64.0);
                ui.gfx.rect(r, 32.0, SURFACE.alpha(0.96));
                ui.gfx.text(Font::Regular, 24.0, r.x + 32.0, r.y + 17.0, &message, TEXT, Some(r.w - 64.0));
            } else {
                self.message = None;
            }
        }
        ui.gfx.end();
        true
    }
}

/// What the pages' tests act with: settings in a folder of their own, nobody signed in, a worker with nothing behind.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub fn dir() -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kipper-test-{}-{n}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    pub fn state() -> State {
        State { settings: Settings::load(&dir()), account: None, watched: 0, music: None }
    }

    /// The commands sent so far.
    pub fn sent(commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>) -> Vec<Command> {
        let mut out = Vec::new();
        while let Ok(command) = commands.try_recv() {
            out.push(command);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testing::sent;
    use super::*;

    fn app() -> (KipperApp, tokio::sync::mpsc::UnboundedReceiver<Command>, std::sync::mpsc::Sender<Event>) {
        let (worker, mut commands, events) = Worker::detached();
        let app = KipperApp::with_worker(worker, &testing::dir());
        assert!(matches!(sent(&mut commands)[..], [Command::Start]), "the saved session is checked first");
        (app, commands, events)
    }

    fn account() -> Account {
        Account { server_name: "Attic".into(), user_name: "Zoey".into(), ..Default::default() }
    }

    #[test]
    fn no_session_goes_to_choosing_a_server_and_signing_in_opens_home() {
        let (mut app, mut commands, events) = app();
        events.send(Event::NeedsServer { last: None }).unwrap();
        app.tick(Instant::now());
        assert!(matches!(app.screen, Screen::SignIn(_)));
        assert!(matches!(sent(&mut commands)[..], [Command::Discover]));
        events.send(Event::SignedIn(account())).unwrap();
        app.tick(Instant::now());
        assert!(matches!(&app.screen, Screen::Main(main) if main.bar.tab == Tab::Home));
        assert!(sent(&mut commands).iter().any(|c| matches!(c, Command::LoadHome { .. })), "the home loads at once");
    }

    #[test]
    fn a_session_that_couldnt_be_checked_is_tried_again_and_back_gives_up_on_it() {
        let (mut app, mut commands, events) = app();
        events.send(Event::StartFailed(Text::Plain("no route to host".into()))).unwrap();
        app.tick(Instant::now());
        assert!(matches!(app.screen, Screen::Starting { failed: Some(_), .. }));
        app.handle_key(Key::Ok);
        assert!(matches!(sent(&mut commands)[..], [Command::Start]), "OK tries again now");
        app.handle_key(Key::Back);
        assert!(matches!(sent(&mut commands)[..], [Command::SignOut]), "Back chooses another server");
    }

    #[test]
    fn cards_open_the_page_for_what_they_are() {
        let (mut app, _commands, events) = app();
        events.send(Event::SignedIn(account())).unwrap();
        app.tick(Instant::now());
        let episode = Card { id: "e".into(), kind: Kind::Episode, series_id: Some("s".into()), ..Default::default() };
        app.open(episode);
        let album = Card { id: "a".into(), kind: Kind::Album, ..Default::default() };
        app.open(album);
        let library = Card { id: "l".into(), kind: Kind::Library, collection: Some("movies".into()), ..Default::default() };
        app.open(library);
        assert_eq!(app.stack.len(), 3, "a series page, an album page and a library grid");
        let video = Card { id: "v".into(), kind: Kind::Video, ..Default::default() };
        app.open(video);
        assert_eq!(app.stack.len(), 4, "a video opens the player");
    }

    #[test]
    fn typing_in_the_catalog_starts_a_search() {
        let (mut app, _commands, events) = app();
        events.send(Event::SignedIn(account())).unwrap();
        app.tick(Instant::now());
        app.handle_text('h');
        assert!(matches!(&app.screen, Screen::Main(main) if main.bar.tab == Tab::Search));
    }

    /// The streams asked for so far, by item: (key, item id).
    fn asked(commands: &mut tokio::sync::mpsc::UnboundedReceiver<Command>) -> (Vec<(u64, String)>, Vec<worker::Phase>) {
        let mut streams = Vec::new();
        let mut reports = Vec::new();
        for command in sent(commands) {
            match command {
                Command::Stream { key, item_id, .. } => streams.push((key, item_id)),
                Command::Report { phase, .. } => reports.push(phase),
                _ => {}
            }
        }
        (streams, reports)
    }

    fn stream_for(id: &str, video: bool) -> Box<kipper_jf::playback::Stream> {
        Box::new(kipper_jf::playback::Stream {
            copyable: true,
            trickplay: None,
            default_subtitle: None,
            fonts: Vec::new(),
            offset_secs: 0.0,
            item_id: id.into(),
            media_source_id: "m".into(),
            play_session_id: "p".into(),
            url: format!("http://x/{id}"),
            method: kipper_jf::playback::PlayMethod::DirectPlay,
            duration_secs: 200.0,
            resume_secs: 0.0,
            subtitles: Vec::new(),
            audio: Vec::new(),
            video,
        })
    }

    #[test]
    fn signing_out_stops_the_music_and_tells_the_server() {
        let (mut app, mut commands, events) = app();
        events.send(Event::SignedIn(account())).unwrap();
        app.tick(Instant::now());
        app.apply(Nav::Play(Card { id: "song".into(), kind: Kind::Song, ..Default::default() }));
        let (streams, _) = asked(&mut commands);
        events.send(Event::Stream { key: streams[0].0, stream: Ok(stream_for("song", false)) }).unwrap();
        app.tick(Instant::now());
        assert!(app.music.playing());
        sent(&mut commands);
        events.send(Event::NeedsServer { last: None }).unwrap();
        app.tick(Instant::now());
        assert!(!app.music.playing(), "no music from the last account");
        assert!(app.state.music.is_none());
    }

    #[test]
    fn a_player_closed_by_signing_out_reports_where_it_stopped() {
        let (mut app, mut commands, events) = app();
        events.send(Event::SignedIn(account())).unwrap();
        app.tick(Instant::now());
        app.apply(Nav::Play(Card { id: "film".into(), kind: Kind::Movie, ..Default::default() }));
        let (streams, _) = asked(&mut commands);
        let key = streams.iter().find(|(_, id)| id == "film").unwrap().0;
        events.send(Event::Stream { key, stream: Ok(stream_for("film", true)) }).unwrap();
        app.tick(Instant::now());
        let (_, reports) = asked(&mut commands);
        assert_eq!(reports, vec![worker::Phase::Start]);
        events.send(Event::NeedsServer { last: None }).unwrap();
        app.tick(Instant::now());
        let (_, reports) = asked(&mut commands);
        assert_eq!(reports, vec![worker::Phase::Stopped], "the player said where it got to as it went");
    }

    #[test]
    fn back_in_a_tab_goes_to_its_tab_in_the_bar_before_home() {
        let (mut app, _commands, events) = app();
        events.send(Event::SignedIn(account())).unwrap();
        app.tick(Instant::now());
        if let Screen::Main(main) = &mut app.screen {
            let mut env = Env { worker: &app.worker, state: &mut app.state };
            main.bar.select(Tab::Music, env.state);
            show_tab(main, Tab::Music, &mut env);
            main.in_bar = false;
        }
        app.handle_key(Key::Back);
        assert!(matches!(&app.screen, Screen::Main(main) if main.bar.tab == Tab::Music && main.in_bar), "up to Music in the bar");
        app.handle_key(Key::Back);
        assert!(matches!(&app.screen, Screen::Main(main) if main.bar.tab == Tab::Home), "then Home");
    }
}

