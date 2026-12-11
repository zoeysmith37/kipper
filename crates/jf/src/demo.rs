//! The built-in demo library: a few of the Blender Foundation's open films (CC BY) and made-up titles, series,
//! anime and albums, answering the same calls a server
//! would. Its pictures are `demo:` addresses that the worker paints itself (a soft two-tone field per title), so
//! every screen can be seen, screenshotted and measured with no server and no network.

use anyhow::{Result, bail};

use crate::api::{Browse, Page, RowSpec, Sort};
use crate::model::{Album, Card, EpisodeInfo, Kind, Season, Show, Track};

/// A `demo:` picture: its shape and the seed its colours come from.
fn art(shape: &str, seed: &str) -> String {
    format!("demo:{shape}:{seed}")
}

struct Title {
    id: &'static str,
    name: &'static str,
    year: u32,
    rating: f32,
    maturity: &'static str,
    overview: &'static str,
    genres: &'static [&'static str],
    /// seasons (series) or minutes (films)
    size: u32,
}

const FILMS: &[Title] = &[
    Title { id: "f-sintel", name: "Sintel", year: 2010, rating: 7.4, maturity: "12A", genres: &["Animation", "Fantasy"], size: 15,
        overview: "A lone young woman crosses a frozen, hostile world in search of the baby dragon she raised, and finds more than she bargained for." },
    Title { id: "f-bunny", name: "Big Buck Bunny", year: 2008, rating: 6.5, maturity: "U", genres: &["Animation", "Comedy"], size: 10,
        overview: "A gentle giant of a rabbit has his quiet day in the meadow wrecked by three bullying rodents, and decides to get his own back." },
    Title { id: "f-elephants", name: "Elephants Dream", year: 2006, rating: 6.0, maturity: "PG", genres: &["Animation", "Science Fiction"], size: 11,
        overview: "Old Proog leads young Emo through an endless, shifting machine, and the two of them see it very differently." },
    Title { id: "f-weekend", name: "The Long Weekend", year: 2018, rating: 7.4, maturity: "PG", genres: &["Comedy"], size: 92,
        overview: "Four friends, one caravan and a bank holiday that refuses to end." },
    Title { id: "f-accord", name: "The Lighthouse Accord", year: 2022, rating: 7.6, maturity: "12A", genres: &["Drama", "History"], size: 126,
        overview: "In 1919 three keepers on a rock in the Irish Sea have to decide whose side they're on." },
    Title { id: "f-slate", name: "Slate & Sea", year: 2020, rating: 6.8, maturity: "PG", genres: &["Documentary"], size: 84,
        overview: "The last working slate quarry in Snowdonia, filmed across a single year." },
    Title { id: "f-tears", name: "Tears of Steel", year: 2012, rating: 6.1, maturity: "12A", genres: &["Science Fiction"], size: 12,
        overview: "In a future Amsterdam, a band of scientists tries to save the world from rogue robots by replaying the break-up that started it all." },
    Title { id: "f-tram", name: "Last Tram to Ashton", year: 2017, rating: 7.0, maturity: "15", genres: &["Crime"], size: 101,
        overview: "One night on the Metrolink, six passengers and a ticket inspector who knows more than he lets on." },
];

const SERIES: &[Title] = &[
    Title { id: "s-caminandes", name: "Caminandes", year: 2013, rating: 7.6, maturity: "U", genres: &["Animation", "Comedy"], size: 1,
        overview: "Koro the llama, somewhere in Patagonia, against one very long fence and whatever else stands between him and the other side." },
    Title { id: "s-engineers", name: "The Quiet Engineers", year: 2019, rating: 7.7, maturity: "12", genres: &["Comedy", "Drama"], size: 3,
        overview: "The people who keep a branch railway running, mostly out of spite." },
    Title { id: "s-slowtrain", name: "Slow Train North", year: 2021, rating: 7.5, maturity: "PG", genres: &["Documentary", "Travel"], size: 3,
        overview: "Every stopping service from Penzance to Thurso, one episode at a time." },
    Title { id: "s-orchard", name: "Glass Orchard", year: 2017, rating: 7.2, maturity: "15", genres: &["Mystery"], size: 2,
        overview: "A Herefordshire cider farm, a missing heir, and a glasshouse nobody goes into." },
];

const ANIME: &[Title] = &[
    Title { id: "a-kitsune", name: "Lanterns of Kitsune Pass", year: 2022, rating: 8.4, maturity: "12", genres: &["Animation", "Fantasy"], size: 2,
        overview: "A courier who carries lanterns over a haunted mountain pass learns the spirits have been lighting her way." },
    Title { id: "a-meridian", name: "Iron Meridian", year: 2019, rating: 8.0, maturity: "15", genres: &["Animation", "Action"], size: 3,
        overview: "Train crews on a railway that circles the world race to deliver the last working engine." },
    Title { id: "a-saltwind", name: "Saltwind Academy", year: 2023, rating: 7.6, maturity: "12", genres: &["Animation", "Comedy"], size: 1,
        overview: "A sailing school on a floating island, and the worst crew it has ever accepted." },
    Title { id: "a-postman", name: "Moonlit Postman", year: 2018, rating: 8.2, maturity: "PG", genres: &["Animation", "Drama"], size: 1,
        overview: "Letters to the dead are delivered every full moon. This postman reads them first." },
    Title { id: "a-harvest", name: "Clockwork Harvest", year: 2020, rating: 7.9, maturity: "12", genres: &["Animation", "Science Fiction"], size: 4,
        overview: "Farm machines on a terraformed moon start growing something that wasn't planted." },
    Title { id: "a-bluehour", name: "Blue Hour Rangers", year: 2021, rating: 7.3, maturity: "12", genres: &["Animation", "Action"], size: 2,
        overview: "Five rangers guard the hour between day and night, and they keep oversleeping." },
    Title { id: "a-static", name: "Static Bloom", year: 2025, rating: 8.6, maturity: "15", genres: &["Animation", "Mystery"], size: 1,
        overview: "A radio repair shop where every set picks up tomorrow's broadcast." },
    Title { id: "a-suns", name: "Seven Small Suns", year: 2022, rating: 7.8, maturity: "12", genres: &["Animation", "Adventure"], size: 1,
        overview: "Seven children wake up to find they each carry a star, and the sky is missing seven." },
];

struct AlbumDef {
    id: &'static str,
    name: &'static str,
    artist: &'static str,
    year: u32,
    tracks: &'static [(&'static str, u32)],
}

const ALBUMS: &[AlbumDef] = &[
    AlbumDef { id: "al-elephants", name: "Elephants Dream (Original Film Score)", artist: "Jan Morgenstern", year: 2006, tracks: &[
        ("The Wires", 75), ("Typewriter Dance", 71), ("The Safest Place", 45), ("Emo Creates", 60), ("End Title", 91),
        ("Teaser Music", 75), ("Ambience", 110)] },
    AlbumDef { id: "al-signal", name: "Signal Box Sessions", artist: "The Marram Collective", year: 2016, tracks: &[
        ("Down Line", 212), ("Token Exchange", 244), ("Level Crossing", 199), ("Last Train Out", 287), ("Lamp Room", 263)] },
    AlbumDef { id: "al-copper", name: "Copper Kettle", artist: "Hollin & Reed", year: 2021, tracks: &[
        ("Peat Fire", 231), ("Still House", 256), ("Angels' Share", 302), ("The Exciseman", 219), ("Cask Strength", 274), ("Wash Back", 241)] },
    AlbumDef { id: "al-northern", name: "Northern Quarter", artist: "Static Bloom", year: 2024, tracks: &[
        ("Oldham Street", 203), ("Night Bus", 226), ("Piccadilly Gardens", 249), ("Afflecks", 198), ("Rain Again", 281)] },
    AlbumDef { id: "al-glass", name: "Glasshouse", artist: "Fern Okafor", year: 2022, tracks: &[
        ("Condensation", 214), ("Orchard Light", 252), ("Graft", 236), ("Windfall", 268), ("Frost Pocket", 243), ("Bloom", 290), ("Scrumping", 205)] },
    AlbumDef { id: "al-shipping", name: "The Shipping Forecast", artist: "Hollin & Reed", year: 2018, tracks: &[
        ("Viking", 188), ("North Utsire", 201), ("Dogger", 223), ("German Bight", 247), ("Fastnet", 265), ("Sailing By", 312)] },
    AlbumDef { id: "al-moor", name: "Over the Moor", artist: "Fern Okafor", year: 2020, tracks: &[
        ("Bracken", 233), ("Curlew", 257), ("Tor", 214), ("Mist on Dartmoor", 299)] },
    AlbumDef { id: "al-arcade", name: "Arcade Lights", artist: "Static Bloom", year: 2023, tracks: &[
        ("2p Falls", 196), ("Prize Claw", 218), ("Pier Head", 247), ("Last Orders", 262)] },
];

const LIBRARIES: [(&str, &str, &str); 4] =
    [("lib-films", "Films", "movies"), ("lib-series", "Series", "tvshows"), ("lib-anime", "Anime", "tvshows"), ("lib-music", "Music", "music")];

const EPISODE_WORDS: [&str; 24] = [
    "The Causeway", "Signal Box", "First Light", "Ebb", "The Crossing", "Spring Tide", "Night Shift", "Harbour Master",
    "Breakwater", "The Survey", "Lantern Hour", "Carlisle by Midnight", "Down Line", "The Inspector", "Salt Marsh",
    "A Quiet Week", "Shore Leave", "Fog Bell", "Slack Water", "Home Port", "The Wreck", "Neap", "Landfall", "High Water",
];

fn library_of(id: &str) -> &'static str {
    if id.starts_with("f-") {
        "lib-films"
    } else if id.starts_with("a-") {
        "lib-anime"
    } else if id.starts_with("al-") {
        "lib-music"
    } else {
        "lib-series"
    }
}

/// A few titles are favourites, a few half watched: the filters and badges have something to show.
fn favourite(id: &str) -> bool {
    matches!(id, "f-sintel" | "a-kitsune" | "a-static" | "s-caminandes" | "al-elephants" | "f-tears")
}

fn title_card(title: &Title, kind: Kind) -> Card {
    let seasons = (kind == Kind::Series).then_some(title.size);
    let episodes = seasons.map(|s| if title.id == "s-caminandes" { 3 } else { s * 10 });
    let unplayed = match title.id {
        "a-kitsune" => Some(3),
        "a-postman" => Some(12),
        "a-bluehour" => Some(1),
        "a-static" => Some(6),
        "s-orchard" => Some(8),
        _ if kind == Kind::Series && title.id.len() % 3 == 0 => Some(0),
        _ => None,
    };
    let watched = unplayed == Some(0) || matches!(title.id, "f-weekend" | "f-slate");
    Card {
        id: title.id.into(),
        kind,
        title: title.name.into(),
        series_id: (kind == Kind::Series).then(|| title.id.into()),
        episode: (kind == Kind::Movie).then(|| EpisodeInfo { name: title.name.into(), duration_secs: title.size * 60, ..Default::default() }),
        year: Some(title.year),
        season_count: seasons,
        episode_count: episodes,
        description: title.overview.into(),
        image: Some(art("wide", title.id)),
        backdrop: Some(art("backdrop", title.id)),
        poster: Some(art("poster", title.id)),
        logo: None,
        blur: Some(title.id.into()),
        progress: if watched { Some(1.0) } else { None },
        watched,
        favourite: favourite(title.id),
        unplayed: unplayed.filter(|n| *n > 0),
        maturity: Some(title.maturity.into()),
        rating: Some(title.rating),
        date: Some(format!("{}-0{}-1{}T12:00:00Z", title.year, title.id.len() % 9 + 1, title.name.len() % 10)),
        artist: None,
        artist_id: None,
        genres: title.genres.iter().map(|g| g.to_string()).collect(),
        collection: None,
        album_id: None,
    }
}

fn album_card(album: &AlbumDef) -> Card {
    Card {
        id: album.id.into(),
        kind: Kind::Album,
        title: album.name.into(),
        year: Some(album.year),
        episode_count: Some(album.tracks.len() as u32),
        image: Some(art("square", album.id)),
        backdrop: Some(art("backdrop", album.artist)),
        poster: Some(art("square", album.id)),
        blur: Some(album.id.into()),
        favourite: favourite(album.id),
        artist_id: Some(format!("ar-{}", album.artist)),
        artist: Some(album.artist.into()),
        genres: vec!["Folk".into()],
        date: Some(format!("{}-05-01T12:00:00Z", album.year)),
        ..Default::default()
    }
}

fn series_def(id: &str) -> Option<&'static Title> {
    SERIES.iter().chain(ANIME).find(|t| t.id == id)
}

fn episode_card(series: &Title, season: u32, number: u32, progress: Option<f32>) -> Card {
    let word = match (series.id, season, number) {
        // the real ones, for the one real series
        ("s-caminandes", 1, 1) => "Llama Drama",
        ("s-caminandes", 1, 2) => "Gran Dillama",
        ("s-caminandes", 1, 3) => "Llamigos",
        _ => EPISODE_WORDS[((season * 7 + number * 3 + series.name.len() as u32) as usize) % EPISODE_WORDS.len()],
    };
    let id = format!("{}-s{season}e{number}", series.id);
    let watched = progress == Some(1.0);
    Card {
        id: id.clone(),
        kind: Kind::Episode,
        title: series.name.into(),
        series_id: Some(series.id.into()),
        episode: Some(EpisodeInfo {
            season,
            season_id: format!("{}-s{season}", series.id),
            number: number.to_string(),
            name: word.into(),
            duration_secs: if series.id == "s-caminandes" { 150 } else if series.id.starts_with("a-") { 24 * 60 } else { 48 * 60 },
        }),
        year: Some(series.year + season - 1),
        description: match (series.id, season, number) {
            ("s-caminandes", 1, 1) => "Koro the llama needs to get across a road, and the road isn't making it easy.".into(),
            ("s-caminandes", 1, 2) => "The grass is greener on the far side of an electric fence. Koro has a plan, and an armadillo.".into(),
            ("s-caminandes", 1, 3) => "Winter, one bush of berries, and a penguin who wants them as much as Koro does.".into(),
            _ => format!("{} {}", word, "takes the story somewhere new, and someone in the village notices."),
        },
        image: Some(art("wide", &id)),
        backdrop: Some(art("backdrop", series.id)),
        poster: Some(art("poster", series.id)),
        blur: Some(id.clone()),
        progress,
        watched,
        maturity: Some(series.maturity.into()),
        rating: Some(series.rating),
        ..Default::default()
    }
}

pub fn libraries() -> Vec<Card> {
    only_illustrated(all_libraries())
}

fn all_libraries() -> Vec<Card> {
    LIBRARIES
        .iter()
        .map(|(id, name, kind)| Card {
            id: (*id).into(),
            kind: Kind::Library,
            title: (*name).into(),
            image: Some(art("wide", id)),
            backdrop: Some(art("backdrop", id)),
            collection: Some((*kind).into()),
            ..Default::default()
        })
        .collect()
}

/// With `KIPPER_DEMO_ART` set (screenshots), only the titles it has real pictures for: no painted stand-ins.
fn illustrated(card: &Card) -> bool {
    let Some(folder) = std::env::var_os("KIPPER_DEMO_ART") else { return true };
    let id = if card.kind == Kind::Episode { card.series_id.as_deref().unwrap_or(&card.id) } else { &card.id };
    let folder = std::path::Path::new(&folder);
    ["poster", "square", "wide"].iter().any(|shape| folder.join(format!("{id}-{shape}.jpg")).is_file())
}

fn only_illustrated(mut cards: Vec<Card>) -> Vec<Card> {
    cards.retain(illustrated);
    cards
}

pub fn row(spec: &RowSpec) -> Vec<Card> {
    only_illustrated(row_of(spec))
}

fn row_of(spec: &RowSpec) -> Vec<Card> {
    match spec {
        RowSpec::ContinueWatching => {
            let mut films = title_card(&FILMS[0], Kind::Movie);
            films.progress = Some(0.6);
            let mut orbit = title_card(&FILMS[6], Kind::Movie);
            orbit.progress = Some(0.25);
            let mut dream = title_card(&FILMS[2], Kind::Movie);
            dream.progress = Some(0.45);
            vec![
                films,
                episode_card(&SERIES[0], 1, 3, Some(0.4)),
                episode_card(&ANIME[0], 2, 3, Some(0.4)),
                episode_card(&SERIES[1], 2, 1, Some(0.3)),
                orbit,
                episode_card(&ANIME[6], 1, 5, Some(0.12)),
                episode_card(&SERIES[2], 3, 7, Some(0.55)),
                dream,
            ]
        }
        RowSpec::NextUp => vec![
            episode_card(&ANIME[1], 3, 2, None),
            episode_card(&SERIES[3], 1, 5, None),
            episode_card(&ANIME[3], 1, 9, None),
            episode_card(&ANIME[4], 4, 1, None),
            episode_card(&ANIME[5], 2, 6, None),
        ],
        RowSpec::Libraries => libraries(),
        RowSpec::Latest { library_id, .. } => match library_id.as_str() {
            "lib-films" => FILMS.iter().rev().map(|t| title_card(t, Kind::Movie)).collect(),
            "lib-anime" => ANIME.iter().map(|t| title_card(t, Kind::Series)).collect(),
            "lib-music" => ALBUMS.iter().map(album_card).collect(),
            _ => SERIES.iter().map(|t| title_card(t, Kind::Series)).collect(),
        },
    }
}

fn everything() -> Vec<Card> {
    only_illustrated(everything_painted())
}

fn everything_painted() -> Vec<Card> {
    FILMS
        .iter()
        .map(|t| title_card(t, Kind::Movie))
        .chain(SERIES.iter().chain(ANIME).map(|t| title_card(t, Kind::Series)))
        .chain(ALBUMS.iter().map(album_card))
        .collect()
}

fn kind_matches(types: &str, kind: Kind) -> bool {
    types.is_empty()
        || types.split(',').any(|t| match t.trim() {
            "Movie" => kind == Kind::Movie,
            "Series" => kind == Kind::Series,
            "MusicAlbum" => kind == Kind::Album,
            "MusicArtist" => kind == Kind::Artist,
            _ => false,
        })
}

pub fn grid(browse: &Browse, start: usize, count: usize) -> Page {
    let mut cards = everything();
    if browse.types.contains("MusicArtist") {
        let mut artists: Vec<&str> = ALBUMS.iter().map(|a| a.artist).collect();
        artists.sort();
        artists.dedup();
        cards.extend(artists.into_iter().map(|name| Card {
            id: format!("ar-{name}"),
            kind: Kind::Artist,
            title: name.into(),
            image: Some(art("square", name)),
            poster: Some(art("square", name)),
            backdrop: Some(art("backdrop", name)),
            blur: Some(name.into()),
            ..Default::default()
        }));
    }
    cards.retain(|card| {
        kind_matches(&browse.types, card.kind)
            && browse.parent.as_deref().is_none_or(|p| library_of(&card.id) == p)
            && (!browse.unwatched_only || !card.watched)
            && (!browse.favourites_only || card.favourite)
            && browse.artist.as_deref().is_none_or(|a| card.artist.as_deref().is_some_and(|name| format!("ar-{name}") == a))
            && browse.search.as_deref().is_none_or(|s| card.title.to_lowercase().contains(&s.trim().to_lowercase()))
            && browse.genre.as_deref().is_none_or(|g| card.genres.iter().any(|c| c == g))
            && browse.name_from.as_deref().is_none_or(|from| card.title.trim_start_matches("The ").to_uppercase().as_str() >= from)
            && browse.name_before.as_deref().is_none_or(|before| card.title.trim_start_matches("The ").to_uppercase().as_str() < before)
    });
    match browse.sort {
        Sort::Name | Sort::Random => cards.sort_by(|a, b| a.title.trim_start_matches("The ").cmp(b.title.trim_start_matches("The "))),
        Sort::DateAdded | Sort::Released => cards.sort_by(|a, b| b.date.cmp(&a.date)),
        Sort::Rating => cards.sort_by(|a, b| b.rating.unwrap_or(0.0).total_cmp(&a.rating.unwrap_or(0.0))),
    }
    let total = cards.len();
    Page { cards: cards.into_iter().skip(start).take(count).collect(), total }
}

/// The genres among the demo's `types`.
pub fn genres(types: &str) -> Vec<String> {
    let mut out: Vec<String> = everything().into_iter().filter(|c| kind_matches(types, c.kind)).flat_map(|c| c.genres).collect();
    out.sort();
    out.dedup();
    out
}

pub fn similar(id: &str) -> Vec<Card> {
    let kind_of = |card: &Card| card.kind;
    let all = everything();
    let this = all.iter().find(|c| c.id == id).map(kind_of).unwrap_or(Kind::Movie);
    all.into_iter().filter(|c| c.kind == this && c.id != id).take(8).collect()
}

pub fn show(id: &str) -> Result<Show> {
    if let Some(film) = FILMS.iter().find(|t| t.id == id) {
        return Ok(Show { card: title_card(film, Kind::Movie), seasons: Vec::new(), up_next: None, people: demo_people(), extras: Vec::new(), collection: None, details: demo_details() });
    }
    let Some(series) = series_def(id) else { bail!("no such title in the demo") };
    let seasons = (1..=series.size)
        .map(|n| Season { id: format!("{id}-s{n}"), name: format!("Season {n}"), number: Some(n), unplayed: None })
        .collect();
    let up_next = Some(episode_card(series, series.size.min(2), 3, Some(0.4)));
    Ok(Show { card: title_card(series, Kind::Series), seasons, up_next, people: demo_people(), extras: Vec::new(), collection: None, details: demo_details() })
}

fn demo_details() -> crate::model::Details {
    crate::model::Details {
        tagline: Some("Every station is a story.".into()),
        original_title: None,
        studios: vec!["Kipper Demo Studio".into()],
        premiere: Some("2019-04-06T00:00:00.0000000Z".into()),
        ended: None,
        status: Some("Continuing".into()),
        runtime_mins: Some(24),
    }
}

fn demo_people() -> Vec<Card> {
    [("Ada Hartley", "Captain Mara Vell"), ("Tomás Reyes", "Inspector Hale"), ("June Okafor", "Pip"), ("Kenji Mori", "The Engineer"), ("Lena Brandt", "Director"), ("Sam Whitlock", "Writer")]
        .iter()
        .enumerate()
        .map(|(i, (name, role))| Card { id: format!("p{i}"), kind: Kind::Person, title: (*name).into(), description: (*role).into(), ..Default::default() })
        .collect()
}

pub fn episodes(series_id: &str, season_id: &str) -> Vec<Card> {
    let Some(series) = series_def(series_id) else { return Vec::new() };
    let season: u32 = season_id.rsplit("-s").next().and_then(|n| n.parse().ok()).unwrap_or(1);
    let count = if series.id == "s-caminandes" { 3 } else if series.id.starts_with("a-") { 12 } else { 8 };
    let watched_through = if season < series.size.min(2) { count } else { 2 };
    (1..=count)
        .map(|n| {
            let progress = if n <= watched_through { Some(1.0) } else if n == watched_through + 1 { Some(0.4) } else { None };
            episode_card(series, season, n, progress)
        })
        .collect()
}

pub fn album(id: &str) -> Result<Album> {
    let Some(album) = ALBUMS.iter().find(|a| a.id == id) else { bail!("no such album in the demo") };
    let tracks = album
        .tracks
        .iter()
        .enumerate()
        .map(|(index, (name, secs))| Track {
            id: format!("{}-t{}", album.id, index + 1),
            name: (*name).into(),
            number: Some(index as u32 + 1),
            disc: Some(1),
            duration_secs: *secs,
            artist: Some(album.artist.into()),
            favourite: index == 1,
            container: Some("FLAC".into()),
        })
        .collect();
    Ok(Album { card: album_card(album), tracks })
}

/// Users the demo server's sign-in screen lists.
pub fn users() -> Vec<(String, String)> {
    vec![("u-zoey".into(), "Zoey".into()), ("u-guest".into(), "Guest".into()), ("u-kids".into(), "Kids".into())]
}

/// Two colours for a picture's seed: the same title always gets the same art.
pub fn palette(seed: &str) -> ([u8; 3], [u8; 3]) {
    let mut hash: u32 = 2166136261;
    for byte in seed.bytes() {
        hash = (hash ^ byte as u32).wrapping_mul(16777619);
    }
    let hue = (hash % 360) as f32;
    let second = (hue + 40.0 + (hash >> 9) as f32 % 80.0) % 360.0;
    (hsl(hue, 0.42, 0.34), hsl(second, 0.48, 0.18))
}

fn hsl(h: f32, s: f32, l: f32) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [((r + m) * 255.0) as u8, ((g + m) * 255.0) as u8, ((b + m) * 255.0) as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids_filter_and_count() {
        let all_series = grid(&Browse { types: "Series".into(), ..Default::default() }, 0, 50);
        assert_eq!(all_series.total, SERIES.len() + ANIME.len());
        let anime = grid(&Browse { types: "Series".into(), parent: Some("lib-anime".into()), ..Default::default() }, 0, 3);
        assert_eq!((anime.total, anime.cards.len()), (ANIME.len(), 3));
        let found = grid(&Browse { search: Some("sintel".into()), ..Default::default() }, 0, 10);
        assert_eq!(found.cards[0].title, "Sintel");
        let favs = grid(&Browse { favourites_only: true, ..Default::default() }, 0, 50);
        assert!(favs.cards.iter().all(|c| c.favourite) && favs.total >= 4);
    }

    #[test]
    fn a_series_page_has_seasons_and_episodes() {
        let show = show("a-harvest").unwrap();
        assert_eq!(show.seasons.len(), 4);
        let list = episodes("a-harvest", &show.seasons[0].id);
        assert_eq!(list.len(), 12);
        assert!(list.iter().all(|c| c.episode.as_ref().unwrap().season == 1));
    }

    #[test]
    fn the_same_seed_paints_the_same_art() {
        assert_eq!(palette("a-kitsune"), palette("a-kitsune"));
        assert_ne!(palette("a-kitsune"), palette("f-sintel"));
    }

    #[test]
    fn search_finds_every_kind() {
        let browse = Browse { types: "Movie,Series,MusicAlbum,MusicArtist".into(), search: Some("an".into()), recursive: true, ..Default::default() };
        let titles: Vec<String> = grid(&browse, 0, 50).cards.into_iter().map(|c| c.title).collect();
        assert!(titles.iter().any(|t| t == "Elephants Dream"), "{titles:?}");
        assert!(titles.iter().any(|t| t == "Caminandes"), "{titles:?}");
    }
}
