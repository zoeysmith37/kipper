//! Home: Continue watching, Next up, the libraries, then the newest in each library, as a [`Feed`]. The rows' list is
//! asked for first, then each row as it comes near the one in view.

use kipper_jf::api::RowSpec;

use crate::platform::Key;

use super::feed::{Feed, FeedNav, FeedRow};
use super::theme::row_title;
use super::ui::Ui;
use super::worker::{Command, Event};
use super::{Env, Nav, Page, State};

pub struct HomePage {
    feed: Option<Feed>,
    specs: Vec<RowSpec>,
    /// every row the server has, before the order and the hiding chosen
    all: Vec<RowSpec>,
    requested: bool,
    /// the key of the home asked for last: answers with another (an earlier load) are dropped
    key: u64,
    /// the rows' list couldn't be had: how many times in a row, and when it's asked again
    failures: u32,
    retry_at: Option<std::time::Instant>,
    /// the focus comes down from the bar once the first row arrives
    grab: bool,
    /// changes to what's watched seen: the rows with progress in them reload when it moves
    watched: u64,
}

/// Every row the server's home has (hidden ones too), as Home last loaded them, for Settings: key, title, and
/// whether the title is a key to translate.
static ROWS: std::sync::Mutex<Vec<(String, &'static str, bool)>> = std::sync::Mutex::new(Vec::new());

fn remember(specs: &[RowSpec]) {
    let Ok(mut rows) = ROWS.lock() else { return };
    let known: Vec<(String, &'static str, bool)> = std::mem::take(&mut *rows);
    *rows = specs
        .iter()
        .map(|spec| {
            let key = spec.key();
            // a title already held is used again (they're leaked, to hand out as `&'static str`)
            if let Some(held) = known.iter().find(|(k, ..)| *k == key) {
                return held.clone();
            }
            match row_title(spec) {
                super::i18n::Text::Key(k) => (key, k, true),
                super::i18n::Text::Plain(text) => (key, &*Box::leak(text.into_boxed_str()), false),
            }
        })
        .collect();
}

/// Puts the rows held in the order chosen.
pub fn arrange(order: &[String]) {
    if let Ok(mut rows) = ROWS.lock() {
        rows.sort_by_key(|(key, ..)| order.iter().position(|k| k == key).unwrap_or(usize::MAX));
    }
}

pub fn row_count() -> usize {
    ROWS.lock().map_or(0, |r| r.len())
}

/// The rows' keys, in the order chosen.
pub fn row_keys() -> Vec<String> {
    ROWS.lock().map(|r| r.iter().map(|(key, ..)| key.clone()).collect()).unwrap_or_default()
}

/// A row's name in Settings.
pub fn row_label(index: usize) -> &'static str {
    match ROWS.lock().ok().and_then(|r| r.get(index).cloned()) {
        Some((_, title, true)) => super::i18n::t(title),
        Some((_, title, false)) => title,
        None => "",
    }
}

impl HomePage {
    pub fn new() -> HomePage {
        HomePage { feed: None, specs: Vec::new(), all: Vec::new(), requested: false, key: 0, failures: 0, retry_at: None, grab: true, watched: 0 }
    }

    /// Asks for the rows' list (again), under a new key: whatever was on its way for the last one is dropped.
    fn load(&mut self, worker: &super::worker::Worker) {
        self.requested = true;
        self.retry_at = None;
        self.feed = None;
        self.specs.clear();
        self.key = super::worker::next_key();
        worker.send(Command::LoadHome { key: self.key });
    }
}

impl Page for HomePage {
    fn shown(&mut self, env: &mut Env) {
        if !self.requested {
            self.load(env.worker);
        }
        self.grab = true;
    }

    fn take_focus(&mut self) -> bool {
        let ready = self.feed.as_ref().is_some_and(|feed| feed.rows.first().is_some_and(|row| row.cards.is_some()));
        if self.grab && ready {
            self.grab = false;
            return true;
        }
        false
    }

    fn settings_changed(&mut self, env: &mut Env) {
        // the rows chosen changed: the home is made again in the new order
        let wanted: Vec<String> = env.state.settings.arrange_home(&self.all).iter().map(|s| s.key()).filter(|k| !env.state.settings.row_hidden(k)).collect();
        let have: Vec<String> = self.specs.iter().map(|s| s.key()).collect();
        if !self.all.is_empty() && wanted != have {
            self.load(env.worker);
        }
    }

    fn event(&mut self, event: &Event, env: &mut Env) {
        match event {
            Event::Home { key, specs } if *key == self.key => {
                remember(specs);
                arrange(&env.state.settings.home_order);
                self.all = specs.clone();
                let specs: Vec<RowSpec> =
                    env.state.settings.arrange_home(specs).into_iter().filter(|s| !env.state.settings.row_hidden(&s.key())).collect();
                let specs = &specs;
                self.specs = specs.clone();
                self.failures = 0;
                let rows = specs.iter().map(|spec| FeedRow::new(row_title(spec))).collect();
                self.feed = Some(Feed::new(rows, 170.0));
            }
            Event::HomeFailed(key) if *key == self.key => {
                self.failures += 1;
                self.retry_at = Some(std::time::Instant::now() + super::feed::retry_delay(self.failures));
            }
            Event::Row { key, index, cards } if *key == self.key => {
                if let Some(feed) = self.feed.as_mut() {
                    // an empty Continue watching or Next up is no row at all
                    feed.loaded(*index, cards.clone());
                }
            }
            Event::RowFailed { key, index } if *key == self.key => {
                if let Some(feed) = self.feed.as_mut() {
                    feed.load_failed(*index);
                }
            }
            _ => {}
        }
    }

    fn hover(&mut self, spot: super::pointer::Spot) {
        if let Some(feed) = self.feed.as_mut() {
            feed.hover(spot);
        }
    }

    fn key(&mut self, key: Key, _env: &mut Env) -> Nav {
        self.grab = false;
        let Some(feed) = self.feed.as_mut() else {
            return match key {
                Key::Up => Nav::Bar,
                Key::Back => Nav::Back,
                _ => Nav::Stay,
            };
        };
        match feed.key(key) {
            FeedNav::Stay => Nav::Stay,
            FeedNav::Up => Nav::Bar,
            FeedNav::Below => Nav::Below,
            FeedNav::Back => Nav::Back,
            FeedNav::Open(card) => Nav::Open(card),
        }
    }

    fn draw(&mut self, ui: &mut Ui, state: &State, focused: bool) {
        if self.retry_at.is_some_and(|at| std::time::Instant::now() >= at) {
            self.load(ui.worker);
        }
        // something was marked watched (or played): the rows with progress in them come again
        if state.watched != self.watched {
            self.watched = state.watched;
            for (index, spec) in self.specs.iter().enumerate() {
                if matches!(spec, RowSpec::ContinueWatching | RowSpec::NextUp)
                    && self.feed.as_ref().is_some_and(|f| f.rows.get(index).is_some_and(|r| r.requested))
                {
                    ui.worker.send(Command::LoadRow { key: self.key, index, spec: spec.clone() });
                }
            }
        }
        let key = self.key;
        match self.feed.as_mut() {
            Some(feed) => {
                for index in feed.wanted() {
                    if let Some(spec) = self.specs.get(index) {
                        ui.worker.send(Command::LoadRow { key, index, spec: spec.clone() });
                    }
                }
                feed.drop_empty();
                feed.draw(ui, focused);
            }
            None => {
                let mut feed = Feed::new(Vec::new(), 170.0);
                feed.draw(ui, false);
                for slot in 0..5 {
                    let x = 48.0 + slot as f32 * super::theme::CARD_STEP;
                    ui.skeleton(crate::gfx::Rect::new(48.0, 684.0, 260.0, 28.0), 8.0);
                    ui.skeleton(crate::gfx::Rect::new(x, 740.0, super::theme::CARD_W, super::theme::CARD_H), super::theme::RADIUS);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::{sent, state};
    use crate::app::worker::Worker;
    use kipper_jf::model::Card;

    fn key_of(commands: &[Command]) -> u64 {
        match commands {
            [Command::LoadHome { key }] => *key,
            other => panic!("expected one LoadHome, got {}", other.len()),
        }
    }

    #[test]
    fn rows_from_an_earlier_load_dont_land_in_this_one() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = state();
        let mut page = HomePage::new();
        page.shown(&mut Env { worker: &worker, state: &mut state });
        let first = key_of(&sent(&mut commands));
        page.load(&worker);
        let second = key_of(&sent(&mut commands));
        assert_ne!(first, second);
        let mut env = Env { worker: &worker, state: &mut state };
        page.event(&Event::Home { key: first, specs: vec![RowSpec::NextUp] }, &mut env);
        assert!(page.feed.is_none(), "the old load's rows aren't taken");
        page.event(&Event::Home { key: second, specs: vec![RowSpec::ContinueWatching, RowSpec::NextUp] }, &mut env);
        page.event(&Event::Row { key: first, index: 0, cards: vec![Card::default()] }, &mut env);
        assert!(page.feed.as_ref().unwrap().rows[0].cards.is_none(), "an old row 0 doesn't fill the new row 0");
        page.event(&Event::Row { key: second, index: 0, cards: vec![Card::default()] }, &mut env);
        assert!(page.feed.as_ref().unwrap().rows[0].cards.is_some());
    }

    #[test]
    fn a_home_that_failed_to_load_is_asked_for_again() {
        let (worker, mut commands, _events) = Worker::detached();
        let mut state = state();
        let mut page = HomePage::new();
        page.shown(&mut Env { worker: &worker, state: &mut state });
        let key = key_of(&sent(&mut commands));
        page.event(&Event::HomeFailed(key), &mut Env { worker: &worker, state: &mut state });
        assert!(page.retry_at.is_some());
        page.event(&Event::HomeFailed(key + 999), &mut Env { worker: &worker, state: &mut state });
        assert_eq!(page.failures, 1, "another load's failure isn't this one's");
    }
}
