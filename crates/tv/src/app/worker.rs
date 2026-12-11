//! Everything that waits on the network runs here, on a Tokio runtime in its own thread: finding servers, signing
//! in, the session on disk, the catalog and pictures. The UI thread sends [`Command`]s and picks up [`Event`]s once
//! a frame, so a slow request never holds a frame (Speed first: nothing heavy on the UI thread).

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use anyhow::{Context, Result};
use kipper_jf::api::{Backend, Browse, Page, RowSpec};
use kipper_jf::client::{self, Found, Unauthorized};
use kipper_jf::model::{Album, Card, Show};
use kipper_jf::{Client, Device, Session};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Semaphore, mpsc};

use crate::gfx::PixelFormat;

use super::i18n::{Text, tr};

/// The picture cache on disk is trimmed to this at launch, least recently used first.
const IMAGE_CACHE_BYTES: u64 = 300 * 1024 * 1024;
/// How often a Quick Connect code is checked, and for how long.
const QUICK_CONNECT_EVERY: Duration = Duration::from_secs(5);
const QUICK_CONNECT_FOR: Duration = Duration::from_secs(10 * 60);
/// The address that means the built-in demo library.
pub const DEMO_ADDRESS: &str = "demo";

/// Which playback report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Start,
    Progress,
    Stopped,
}

/// The signed-in user and their server, as the screens show them.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // the whole record, for the account screens and logs
pub struct Account {
    pub server_name: String,
    pub base: String,
    pub user_id: String,
    pub user_name: String,
    pub avatar: Option<String>,
    pub demo: bool,
}

/// A user the sign-in screen lists.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // the whole record, for the account screens and logs
pub struct PublicUser {
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
}

/// A server reached, and who can sign in there.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // the whole record, for the account screens and logs
pub struct Server {
    pub base: String,
    pub name: String,
    pub version: String,
    pub users: Vec<PublicUser>,
    pub quick_connect: bool,
}

#[derive(Debug)]
pub enum Command {
    /// how to play an item (with this audio track, else the default)
    Stream { key: u64, item_id: String, options: kipper_jf::playback::StreamOptions },
    /// songs like this one (a song, album or artist), to play
    InstantMix(String),
    /// the user's music playlists
    Playlists { key: u64 },
    AddToPlaylist { playlist_id: String, name: String, item_id: String },
    /// every song of an artist, album by album (or shuffled), to play
    PlayArtist { id: String, shuffle: bool },
    /// a song's lyrics
    Lyrics { key: u64, item_id: String },
    /// the server scans its libraries
    RefreshLibraries,
    /// the user's playback preferences on the server
    GetPrefs { key: u64 },
    SetPrefs(kipper_jf::playback::Prefs),
    /// the genres among `types` in a library (or all)
    Genres { key: u64, types: String, parent: Option<String> },
    /// an item's intro, credits and so on
    Segments { key: u64, item_id: String },
    /// the episode after this one
    NextEpisode { key: u64, series_id: String, item_id: String },
    /// a subtitle file, read into cues
    /// with the fonts to fetch for libass (name, URL)
    Subtitle { key: u64, url: String, format: String, fonts: Vec<(String, String)> },
    /// where playback is, for the server: `start`, progress, or `stopped`
    Report { stream: Box<kipper_jf::playback::Stream>, position: f64, paused: bool, phase: Phase },
    /// the saved session, if there's one (else the server screen)
    Start,
    /// servers on the LAN
    Discover,
    /// a server by its address (or [`DEMO_ADDRESS`])
    Connect(String),
    SignIn { user: String, password: String },
    QuickConnect,
    /// the Quick Connect code on screen was left
    StopQuickConnect,
    SignOut,
    /// the home's rows; `key` (from [`next_key`]) comes back with the answers, so a page only takes its own
    LoadHome { key: u64 },
    LoadRow { key: u64, index: usize, spec: RowSpec },
    /// a page of a grid; `key` comes back with it so a screen only takes its own answers
    Grid { key: u64, query: Query, start: usize, count: usize },
    Libraries { key: u64 },
    /// a series' or film's page
    Show(String),
    Episodes { series_id: String, season_id: String },
    Album(String),
    SetFavourite(String, bool),
    SetPlayed(String, bool),
    /// a picture, decoded to at most this width; `soon` when it's on screen (else it's for later)
    Image { url: String, width: u32, soon: bool },
    /// pictures to have on disk, most wanted first, in place of what was asked before: two at a time
    Download(Vec<String>),
}

/// What a grid shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Query {
    Browse(Browse),
    Similar(String),
}

pub enum Event {
    Stream { key: u64, stream: std::result::Result<Box<kipper_jf::playback::Stream>, Text> },
    Segments { key: u64, segments: Vec<kipper_jf::playback::Segment> },
    Genres { key: u64, names: Vec<String> },
    Prefs { key: u64, prefs: kipper_jf::playback::Prefs },
    /// an Instant Mix to play
    InstantMix(Vec<Card>),
    Playlists { key: u64, cards: Vec<Card> },
    Lyrics { key: u64, lines: Vec<(Option<f64>, String)> },
    NextEpisode { key: u64, card: Option<Box<Card>>, previous: Option<Box<Card>> },
    /// the cues (for drawing plainly), the file itself and its fonts (for libass)
    Subtitle { key: u64, track: Option<kipper_jf::subtitles::Track>, raw: Option<std::sync::Arc<Vec<u8>>>, fonts: std::sync::Arc<Vec<(String, Vec<u8>)>> },
    /// no session: the server screen (with the last server's address, if there was one)
    NeedsServer { last: Option<String> },
    /// the saved session couldn't be checked (no network, server down): it's kept, and starting goes again
    StartFailed(Text),
    Servers(Vec<Found>),
    Connected(Server),
    ConnectFailed(Text),
    SignedIn(Account),
    SignInFailed(Text),
    /// a Quick Connect code to show
    Code(String),
    CodeFailed(Text),
    Home { key: u64, specs: Vec<RowSpec> },
    HomeFailed(u64),
    Row { key: u64, index: usize, cards: Vec<Card> },
    RowFailed { key: u64, index: usize },
    Grid { key: u64, start: usize, page: Page },
    GridFailed(u64),
    Libraries { key: u64, cards: Vec<Card> },
    Show(Show),
    ShowFailed(String),
    Episodes(String, Vec<Card>),
    /// a season's list couldn't be had: asking again is up to the page
    EpisodesFailed(String),
    Album(Album),
    AlbumFailed(String),
    Favourite(String, bool),
    Played(String, bool),
    Image { url: String, width: u32, height: u32, format: PixelFormat, pixels: Vec<u8> },
    ImageFailed(String),
    Error(Text),
    /// a toast that isn't an error
    Info(Text),
}

pub struct Worker {
    commands: mpsc::UnboundedSender<Command>,
    pub events: Receiver<Event>,
}

/// The session on disk (`session.json`): the server and the user's token.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Saved {
    base: String,
    server_name: String,
    user_id: String,
    user_name: String,
    token: String,
    #[serde(default)]
    demo: bool,
}

/// The worker's side of the news channel: each send also wakes the UI's loop, which may be resting.
struct EventSender(Sender<Event>);

impl EventSender {
    fn send(&self, event: Event) -> Result<(), std::sync::mpsc::SendError<Event>> {
        let sent = self.0.send(event);
        crate::platform::wake();
        sent
    }
}

struct Shared {
    dir: PathBuf,
    device: Device,
    /// where answers come from once signed in
    backend: Mutex<Option<Backend>>,
    /// the server being signed in to
    server: Mutex<Option<Client>>,
    http: reqwest::Client,
    events: EventSender,
    /// pictures on screen decoded at once (decoding is CPU work on a 4-core TV; the UI keeps a core)
    decoding: Semaphore,
    /// pictures asked ahead of time get one core of their own, so they never hold up what's on screen
    background: Semaphore,
    /// backdrops on screen: one at a time, beside the posters' lanes
    wide: Semaphore,
    /// the last [`Command::Download`]: an earlier one stops when it sees it changed
    downloads: AtomicU64,
    /// bumped when a Quick Connect code is asked for or left: an older poll stops
    quick_connect: AtomicU64,
}

/// Keys for requests whose answers have to be told from older ones of the same kind.
pub fn next_key() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1 << 50);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Worker {
    pub fn start(dir: PathBuf) -> Worker {
        let (commands, mut receiver) = mpsc::unbounded_channel::<Command>();
        let (events, events_rx) = channel();
        std::thread::Builder::new()
            .name("kipper-worker".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                runtime.block_on(async move {
                    let device = device(&dir);
                    let shared = Arc::new(Shared {
                        dir,
                        device,
                        backend: Mutex::new(None),
                        server: Mutex::new(None),
                        http: reqwest::Client::builder()
                            .connect_timeout(Duration::from_secs(5))
                            .timeout(Duration::from_secs(30))
                            .build()
                            .expect("http client"),
                        events: EventSender(events),
                        decoding: Semaphore::new(3),
                        background: Semaphore::new(1),
                        wide: Semaphore::new(1),
                        downloads: AtomicU64::new(0),
                        quick_connect: AtomicU64::new(0),
                    });
                    let images = shared.dir.join("images");
                    tokio::task::spawn_blocking(move || trim_images(&images));
                    // what changes things on the server goes one at a time, in the order asked (a stop after its
                    // start, the last of two quick toggles last); everything else runs side by side
                    let ordered = {
                        let shared = shared.clone();
                        in_order(move |command| {
                            let shared = shared.clone();
                            async move { run(&shared, command).await }
                        })
                    };
                    while let Some(command) = receiver.recv().await {
                        if is_ordered(&command) {
                            let _ = ordered.send(command);
                        } else {
                            let shared = shared.clone();
                            tokio::spawn(async move { run(&shared, command).await });
                        }
                    }
                });
            })
            .expect("worker thread");
        Worker { commands, events: events_rx }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// A worker with nothing behind it, for tests: what's sent to it comes out of the receiver, and events go in
    /// through the sender.
    #[cfg(test)]
    pub fn detached() -> (Worker, mpsc::UnboundedReceiver<Command>, Sender<Event>) {
        let (commands, receiver) = mpsc::unbounded_channel();
        let (events, events_rx) = channel();
        (Worker { commands, events: events_rx }, receiver, events)
    }
}

/// This device's identity: an id made once and kept (`device-id`), the platform as its name.
fn device(dir: &std::path::Path) -> Device {
    let path = dir.join("device-id");
    let id = std::fs::read_to_string(&path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| {
        let id = format!("kipper-{}", uuid::Uuid::new_v4());
        let _ = std::fs::write(&path, &id);
        id
    });
    let name = if cfg!(webos) { "LG webOS TV".to_string() } else { format!("Kipper on {}", std::env::consts::OS) };
    Device { id, name, version: env!("CARGO_PKG_VERSION").into() }
}

/// An error for a toast: its first line. One of ours ([`Text`]) shows in the interface's language.
fn short_error(error: &anyhow::Error) -> Text {
    if let Some(text) = error.downcast_ref::<Text>() {
        return text.clone();
    }
    let text = format!("{error}");
    let text: String = text.lines().next().unwrap_or("").chars().take(140).collect();
    if text.is_empty() { Text::Key("Something went wrong") } else { Text::Plain(text) }
}

async fn backend(shared: &Shared) -> Result<Backend> {
    shared.backend.lock().await.clone().context("not signed in")
}

fn session_path(shared: &Shared) -> PathBuf {
    shared.dir.join("session.json")
}

async fn save_session(shared: &Shared, saved: &Saved) {
    if let Ok(json) = serde_json::to_vec_pretty(saved) {
        let path = session_path(shared);
        let tmp = path.with_extension("json.tmp");
        if tokio::fs::write(&tmp, json).await.is_ok() {
            let _ = tokio::fs::rename(tmp, path).await;
        }
    }
}

/// Drops the session (signed out, or the server refused the token) and goes back to the server screen.
async fn forget_session(shared: &Shared) {
    let last = tokio::fs::read(session_path(shared))
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
        .filter(|saved| !saved.demo)
        .map(|saved| saved.base);
    let _ = tokio::fs::remove_file(session_path(shared)).await;
    *shared.backend.lock().await = None;
    let _ = shared.events.send(Event::NeedsServer { last });
}

fn account_of(saved: &Saved, client: Option<&Client>, avatar_tag: Option<&str>) -> Account {
    Account {
        server_name: saved.server_name.clone(),
        base: saved.base.clone(),
        user_id: saved.user_id.clone(),
        user_name: saved.user_name.clone(),
        avatar: client.zip(avatar_tag).map(|(client, tag)| client.user_image_url(&saved.user_id, tag, 160)),
        demo: saved.demo,
    }
}

/// Signed in: the session is kept, the backend set, and the screens move on.
async fn signed_in(shared: &Shared, saved: Saved, client: Option<Client>, avatar_tag: Option<String>) {
    save_session(shared, &saved).await;
    let account = account_of(&saved, client.as_ref(), avatar_tag.as_deref());
    *shared.backend.lock().await = Some(match client {
        Some(client) => {
            // the dashboard lists this device properly; nothing waits on it
            let reporter = client.clone();
            tokio::spawn(async move {
                if let Err(error) = reporter.report_capabilities().await {
                    eprintln!("kipper: capabilities: {error:#}");
                }
            });
            Backend::Server(client)
        }
        None => Backend::Demo,
    });
    let _ = shared.events.send(Event::SignedIn(account));
}

fn demo_saved() -> Saved {
    Saved { base: DEMO_ADDRESS.into(), server_name: "Kipper demo".into(), user_id: "u-zoey".into(), user_name: "Zoey".into(), token: String::new(), demo: true }
}

/// Commands that write to the server, or end the session: run one at a time, in the order asked.
fn is_ordered(command: &Command) -> bool {
    matches!(
        command,
        Command::Report { .. }
            | Command::SetFavourite(..)
            | Command::SetPlayed(..)
            | Command::AddToPlaylist { .. }
            | Command::SetPrefs(..)
            | Command::SignOut
    )
}

/// A lane that runs what's sent to it one at a time, in order, each to the end before the next starts.
fn in_order<T, F, Fut>(handler: F) -> mpsc::UnboundedSender<T>
where
    T: Send + 'static,
    F: Fn(T) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send,
{
    let (sender, mut receiver) = mpsc::unbounded_channel::<T>();
    tokio::spawn(async move {
        while let Some(item) = receiver.recv().await {
            handler(item).await;
        }
    });
    sender
}

/// Runs a command, logging how it went; a revoked token goes back to signing in.
async fn run(shared: &Arc<Shared>, command: Command) {
    let asked = crate::debug::debug().then(|| (format!("{command:?}").chars().take(160).collect::<String>(), std::time::Instant::now()));
    let result = handle(shared, command).await;
    if let Some((what, at)) = asked {
        let outcome = result.as_ref().map_or_else(|error| format!("failed: {error:#}"), |_| "done".into());
        crate::debug_log!("worker: {what} {outcome} in {:?}", at.elapsed());
    }
    if let Err(error) = result {
        eprintln!("kipper: {error:#}");
        if error.downcast_ref::<Unauthorized>().is_some() {
            forget_session(shared).await;
        } else {
            let _ = shared.events.send(Event::Error(short_error(&error)));
        }
    }
}

async fn handle(shared: &Arc<Shared>, command: Command) -> Result<()> {
    match command {
        Command::Start => {
            if std::env::var("KIPPER_DEMO").is_ok_and(|v| v != "0") {
                signed_in(shared, demo_saved(), None, None).await;
                return Ok(());
            }
            let saved: Option<Saved> =
                tokio::fs::read(session_path(shared)).await.ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
            let Some(saved) = saved else {
                let _ = shared.events.send(Event::NeedsServer { last: None });
                return Ok(());
            };
            if saved.demo {
                signed_in(shared, saved, None, None).await;
                return Ok(());
            }
            let client = Client::new(&saved.base, shared.device.clone())?.with_session(Session {
                user_id: saved.user_id.clone(),
                user_name: saved.user_name.clone(),
                token: saved.token.clone(),
            });
            match client.me().await {
                Ok(me) => signed_in(shared, saved, Some(client), me.primary_image_tag).await,
                Err(error) if error.downcast_ref::<Unauthorized>().is_some() => forget_session(shared).await,
                Err(error) => {
                    // the session is kept: the start screen says so and goes again
                    let _ = shared.events.send(Event::StartFailed(short_error(&error)));
                    return Err(error);
                }
            }
        }
        Command::Discover => {
            let found = client::discover(Duration::from_millis(1500)).await.unwrap_or_else(|error| {
                eprintln!("kipper: discovery: {error:#}");
                Vec::new()
            });
            let _ = shared.events.send(Event::Servers(found));
        }
        Command::Connect(address) => {
            if address.trim().eq_ignore_ascii_case(DEMO_ADDRESS) {
                *shared.server.lock().await = None;
                let users = kipper_jf::demo::users().into_iter().map(|(id, name)| PublicUser { id, name, avatar: None }).collect();
                let server = Server { base: DEMO_ADDRESS.into(), name: "Kipper demo".into(), version: "demo".into(), users, quick_connect: true };
                let _ = shared.events.send(Event::Connected(server));
                return Ok(());
            }
            match connect(shared, &address).await {
                Ok(server) => {
                    let _ = shared.events.send(Event::Connected(server));
                }
                Err(error) => {
                    let _ = shared.events.send(Event::ConnectFailed(short_error(&error)));
                    return Err(error);
                }
            }
        }
        Command::SignIn { user, password } => {
            let client = shared.server.lock().await.clone();
            let Some(client) = client else {
                // the demo takes any name and password
                let mut saved = demo_saved();
                saved.user_name = if user.is_empty() { "Zoey".into() } else { user };
                signed_in(shared, saved, None, None).await;
                return Ok(());
            };
            match client.authenticate_by_name(&user, &password).await {
                Ok(session) => {
                    let info = client.public_info().await.unwrap_or_default();
                    let client = client.with_session(session.clone());
                    let avatar = client.me().await.ok().and_then(|me| me.primary_image_tag);
                    let saved = Saved {
                        base: client.base.clone(),
                        server_name: info.server_name,
                        user_id: session.user_id,
                        user_name: session.user_name,
                        token: session.token,
                        demo: false,
                    };
                    signed_in(shared, saved, Some(client), avatar).await;
                }
                Err(error) => {
                    let message = if error.downcast_ref::<Unauthorized>().is_some() {
                        Text::Key("That name and password didn’t work.")
                    } else {
                        short_error(&error)
                    };
                    let _ = shared.events.send(Event::SignInFailed(message));
                }
            }
        }
        Command::QuickConnect => {
            let generation = shared.quick_connect.fetch_add(1, Ordering::SeqCst) + 1;
            if let Err(error) = quick_connect(shared, generation).await {
                let _ = shared.events.send(Event::CodeFailed(short_error(&error)));
                return Err(error);
            }
        }
        Command::StopQuickConnect => {
            shared.quick_connect.fetch_add(1, Ordering::SeqCst);
        }
        Command::SignOut => forget_session(shared).await,
        Command::LoadHome { key } => match backend(shared).await?.home().await {
            Ok(specs) => {
                let _ = shared.events.send(Event::Home { key, specs });
            }
            Err(error) => {
                let _ = shared.events.send(Event::HomeFailed(key));
                return Err(error);
            }
        },
        Command::LoadRow { key, index, spec } => {
            let started = std::time::Instant::now();
            match backend(shared).await?.row(&spec).await {
                Ok(cards) => {
                    crate::debug_log!("kipper: row {index} in {:.2} s", started.elapsed().as_secs_f32());
                    let _ = shared.events.send(Event::Row { key, index, cards });
                }
                Err(error) => {
                    let _ = shared.events.send(Event::RowFailed { key, index });
                    return Err(error);
                }
            }
        }
        Command::Grid { key, query, start, count } => {
            let backend = backend(shared).await?;
            let result = match &query {
                Query::Browse(browse) => backend.grid(browse, start, count).await,
                Query::Similar(id) => backend.similar(id).await.map(|cards| Page { total: cards.len(), cards }),
            };
            match result {
                Ok(page) => {
                    let _ = shared.events.send(Event::Grid { key, start, page });
                }
                Err(error) => {
                    let _ = shared.events.send(Event::GridFailed(key));
                    return Err(error);
                }
            }
        }
        Command::Libraries { key } => {
            let cards = backend(shared).await?.libraries().await?;
            let _ = shared.events.send(Event::Libraries { key, cards });
        }
        Command::Show(id) => match backend(shared).await?.show(&id).await {
            Ok(show) => {
                let _ = shared.events.send(Event::Show(show));
            }
            Err(error) => {
                let _ = shared.events.send(Event::ShowFailed(id));
                return Err(error);
            }
        },
        Command::Episodes { series_id, season_id } => match backend(shared).await?.episodes(&series_id, &season_id).await {
            Ok(cards) => {
                let _ = shared.events.send(Event::Episodes(season_id, cards));
            }
            Err(error) => {
                let _ = shared.events.send(Event::EpisodesFailed(season_id));
                return Err(error);
            }
        },
        Command::Album(id) => match backend(shared).await?.album(&id).await {
            Ok(album) => {
                let _ = shared.events.send(Event::Album(album));
            }
            Err(error) => {
                let _ = shared.events.send(Event::AlbumFailed(id));
                return Err(error);
            }
        },
        Command::SetFavourite(id, on) => {
            let result = backend(shared).await?.set_favourite(&id, on).await;
            // the page changed it already; on failure it goes back
            let _ = shared.events.send(Event::Favourite(id, if result.is_ok() { on } else { !on }));
            result?;
        }
        Command::PlayArtist { id, shuffle } => {
            let cards = match backend(shared).await? {
                Backend::Server(client) => {
                    let query = kipper_jf::client::ItemQuery {
                        include_item_types: Some("Audio".into()),
                        artist_ids: Some(id),
                        recursive: true,
                        sort_by: Some(if shuffle { "Random" } else { "PremiereDate,Album,ParentIndexNumber,IndexNumber" }.into()),
                        limit: Some(500),
                        ..Default::default()
                    };
                    Card::from_items(&client.items(&query).await?.items, &client.base)
                }
                Backend::Demo => Vec::new(),
            };
            if cards.is_empty() {
                let _ = shared.events.send(Event::Info(Text::Key("Nothing to mix from here.")));
            } else {
                let _ = shared.events.send(Event::InstantMix(cards));
            }
        }
        Command::Playlists { key } => {
            let cards = match backend(shared).await? {
                Backend::Server(client) => Card::from_items(&client.playlists().await?, &client.base),
                Backend::Demo => Vec::new(),
            };
            let _ = shared.events.send(Event::Playlists { key, cards });
        }
        Command::AddToPlaylist { playlist_id, name, item_id } => {
            if let Backend::Server(client) = backend(shared).await? {
                client.add_to_playlist(&playlist_id, &item_id).await?;
                let _ = shared.events.send(Event::Info(Text::Plain(super::i18n::tr!("Added to {}", name))));
            }
        }
        Command::InstantMix(id) => {
            let cards = match backend(shared).await? {
                Backend::Server(client) => Card::from_items(&client.instant_mix(&id).await?, &client.base),
                Backend::Demo => Vec::new(),
            };
            if cards.is_empty() {
                let _ = shared.events.send(Event::Info(Text::Key("Nothing to mix from here.")));
            } else {
                let _ = shared.events.send(Event::InstantMix(cards));
            }
        }
        Command::Lyrics { key, item_id } => {
            let lines = match backend(shared).await? {
                Backend::Server(client) => client.lyrics(&item_id).await,
                Backend::Demo => Vec::new(),
            };
            let _ = shared.events.send(Event::Lyrics { key, lines });
        }
        Command::RefreshLibraries => {
            let message = match backend(shared).await? {
                Backend::Server(client) => match client.refresh_libraries().await {
                    Ok(()) => Text::Key("Your server is scanning its libraries."),
                    Err(error) if format!("{error:#}").contains("403") => Text::Key("Only an administrator can refresh libraries."),
                    Err(error) => short_error(&error),
                },
                Backend::Demo => Text::Key("The demo library has nothing to scan."),
            };
            let _ = shared.events.send(Event::Info(message));
        }
        Command::GetPrefs { key } => {
            if let Backend::Server(client) = backend(shared).await? {
                let prefs = client.prefs().await?;
                let _ = shared.events.send(Event::Prefs { key, prefs });
            }
        }
        Command::SetPrefs(prefs) => {
            if let Backend::Server(client) = backend(shared).await?
                && let Err(error) = client.set_prefs(&prefs).await
            {
                let _ = shared.events.send(Event::Info(short_error(&error)));
            }
        }
        Command::Genres { key, types, parent } => {
            let names = backend(shared).await?.genres(&types, parent.as_deref()).await.unwrap_or_default();
            let _ = shared.events.send(Event::Genres { key, names });
        }
        Command::Segments { key, item_id } => {
            let segments = match backend(shared).await? {
                Backend::Server(client) => client.segments(&item_id).await,
                Backend::Demo => Vec::new(),
            };
            let _ = shared.events.send(Event::Segments { key, segments });
        }
        Command::NextEpisode { key, series_id, item_id } => {
            let (card, previous) = match backend(shared).await? {
                Backend::Server(client) => {
                    let (next, previous) = tokio::join!(client.next_episode(&series_id, &item_id), client.previous_episode(&series_id, &item_id));
                    let card = |found: Result<Option<kipper_jf::dto::Item>>| {
                        found.ok().flatten().and_then(|item| Card::from_item(&item, &client.base)).map(Box::new)
                    };
                    (card(next), card(previous))
                }
                Backend::Demo => (None, None),
            };
            let _ = shared.events.send(Event::NextEpisode { key, card, previous });
        }
        Command::Stream { key, item_id, options } => {
            let profile = if cfg!(webos) { kipper_jf::playback::Profile::LgTv } else { kipper_jf::playback::Profile::Desktop };
            let stream = match backend(shared).await? {
                Backend::Server(client) => client.stream(&item_id, profile, options).await.map(Box::new).map_err(|e| short_error(&e)),
                // for trying the players out: a local file stands in for every demo item
                Backend::Demo => match std::env::var("KIPPER_DEMO_AUDIO") {
                    Ok(path) => Ok(Box::new(kipper_jf::playback::Stream {
                        copyable: true,
                        trickplay: None,
                        default_subtitle: None,
                        fonts: Vec::new(),
                        offset_secs: 0.0,
                        item_id: item_id.clone(),
                        media_source_id: item_id.clone(),
                        play_session_id: String::new(),
                        url: path,
                        method: kipper_jf::playback::PlayMethod::DirectPlay,
                        duration_secs: 240.0,
                        resume_secs: 0.0,
                        // and a local subtitle file, to try the subtitle drawing (KIPPER_DEMO_SUBS)
                        subtitles: std::env::var("KIPPER_DEMO_SUBS")
                            .map(|path| {
                                vec![kipper_jf::playback::SubtitleTrack {
                                    index: 0,
                                    title: "Demo".into(),
                                    format: "ass".into(),
                                    default: true,
                                    forced: false,
                                    url: Some(format!("file:{path}")),
                                }]
                            })
                            .unwrap_or_default(),
                        audio: Vec::new(),
                        video: false,
                    })),
                    Err(_) => Err(Text::Key("The demo library has nothing to play.")),
                },
            };
            let _ = shared.events.send(Event::Stream { key, stream });
        }
        Command::Subtitle { key, url, format, fonts } => {
            let (mut track, mut raw, mut loaded) = (None, None, Vec::new());
            if let Some(path) = url.strip_prefix("file:").map(|p| p.split('?').next().unwrap_or(p).trim_end_matches("/Stream.ass").to_string()) {
                // the demo's local file
                if let Ok(data) = std::fs::read(&path) {
                    track = kipper_jf::subtitles::parse(&data, &format).ok();
                    raw = Some(std::sync::Arc::new(data));
                }
            } else if let Backend::Server(client) = backend(shared).await? {
                if let Ok(data) = client.fetch(&url).await {
                    track = kipper_jf::subtitles::parse(&data, &format).ok();
                    raw = Some(std::sync::Arc::new(data));
                }
                // the file's own fonts, for libass to draw it as written
                if raw.is_some() && kipper_player::ass::available() {
                    for (name, url) in fonts {
                        if let Ok(data) = client.fetch(&url).await {
                            loaded.push((name, data));
                        }
                    }
                }
            }
            let _ = shared.events.send(Event::Subtitle { key, track, raw, fonts: std::sync::Arc::new(loaded) });
        }
        Command::Report { stream, position, paused, phase } => {
            if let Backend::Server(client) = backend(shared).await? {
                match phase {
                    Phase::Start => client.report_start(&stream, position).await?,
                    Phase::Progress => client.report_progress(&stream, position, paused).await?,
                    Phase::Stopped => client.report_stopped(&stream, position).await?,
                }
            }
        }
        Command::SetPlayed(id, on) => {
            let result = backend(shared).await?.set_played(&id, on).await;
            let _ = shared.events.send(Event::Played(id, if result.is_ok() { on } else { !on }));
            result?;
            let _ = shared.events.send(Event::Info(if on { Text::Key("Marked as watched") } else { Text::Key("Marked as unwatched") }));
        }
        Command::Download(urls) => {
            let generation = shared.downloads.fetch_add(1, Ordering::SeqCst) + 1;
            let queue = Arc::new(std::sync::Mutex::new(VecDeque::from(urls)));
            let runners: Vec<_> = (0..2)
                .map(|_| {
                    let (shared, queue) = (shared.clone(), queue.clone());
                    tokio::spawn(async move {
                        while shared.downloads.load(Ordering::SeqCst) == generation {
                            let Some(url) = queue.lock().unwrap().pop_front() else { break };
                            if url.starts_with("demo:") {
                                continue;
                            }
                            if let Err(error) = picture_bytes(&shared, &url).await {
                                eprintln!("kipper: download {url}: {error:#}");
                            }
                        }
                    })
                })
                .collect();
            for runner in runners {
                let _ = runner.await;
            }
        }
        Command::Image { url, width, soon } => match picture(shared, &url, width, soon).await {
            Ok((w, h, format, pixels)) => {
                let _ = shared.events.send(Event::Image { url, width: w, height: h, format, pixels });
            }
            Err(error) => {
                eprintln!("kipper: picture {url}: {error:#}");
                let _ = shared.events.send(Event::ImageFailed(url));
            }
        },
    }
    Ok(())
}

/// Reaches a server by its address (as typed: tried on 8096 too when no port was given) and learns who can sign in.
async fn connect(shared: &Shared, address: &str) -> Result<Server> {
    let candidates = client::candidate_addresses(address);
    for candidate in &candidates {
        let client = Client::new(candidate, shared.device.clone())?;
        // a host that drops packets mustn't hold up the next address for long
        match tokio::time::timeout(Duration::from_secs(4), client.public_info()).await {
            Ok(Ok(info)) => {
                let (users, quick_connect) = tokio::join!(client.public_users(), client.quick_connect_enabled());
                let users = users
                    .unwrap_or_default()
                    .into_iter()
                    .map(|user| PublicUser {
                        avatar: user.primary_image_tag.as_deref().map(|tag| client.user_image_url(&user.id, tag, 480)),
                        id: user.id,
                        name: user.name,
                    })
                    .collect();
                let server = Server {
                    base: client.base.clone(),
                    name: info.server_name,
                    version: info.version,
                    users,
                    quick_connect: quick_connect.unwrap_or(false),
                };
                *shared.server.lock().await = Some(client);
                return Ok(server);
            }
            Ok(Err(error)) => crate::debug_log!("{candidate}: {error:#}"),
            Err(_) => crate::debug_log!("{candidate}: no answer"),
        }
    }
    let tried: Vec<&str> = candidates.iter().map(|c| c.trim_start_matches("http://")).collect();
    Err(anyhow::anyhow!(Text::Plain(tr!("Couldn’t find Jellyfin at {}. Check the address and port.", tried.join(", ")))))
}

/// Shows a Quick Connect code and waits for it to be approved (then signs in), until it's left or runs out.
async fn quick_connect(shared: &Shared, generation: u64) -> Result<()> {
    let client = shared.server.lock().await.clone();
    let Some(client) = client else {
        // the demo: a code, then signed in a few seconds later as if it was approved
        let _ = shared.events.send(Event::Code("314 159".into()));
        tokio::time::sleep(Duration::from_secs(4)).await;
        if shared.quick_connect.load(Ordering::SeqCst) == generation {
            signed_in(shared, demo_saved(), None, None).await;
        }
        return Ok(());
    };
    let code = client.quick_connect_initiate().await?;
    // the code screen was left (and maybe opened again) while this was asked for: this code is for nothing, and
    // shown it would cover the one being checked
    if shared.quick_connect.load(Ordering::SeqCst) != generation {
        return Ok(());
    }
    let _ = shared.events.send(Event::Code(code.code.clone()));
    let deadline = tokio::time::Instant::now() + QUICK_CONNECT_FOR;
    let mut failures = 0;
    while tokio::time::Instant::now() < deadline {
        tokio::time::sleep(QUICK_CONNECT_EVERY).await;
        if shared.quick_connect.load(Ordering::SeqCst) != generation {
            return Ok(());
        }
        match client.quick_connect_poll(&code.secret).await {
            Ok(state) if state.authenticated => {
                let session = client.authenticate_with_quick_connect(&code.secret).await?;
                // left the code screen while this was on its way: no signing in behind the person's back
                if shared.quick_connect.load(Ordering::SeqCst) != generation {
                    return Ok(());
                }
                let info = client.public_info().await.unwrap_or_default();
                let client = client.with_session(session.clone());
                let avatar = client.me().await.ok().and_then(|me| me.primary_image_tag);
                let saved = Saved {
                    base: client.base.clone(),
                    server_name: info.server_name,
                    user_id: session.user_id,
                    user_name: session.user_name,
                    token: session.token,
                    demo: false,
                };
                signed_in(shared, saved, Some(client), avatar).await;
                return Ok(());
            }
            Ok(_) => failures = 0,
            // a blip or two is waited out: the code is still good, the phone may be entering it
            Err(error) if failures < 4 => {
                failures += 1;
                eprintln!("kipper: checking the Quick Connect code failed ({failures}): {error:#}");
            }
            Err(error) => return Err(error),
        }
    }
    let _ = shared.events.send(Event::CodeFailed(Text::Key("The code expired. Press OK to get a new one.")));
    Ok(())
}

/// Keeps the picture cache under its size, dropping the files used longest ago.
fn trim_images(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            let used = meta.accessed().or_else(|_| meta.modified()).ok()?;
            Some((used, meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    if total <= IMAGE_CACHE_BYTES {
        return;
    }
    files.sort();
    for (_, size, path) in files {
        if total <= IMAGE_CACHE_BYTES * 8 / 10 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

/// Pictures this wide or wider are backdrops: their own decode lane.
const WIDE: u32 = 1000;

/// A server picture's address asking for `width` where it asked for more (`fillWidth`), so the server sends what's
/// drawn rather than the TV decoding more and shrinking it.
fn narrower(url: &str, width: u32) -> String {
    let Some(at) = url.find("fillWidth=") else { return url.to_string() };
    let from = at + "fillWidth=".len();
    let end = url[from..].find('&').map_or(url.len(), |i| from + i);
    match url[from..end].parse::<u32>() {
        Ok(asked) if width < asked => format!("{}{width}{}", &url[..from], &url[end..]),
        _ => url.to_string(),
    }
}

/// A real picture for a demo one, if `KIPPER_DEMO_ART` names a folder holding `<seed>-<shape>.jpg` (or `.png`):
/// screenshots with proper artwork, still with no server.
fn demo_art_file(spec: &str) -> Option<std::path::PathBuf> {
    let folder = std::path::PathBuf::from(std::env::var_os("KIPPER_DEMO_ART")?);
    let (shape, seed) = spec.split_once(':')?;
    // a wide picture stands in for a backdrop and the other way round
    let other = match shape {
        "wide" => "backdrop",
        "backdrop" => "wide",
        _ => shape,
    };
    [shape, other]
        .iter()
        .flat_map(|shape| ["jpg", "png"].map(|ext| folder.join(format!("{seed}-{shape}.{ext}"))))
        .find(|path| path.is_file())
}

/// A picture from the disk cache or the network (or painted, for the demo), decoded and shrunk to `max_width`.
async fn picture(shared: &Shared, url: &str, max_width: u32, soon: bool) -> Result<(u32, u32, PixelFormat, Vec<u8>)> {
    let started = std::time::Instant::now();
    let (bytes, cached) = if let Some(spec) = url.strip_prefix("demo:") {
        match demo_art_file(spec) {
            Some(path) => (tokio::fs::read(&path).await.with_context(|| format!("reading {}", path.display()))?.into(), true),
            None => {
                let spec = spec.to_string();
                return tokio::task::spawn_blocking(move || demo_picture(&spec, max_width)).await?;
            }
        }
    } else {
        // the server makes it the size it's drawn: a smaller decode (a 1920 backdrop took the TV most of a second)
        picture_bytes(shared, &narrower(url, max_width)).await?
    };
    let fetched = started.elapsed();
    // wide pictures (backdrops) decode in a lane of their own: posters coming into view never wait behind them
    let _permit = match (soon, max_width >= WIDE) {
        (true, true) => shared.wide.acquire().await?,
        (true, false) => shared.decoding.acquire().await?,
        (false, _) => shared.background.acquire().await?,
    };
    tokio::task::spawn_blocking(move || -> Result<(u32, u32, PixelFormat, Vec<u8>)> {
        let t0 = std::time::Instant::now();
        let mut image = image::load_from_memory(&bytes).context("decoding")?;
        // the GPU shrinks a picture up to half again its size well enough; past that, a quick averaging pass
        if image.width() > max_width * 3 / 2 {
            let height = (image.height() as u64 * max_width as u64 / image.width() as u64) as u32;
            image = image.thumbnail_exact(max_width, height.max(1));
        }
        let (width, height) = (image.width(), image.height());
        // big opaque pictures (backdrops) go to the GPU at 2 bytes a pixel, dithered so their gradients don't band
        let (format, pixels) = if !image.color().has_alpha() && width * height >= 1280 * 720 {
            (PixelFormat::Rgb565, rgb565_dithered(&image.into_rgb8()))
        } else {
            (PixelFormat::Rgba, image.into_rgba8().into_raw())
        };
        if fetched + t0.elapsed() > Duration::from_millis(600) {
            eprintln!("kipper: slow picture: {}KB from {} in {fetched:?}, decoded in {:?}", bytes.len() / 1024, if cached { "disk" } else { "net" }, t0.elapsed());
        }
        Ok((width, height, format, pixels))
    })
    .await?
}

/// The demo library's art: its two colours, three soft lights, shaped as asked (`wide`, `backdrop`, `poster`,
/// `square`) and as wide as it's drawn.
fn demo_picture(spec: &str, max_width: u32) -> Result<(u32, u32, PixelFormat, Vec<u8>)> {
    let (shape, seed) = spec.split_once(':').unwrap_or(("wide", spec));
    let width = max_width.clamp(32, 1920);
    let height = match shape {
        "poster" => width * 3 / 2,
        "square" => width,
        _ => width * 9 / 16,
    };
    let (a, b) = kipper_jf::demo::palette(seed);
    let (light, _) = kipper_jf::demo::palette(&format!("{seed}+"));
    let mut hash: u64 = 1469598103934665603;
    for byte in seed.bytes() {
        hash = (hash ^ byte as u64).wrapping_mul(1099511628211);
    }
    let blobs: Vec<(f32, f32, f32)> = (0..3)
        .map(|i| {
            let h = hash.rotate_left(i * 21);
            ((h % 1000) as f32 / 1000.0, ((h >> 10) % 1000) as f32 / 1000.0, 0.18 + ((h >> 20) % 300) as f32 / 1000.0)
        })
        .collect();
    let mut out = Vec::with_capacity((width * height * 3) as usize);
    for y in 0..height {
        let fy = y as f32 / height as f32;
        for x in 0..width {
            let fx = x as f32 / width as f32;
            let t = (fx * 0.6 + fy * 0.4).clamp(0.0, 1.0);
            let mut glow = 0.0f32;
            for (bx, by, r) in &blobs {
                let (dx, dy) = ((fx - bx) * width as f32 / height as f32, fy - by);
                glow += (1.0 - ((dx * dx + dy * dy).sqrt() / r)).max(0.0).powi(2) * 0.55;
            }
            for c in 0..3 {
                let base = a[c] as f32 * (1.0 - t) + b[c] as f32 * t;
                out.push((base + (light[c] as f32 - base) * glow.min(1.0)).clamp(0.0, 255.0) as u8);
            }
        }
    }
    let image = image::RgbImage::from_raw(width, height, out).context("demo picture")?;
    if width * height >= 1280 * 720 {
        Ok((width, height, PixelFormat::Rgb565, rgb565_dithered(&image)))
    } else {
        Ok((width, height, PixelFormat::Rgba, image::DynamicImage::ImageRgb8(image).into_rgba8().into_raw()))
    }
}

/// A picture's file: from the disk cache (true), or downloaded into it.
async fn picture_bytes(shared: &Shared, url: &str) -> Result<(Vec<u8>, bool)> {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    let path = shared.dir.join("images").join(format!("{:016x}", hasher.finish()));
    if let Ok(bytes) = tokio::fs::read(&path).await {
        return Ok((bytes, true));
    }
    let response = shared.http.get(url).header("Accept", "image/webp,image/*;q=0.8").send().await?;
    let bytes = response.error_for_status()?.bytes().await?.to_vec();
    let _ = tokio::fs::create_dir_all(path.parent().expect("images dir")).await;
    // whole or not at all: a file cut short by the app closing would be read back as a broken picture
    let partial = path.with_extension("part");
    if tokio::fs::write(&partial, &bytes).await.is_ok() {
        let _ = tokio::fs::rename(&partial, &path).await;
    }
    Ok((bytes, false))
}

/// RGB 5-6-5 (native-endian 16-bit words, as GL takes them), with a 4x4 ordered dither: at 4K its pattern is too
/// fine to see, and it keeps dark gradients from banding.
fn rgb565_dithered(rgb: &image::RgbImage) -> Vec<u8> {
    const BAYER: [u32; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let mut out = Vec::with_capacity(rgb.width() as usize * rgb.height() as usize * 2);
    for (y, row) in rgb.rows().enumerate() {
        let thresholds = &BAYER[(y & 3) * 4..(y & 3) * 4 + 4];
        for (x, pixel) in row.enumerate() {
            let threshold = thresholds[x & 3] * 255 / 16 + 8;
            let r = ((pixel[0] as u32 * 31 + threshold) / 255).min(31);
            let g = ((pixel[1] as u32 * 63 + threshold) / 255).min(63);
            let b = ((pixel[2] as u32 * 31 + threshold) / 255).min(31);
            out.extend_from_slice(&((r << 11 | g << 5 | b) as u16).to_ne_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_picture_is_asked_of_the_server_at_the_width_drawn() {
        let url = "http://nas/Items/x/Images/Backdrop/0?tag=t&fillWidth=1920&quality=90";
        assert_eq!(narrower(url, 1280), "http://nas/Items/x/Images/Backdrop/0?tag=t&fillWidth=1280&quality=90");
        assert_eq!(narrower(url, 3840), url, "never wider than asked");
        assert_eq!(narrower("http://nas/a?fillWidth=420", 300), "http://nas/a?fillWidth=300");
        assert_eq!(narrower("demo:x", 300), "demo:x");
    }

    use super::*;

    #[test]
    fn demo_pictures_come_in_their_shapes() {
        let (w, h, format, pixels) = demo_picture("poster:a-kitsune", 320).unwrap();
        assert_eq!((w, h, format), (320, 480, PixelFormat::Rgba));
        assert_eq!(pixels.len(), (320 * 480 * 4) as usize);
        let (w, h, format, _) = demo_picture("backdrop:a-kitsune", 1920).unwrap();
        assert_eq!((w, h, format), (1920, 1080, PixelFormat::Rgb565), "a backdrop goes up at 2 bytes a pixel");
    }

    #[test]
    fn the_session_file_round_trips() {
        let saved = Saved { base: "http://nas:8096".into(), user_name: "Zoey".into(), token: "t".into(), ..Default::default() };
        let back: Saved = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!((back.base, back.user_name, back.token, back.demo), ("http://nas:8096".to_string(), "Zoey".to_string(), "t".to_string(), false));
    }

    #[test]
    fn writes_to_the_server_run_in_the_order_asked() {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let done = Arc::new(std::sync::Mutex::new(Vec::new()));
        runtime.block_on(async {
            let log = done.clone();
            // the first takes longest: run side by side, it would finish last
            let lane = in_order(move |n: u64| {
                let log = log.clone();
                async move {
                    tokio::time::sleep(Duration::from_millis(40 - n * 10)).await;
                    log.lock().unwrap().push(n);
                }
            });
            for n in 0..4 {
                lane.send(n).unwrap();
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        });
        assert_eq!(*done.lock().unwrap(), vec![0, 1, 2, 3]);
    }

    #[test]
    fn reports_toggles_and_signing_out_take_the_ordered_lane() {
        assert!(is_ordered(&Command::SetFavourite("x".into(), true)));
        assert!(is_ordered(&Command::SetPlayed("x".into(), false)));
        assert!(is_ordered(&Command::SignOut));
        assert!(!is_ordered(&Command::LoadHome { key: 1 }), "reads stay side by side");
    }
}
