//! The screens before the catalog: the skeleton while a saved session is checked, then signing in. That's four
//! steps: a server (found on the LAN, typed in, or the demo), who's watching (the server's users), then a password or
//! a Quick Connect code to approve on a phone. The worker does the talking; these screens only draw and send.

use kipper_jf::client::Found;

use crate::gfx::{Color, Font, Icon, Rect};
use crate::platform::Key;

use super::controls::{FIELD_AREA, TextField, TextNav};
use super::i18n::{Text, t, tr};
use super::keyboard::KEY_AREA;
use super::pointer::Spot;
use super::theme::*;
use super::topbar::brand;
use super::ui::{Look, Ui};
use super::worker::{Command, DEMO_ADDRESS, Event, PublicUser, Server, Worker};

pub const AVATAR_PICTURE: u32 = 480;

/// The pointer's areas on these screens.
const ITEM_AREA: u8 = 70;
const USER_AREA: u8 = 71;

/// The skeleton while the session starts; `failed`: why it couldn't (it goes again by itself, or with OK).
pub fn draw_starting(ui: &mut Ui, failed: Option<&str>) {
    brand(ui, 40.0 + 38.0);
    if let Some(message) = failed {
        ui.gfx.text(Font::SemiBold, 34.0, PAD, 200.0, t("Couldn’t reach your server. Press OK to try again."), TEXT, Some(1920.0 - 2.0 * PAD));
        ui.gfx.text(Font::Regular, 24.0, PAD, 260.0, message, MUTED, Some(1920.0 - 2.0 * PAD));
        ui.gfx.text(Font::Regular, 24.0, PAD, 310.0, t("Press Back to choose another server."), DIM, None);
    } else {
        ui.skeleton(Rect::new(PAD, 200.0, 560.0, 110.0), 12.0);
        ui.skeleton(Rect::new(PAD, 340.0, 780.0, 30.0), 8.0);
        ui.skeleton(Rect::new(PAD, 390.0, 700.0, 30.0), 8.0);
    }
    for index in 0..5 {
        ui.skeleton(Rect::new(PAD + index as f32 * CARD_STEP, 740.0, CARD_W, CARD_H), RADIUS);
    }
}

/// Where the sign-in is.
enum Step {
    Server {
        found: Vec<Found>,
        searching: bool,
        address: TextField,
        connecting: bool,
        error: Option<Text>,
        /// found servers, then the field, Connect, the demo
        focus: usize,
    },
    Users {
        server: Server,
        /// the users, then Quick Connect (when on), someone else, another server
        focus: usize,
    },
    Password {
        server: Server,
        /// the user picked, or `None` to type a name
        user: Option<PublicUser>,
        name: TextField,
        password: TextField,
        busy: bool,
        error: Option<Text>,
        /// the name (when typed), the password, Sign in
        focus: usize,
    },
    Code {
        server: Server,
        code: Option<String>,
        error: Option<Text>,
    },
}

pub struct SignIn {
    step: Step,
}

/// What signing in asks of the app.
pub enum SignInNav {
    Stay,
    /// Back from the first step: leave the app (it asks first)
    Quit,
}

impl SignIn {
    /// The server step, the address field holding `last` (the server signed out of), and the LAN being searched.
    pub fn new(last: Option<String>, worker: &Worker) -> SignIn {
        worker.send(Command::Discover);
        let mut address = TextField::new(Text::Key("Server address, e.g. 192.168.1.10:8096"), false, 900.0);
        address.text = last.unwrap_or_default();
        SignIn { step: Step::Server { found: Vec::new(), searching: true, address, connecting: false, error: None, focus: 0 } }
    }

    fn server_items(found: usize) -> usize {
        found + 3
    }

    pub fn event(&mut self, event: &Event, worker: &Worker) {
        match (&mut self.step, event) {
            (Step::Server { found, searching, focus, .. }, Event::Servers(list)) => {
                *found = list.clone();
                *searching = false;
                // the focus starts on the first server found (or, with none, on the field: the same place)
                *focus = 0;
            }
            (Step::Server { connecting, error, .. }, Event::ConnectFailed(message)) => {
                *connecting = false;
                *error = Some(message.clone());
            }
            (Step::Server { .. }, Event::Connected(server)) => {
                // a server with nobody listed goes straight to Quick Connect when it's on (no typing on a remote),
                // or else to typing a name
                if server.users.is_empty() && server.quick_connect {
                    worker.send(Command::QuickConnect);
                    self.step = Step::Code { server: server.clone(), code: None, error: None };
                } else if server.users.is_empty() {
                    self.step = password_step(server.clone(), None);
                } else {
                    self.step = Step::Users { server: server.clone(), focus: 0 };
                }
            }
            (Step::Password { busy, error, .. }, Event::SignInFailed(message)) => {
                *busy = false;
                *error = Some(message.clone());
            }
            (Step::Code { code, error, .. }, Event::Code(new)) => {
                *code = Some(new.clone());
                *error = None;
            }
            (Step::Code { error, code, .. }, Event::CodeFailed(message)) => {
                *code = None;
                *error = Some(message.clone());
            }
            _ => {}
        }
        let _ = worker;
    }

    /// A character from a real keyboard into the field with the focus. Returns whether it was taken.
    /// The field being typed in, for Ctrl+C (never the password).
    pub fn copy_text(&self) -> Option<String> {
        match &self.step {
            Step::Server { address, .. } => Some(address.text.clone()),
            Step::Password { name, user: None, .. } => Some(name.text.clone()),
            _ => None,
        }
    }

    pub fn text(&mut self, c: char) -> bool {
        match &mut self.step {
            Step::Server { address, focus, found, .. } => {
                if c == '\r' || c == '\n' {
                    return false;
                }
                *focus = found.len();
                address.type_char(c)
            }
            Step::Password { name, password, focus, user, .. } => {
                if user.is_none() && *focus == 0 {
                    name.type_char(c)
                } else {
                    *focus = 1;
                    password.type_char(c)
                }
            }
            _ => false,
        }
    }

    pub fn hover(&mut self, spot: Spot) {
        match &mut self.step {
            Step::Server { address, focus, found, .. } => {
                if address.keyboard.is_some() {
                    if spot.area == KEY_AREA {
                        address.hover(spot);
                    }
                    return;
                }
                match spot.area {
                    ITEM_AREA => *focus = spot.index.min(Self::server_items(found.len()) - 1),
                    FIELD_AREA => *focus = found.len(),
                    _ => {}
                }
            }
            Step::Users { focus, .. } if spot.area == USER_AREA => *focus = spot.index,
            Step::Password { name, password, focus, .. } => {
                if let Some(field) = [name, password].into_iter().find(|f| f.keyboard.is_some()) {
                    if spot.area == KEY_AREA {
                        field.hover(spot);
                    }
                    return;
                }
                if matches!(spot.area, FIELD_AREA | ITEM_AREA) {
                    *focus = spot.index;
                }
            }
            _ => {}
        }
    }

    pub fn key(&mut self, key: Key, worker: &Worker) -> SignInNav {
        match &mut self.step {
            Step::Server { found, address, connecting, error, focus, .. } => {
                if address.keyboard.is_some() {
                    if let TextNav::Done = address.key(key) {
                        *focus = found.len() + 1;
                    }
                    return SignInNav::Stay;
                }
                let field = found.len();
                match key {
                    Key::Up => *focus = focus.saturating_sub(1),
                    Key::Down => *focus = (*focus + 1).min(Self::server_items(found.len()) - 1),
                    Key::Left if *focus == field + 2 => *focus = field + 1,
                    Key::Right if *focus == field + 1 => *focus = field + 2,
                    Key::Back => return SignInNav::Quit,
                    Key::Ok if *connecting => {}
                    Key::Ok if *focus < field => {
                        *connecting = true;
                        *error = None;
                        worker.send(Command::Connect(found[*focus].address.clone()));
                    }
                    Key::Ok if *focus == field => {
                        address.key(Key::Ok);
                    }
                    Key::Ok if *focus == field + 1 => {
                        if address.text.trim().is_empty() {
                            *error = Some(Text::Key("Type your server’s address first."));
                        } else {
                            *connecting = true;
                            *error = None;
                            worker.send(Command::Connect(address.text.clone()));
                        }
                    }
                    Key::Ok => {
                        *connecting = true;
                        *error = None;
                        worker.send(Command::Connect(DEMO_ADDRESS.into()));
                    }
                    _ => {}
                }
            }
            Step::Users { server, focus } => {
                let users = server.users.len();
                let extras = if server.quick_connect { 3 } else { 2 };
                let count = users + extras;
                match key {
                    Key::Left => *focus = focus.saturating_sub(1),
                    Key::Right => *focus = (*focus + 1).min(count - 1),
                    Key::Back => self.step_back(worker),
                    Key::Ok => {
                        let at = *focus;
                        let server = server.clone();
                        if at < users {
                            self.step = password_step(server.clone(), Some(server.users[at].clone()));
                        } else if server.quick_connect && at == users {
                            worker.send(Command::QuickConnect);
                            self.step = Step::Code { server, code: None, error: None };
                        } else if at == count - 1 {
                            self.step_back(worker);
                        } else {
                            self.step = password_step(server, None);
                        }
                    }
                    _ => {}
                }
            }
            Step::Password { server, user, name, password, busy, error, focus } => {
                let typing = if name.keyboard.is_some() { Some(&mut *name) } else if password.keyboard.is_some() { Some(&mut *password) } else { None };
                if let Some(field) = typing {
                    if let TextNav::Done = field.key(key) {
                        *focus += 1;
                    }
                    return SignInNav::Stay;
                }
                let first = if user.is_some() { 1 } else { 0 };
                match key {
                    Key::Up => *focus = focus.saturating_sub(1).max(first),
                    Key::Down => *focus = (*focus + 1).min(2),
                    Key::Back => {
                        let server = server.clone();
                        self.step = if server.users.is_empty() { self.server_step(worker) } else { Step::Users { server, focus: 0 } };
                    }
                    Key::Ok if *focus == 0 => {
                        name.key(Key::Ok);
                    }
                    Key::Ok if *focus == 1 => {
                        password.key(Key::Ok);
                    }
                    Key::Ok if !*busy => {
                        let user_name = user.as_ref().map(|u| u.name.clone()).unwrap_or_else(|| name.text.trim().to_string());
                        if user_name.is_empty() {
                            *error = Some(Text::Key("Type your user name first."));
                            *focus = 0;
                        } else {
                            *busy = true;
                            *error = None;
                            worker.send(Command::SignIn { user: user_name, password: password.text.clone() });
                        }
                    }
                    _ => {}
                }
            }
            Step::Code { server, code, error } => match key {
                Key::Back => {
                    worker.send(Command::StopQuickConnect);
                    let server = server.clone();
                    // with nobody listed, Back is the way to a password
                    self.step = if server.users.is_empty() { password_step(server, None) } else { Step::Users { server, focus: 0 } };
                }
                Key::Ok if error.is_some() => {
                    *error = None;
                    *code = None;
                    worker.send(Command::QuickConnect);
                }
                _ => {}
            },
        }
        SignInNav::Stay
    }

    fn server_step(&self, worker: &Worker) -> Step {
        let last = match &self.step {
            Step::Users { server, .. } | Step::Password { server, .. } | Step::Code { server, .. } => {
                Some(server.base.clone()).filter(|base| base != DEMO_ADDRESS)
            }
            Step::Server { .. } => None,
        };
        SignIn::new(last, worker).step
    }

    fn step_back(&mut self, worker: &Worker) {
        self.step = self.server_step(worker);
    }

    pub fn draw(&mut self, ui: &mut Ui) {
        brand(ui, 40.0 + 38.0);
        // a soft glow of the accent from the top, as the fork's profile screen had in orange
        ui.gfx.gradient(Rect::new(0.0, 0.0, 1920.0, 560.0), ACCENT.alpha(0.10), ACCENT.alpha(0.0), true);
        match &mut self.step {
            Step::Server { found, searching, address, connecting, error, focus } => {
                ui.gfx.text(Font::Bold, 64.0, PAD, 190.0, t("Connect to your server"), TEXT, None);
                ui.gfx.text(Font::Regular, 28.0, PAD, 280.0, t("Kipper plays your Jellyfin library. Pick a server on your network, or type its address."), MUTED, Some(1500.0));
                let mut y = 360.0;
                ui.gfx.text(Font::SemiBold, 22.0, PAD, y, t("ON YOUR NETWORK"), DIM, None);
                y += 44.0;
                if *searching {
                    ui.skeleton(Rect::new(PAD, y, 900.0, 72.0), 36.0);
                    y += 88.0;
                } else if found.is_empty() {
                    ui.gfx.text(Font::Regular, 24.0, PAD, y + 4.0, t("No servers answered. Type the address below."), DIM, None);
                    y += 56.0;
                }
                for (index, server) in found.iter().enumerate() {
                    let r = Rect::new(PAD, y, 900.0, 72.0);
                    ui.hit(r, Spot::new(ITEM_AREA, 0, index));
                    let look = *focus == index && address.keyboard.is_none();
                    row_button(ui, r, &server.name, Some(&server.address), Icon::Tv, look);
                    y += 88.0;
                }
                y += 16.0;
                ui.gfx.text(Font::SemiBold, 22.0, PAD, y, t("OR TYPE ITS ADDRESS"), DIM, None);
                y += 44.0;
                let field_focus = *focus == found.len();
                address.draw(ui, PAD, y, field_focus && address.keyboard.is_none(), found.len());
                let connect_x = PAD + 900.0 + 20.0;
                let label = if *connecting { t("Connecting…") } else { t("Connect") };
                let w = ui.pill(connect_x, y, 64.0, label, None, 26.0, Look::new(*focus == found.len() + 1, false));
                ui.hit(Rect::new(connect_x, y, w, 64.0), Spot::new(ITEM_AREA, 0, found.len() + 1));
                let demo_x = connect_x + w + 20.0;
                let w = ui.pill_plain(demo_x, y, 64.0, t("Try the demo library"), Some(Icon::Sparkles), 24.0, Look::new(*focus == found.len() + 2, false));
                ui.hit(Rect::new(demo_x, y, w, 64.0), Spot::new(ITEM_AREA, 0, found.len() + 2));
                if let Some(message) = error {
                    ui.gfx.text(Font::SemiBold, 24.0, PAD, y + 92.0, &message.get(), Color::rgb(0xff8a80), Some(1700.0));
                }
                address.draw_keyboard(ui);
            }
            Step::Users { server, focus } => {
                ui.text_centered(Font::Bold, 56.0, 960.0, 210.0, t("Who’s watching?"), TEXT);
                ui.text_centered(Font::Regular, 26.0, 960.0, 290.0, &tr!("on {}", server.name), MUTED);
                let mut tiles: Vec<(String, Option<String>, Option<Icon>)> =
                    server.users.iter().map(|u| (u.name.clone(), u.avatar.clone(), None)).collect();
                if server.quick_connect {
                    tiles.push((t("Quick Connect").into(), None, Some(Icon::Sparkles)));
                }
                tiles.push((t("Someone else").into(), None, Some(Icon::User)));
                tiles.push((t("Another server").into(), None, Some(Icon::Tv)));
                let size = if tiles.len() > 5 { 200.0 } else { 240.0 };
                let column = size + 72.0;
                let mut x = 960.0 - tiles.len() as f32 * column / 2.0;
                let y = 400.0;
                for (index, (name, avatar, icon)) in tiles.iter().enumerate() {
                    let cx = x + column / 2.0;
                    let mut r = Rect::new(cx - size / 2.0, y, size, size);
                    ui.hit(r, Spot::new(USER_AREA, 0, index));
                    let focused = *focus == index;
                    if focused {
                        r = r.scaled(1.08);
                        ui.gfx.rect(r.inset(-6.0), r.w, TEXT);
                    }
                    match icon {
                        Some(icon) => {
                            ui.gfx.rect(r, r.w / 2.0, SURFACE);
                            ui.gfx.icon_centered(*icon, cx, r.y + r.h / 2.0, size * 0.32, MUTED);
                        }
                        None => {
                            if !ui.picture(avatar.as_deref(), r, r.w / 2.0, 1.0, AVATAR_PICTURE) {
                                ui.gfx.rect(r, r.w / 2.0, ACCENT.alpha(0.28));
                                let initial: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                                ui.text_centered(Font::Bold, size * 0.4, cx, r.y + size * 0.28, &initial, TEXT);
                            }
                        }
                    }
                    let color = if focused { TEXT } else { MUTED };
                    let name_w = ui.gfx.measure(Font::SemiBold, 28.0, name).min(column - 16.0);
                    ui.gfx.text(Font::SemiBold, 28.0, cx - name_w / 2.0, y + size + 40.0, name, color, Some(column - 16.0));
                    x += column;
                }
            }
            Step::Password { server, user, name, password, busy, error, focus } => {
                let who = user.as_ref().map(|u| u.name.clone());
                let title = match &who {
                    Some(name) => tr!("Sign in as {}", name),
                    None => t("Sign in").into(),
                };
                ui.gfx.text(Font::Bold, 64.0, PAD, 190.0, &title, TEXT, None);
                ui.gfx.text(Font::Regular, 26.0, PAD, 280.0, &tr!("on {}", server.name), MUTED, None);
                let mut y = 360.0;
                if user.is_none() {
                    ui.gfx.text(Font::SemiBold, 22.0, PAD, y, t("USER NAME"), DIM, None);
                    name.draw(ui, PAD, y + 40.0, *focus == 0 && name.keyboard.is_none() && password.keyboard.is_none(), 0);
                    y += 140.0;
                }
                ui.gfx.text(Font::SemiBold, 22.0, PAD, y, t("PASSWORD"), DIM, None);
                password.draw(ui, PAD, y + 40.0, *focus == 1 && name.keyboard.is_none() && password.keyboard.is_none(), 1);
                y += 140.0;
                let label = if *busy { t("Signing in…") } else { t("Sign in") };
                let w = ui.pill(PAD, y, 64.0, label, None, 26.0, Look::new(*focus == 2 && name.keyboard.is_none() && password.keyboard.is_none(), false));
                ui.hit(Rect::new(PAD, y, w, 64.0), Spot::new(ITEM_AREA, 0, 2));
                ui.gfx.text(Font::Regular, 22.0, PAD + w + 24.0, y + 20.0, t("Leave the password empty if there isn’t one."), DIM, None);
                if let Some(message) = error {
                    ui.gfx.text(Font::SemiBold, 24.0, PAD, y + 96.0, &message.get(), Color::rgb(0xff8a80), Some(1700.0));
                }
                name.draw_keyboard(ui);
                password.draw_keyboard(ui);
            }
            Step::Code { server, code, error } => {
                ui.gfx.text(Font::Bold, 64.0, PAD, 190.0, t("Quick Connect"), TEXT, None);
                ui.gfx.text(Font::Regular, 30.0, PAD, 300.0, &tr!("1. On your phone or computer, open {} and sign in.", server.name), MUTED, Some(1800.0));
                ui.gfx.text(Font::Regular, 30.0, PAD, 350.0, t("2. Go to your profile, then Quick Connect."), MUTED, None);
                ui.gfx.text(Font::Regular, 30.0, PAD, 400.0, t("3. Enter this code:"), MUTED, None);
                if server.users.is_empty() {
                    ui.gfx.text(Font::Regular, 24.0, PAD, 1000.0, t("Press Back to sign in with a password instead."), MUTED, None);
                }
                if let Some(message) = error {
                    ui.gfx.text(Font::SemiBold, 30.0, PAD, 500.0, &message.get(), TEXT, Some(1800.0));
                    ui.gfx.text(Font::Regular, 24.0, PAD, 560.0, t("Press OK to get a new code, or Back to choose again."), MUTED, None);
                    return;
                }
                match code {
                    Some(code) => {
                        let mut x = PAD;
                        for ch in code.chars().filter(|c| !c.is_whitespace()) {
                            let r = Rect::new(x, 480.0, 96.0, 120.0);
                            ui.gfx.rect(r, 18.0, SURFACE);
                            ui.text_centered(Font::Bold, 64.0, r.x + r.w / 2.0, r.y + 22.0, &ch.to_string(), TEXT);
                            x += 112.0;
                        }
                        ui.gfx.text(Font::Regular, 24.0, PAD, 640.0, t("The screen will move on by itself once you approve it."), MUTED, None);
                    }
                    None => {
                        for index in 0..6 {
                            ui.skeleton(Rect::new(PAD + index as f32 * 112.0, 480.0, 96.0, 120.0), 18.0);
                        }
                    }
                }
            }
        }
    }
}

fn password_step(server: Server, user: Option<PublicUser>) -> Step {
    let focus = if user.is_some() { 1 } else { 0 };
    Step::Password {
        server,
        user,
        name: TextField::new(Text::Key("Your user name"), false, 900.0),
        password: TextField::new(Text::Key("Password"), true, 900.0),
        busy: false,
        error: None,
        focus,
    }
}

/// A wide row to pick (a server found on the LAN): an icon, a name and a line under it.
fn row_button(ui: &mut Ui, r: Rect, title: &str, line: Option<&str>, icon: Icon, focused: bool) {
    let r = if focused { r.scaled(1.02) } else { r };
    let (fill, ink, quiet) = if focused { (TEXT, BG, Color(0.0, 0.0, 0.0, 0.55)) } else { (VEIL, TEXT, MUTED) };
    ui.gfx.rect(r, r.h / 2.0, fill);
    ui.gfx.icon_centered(icon, r.x + 44.0, r.y + r.h / 2.0, 28.0, ink);
    match line {
        Some(line) => {
            ui.gfx.text(Font::SemiBold, 26.0, r.x + 84.0, r.y + 8.0, title, ink, Some(r.w - 120.0));
            ui.gfx.text(Font::Regular, 20.0, r.x + 84.0, r.y + 40.0, line, quiet, Some(r.w - 120.0));
        }
        None => {
            ui.gfx.text(Font::SemiBold, 26.0, r.x + 84.0, r.y + 20.0, title, ink, Some(r.w - 120.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::sent;

    fn server(users: &[&str], quick_connect: bool) -> Server {
        Server {
            base: "http://nas:8096".into(),
            name: "Attic".into(),
            users: users.iter().map(|name| PublicUser { id: name.to_lowercase(), name: name.to_string(), avatar: None }).collect(),
            quick_connect,
            ..Default::default()
        }
    }

    #[test]
    fn picking_a_user_asks_for_their_password_and_signs_in() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut sign_in = SignIn::new(None, &worker);
        assert!(matches!(sent(&mut commands)[..], [Command::Discover]), "the LAN is searched at once");
        sign_in.event(&Event::Connected(server(&["Zoey", "Guest"], true)), &worker);
        sign_in.key(Key::Ok, &worker);
        for c in "hunter2".chars() {
            assert!(sign_in.text(c));
        }
        sign_in.key(Key::Down, &worker);
        sign_in.key(Key::Ok, &worker);
        match &sent(&mut commands)[..] {
            [Command::SignIn { user, password }] => assert_eq!((user.as_str(), password.as_str()), ("Zoey", "hunter2")),
            other => panic!("expected a sign-in, got {} commands", other.len()),
        }
    }

    #[test]
    fn a_server_that_lists_nobody_opens_on_quick_connect_and_back_is_a_password() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut sign_in = SignIn::new(None, &worker);
        sent(&mut commands);
        sign_in.event(&Event::Connected(server(&[], true)), &worker);
        assert!(matches!(sent(&mut commands)[..], [Command::QuickConnect]));
        assert!(matches!(sign_in.step, Step::Code { .. }));
        sign_in.key(Key::Back, &worker);
        assert!(matches!(sign_in.step, Step::Password { .. }));
        let mut sign_in = SignIn::new(None, &worker);
        sign_in.event(&Event::Connected(server(&[], false)), &worker);
        assert!(matches!(sign_in.step, Step::Password { .. }), "without Quick Connect, straight to a name");
    }

    #[test]
    fn quick_connect_is_offered_only_when_the_server_has_it_on() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut sign_in = SignIn::new(None, &worker);
        sent(&mut commands);
        sign_in.event(&Event::Connected(server(&["Zoey"], true)), &worker);
        sign_in.key(Key::Right, &worker);
        sign_in.key(Key::Ok, &worker);
        assert!(matches!(sent(&mut commands)[..], [Command::QuickConnect]));
        sign_in.key(Key::Back, &worker);
        assert!(matches!(sent(&mut commands)[..], [Command::StopQuickConnect]), "leaving the code stops the polling");
        let mut sign_in = SignIn::new(None, &worker);
        sign_in.event(&Event::Connected(server(&["Zoey"], false)), &worker);
        sent(&mut commands);
        sign_in.key(Key::Right, &worker);
        sign_in.key(Key::Ok, &worker);
        assert!(sent(&mut commands).is_empty(), "the tile after the users is Someone else, which only asks for a name");
    }

    #[test]
    fn typing_an_address_then_connect_connects_there() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut sign_in = SignIn::new(None, &worker);
        sign_in.event(&Event::Servers(Vec::new()), &worker);
        sent(&mut commands);
        for c in "nas.local".chars() {
            sign_in.text(c);
        }
        sign_in.key(Key::Down, &worker);
        sign_in.key(Key::Ok, &worker);
        assert!(matches!(&sent(&mut commands)[..], [Command::Connect(address)] if address == "nas.local"));
    }
}
