//! What the screens draw: plain data, no wire types, so the UI never waits on or reaches into the API. A [`Card`]
//! is built from an [`Item`] with every picture already resolved down its fallback chain (the spec's Artwork
//! section), so drawing never has to decide anything.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::client::image_url;
use crate::dto::Item;

/// Picture width 16:9 cards ask for, in UI pixels (cards are 384-420 wide on the 1920x1080 UI).
pub const CARD_IMAGE_WIDTH: u32 = 420;
/// Picture width for a full-screen backdrop, in UI pixels.
/// Backdrops lie under shading and gradients: 1280 wide looks the same as 1920 there, and decodes in under half the
/// time on the TV (a 1920 one took most of a second, holding up the posters around it).
pub const BACKDROP_WIDTH: u32 = 1280;
/// Picture width for a 2:3 poster or a square cover in a grid, in UI pixels.
pub const POSTER_WIDTH: u32 = 320;
/// Picture width for a title logo, in UI pixels (the widest logo box).
pub const LOGO_WIDTH: u32 = 720;

/// Screen pixels per UI pixel, in hundredths: 200 on a 4K surface, whose pictures must be twice as wide to stay sharp.
static SCALE: AtomicU32 = AtomicU32::new(100);

pub fn set_display_scale(scale: f32) {
    SCALE.store((scale.clamp(0.5, 4.0) * 100.0).round() as u32, Ordering::Relaxed);
}

pub fn display_scale() -> f32 {
    SCALE.load(Ordering::Relaxed) as f32 / 100.0
}

/// A width in UI pixels, in screen pixels.
pub fn px(width: u32) -> u32 {
    (width as f32 * display_scale()).round() as u32
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    Series,
    Season,
    Episode,
    Movie,
    Album,
    Artist,
    Song,
    /// a collection (box set)
    BoxSet,
    Playlist,
    /// one of the user's libraries
    Library,
    /// anything else that plays (home videos, music videos)
    Video,
    /// someone in the cast or crew
    Person,
}

impl Kind {
    pub fn from_wire(kind: &str) -> Option<Kind> {
        Some(match kind {
            "Series" => Kind::Series,
            "Season" => Kind::Season,
            "Episode" => Kind::Episode,
            "Movie" => Kind::Movie,
            "MusicAlbum" => Kind::Album,
            "MusicArtist" => Kind::Artist,
            "Audio" => Kind::Song,
            "BoxSet" => Kind::BoxSet,
            "Playlist" => Kind::Playlist,
            "CollectionFolder" | "UserView" | "Folder" => Kind::Library,
            "Video" | "MusicVideo" | "Trailer" => Kind::Video,
            _ => return None,
        })
    }

    /// Square art (covers) rather than 2:3 posters.
    pub fn is_music(self) -> bool {
        matches!(self, Kind::Album | Kind::Artist | Kind::Song | Kind::Playlist)
    }

    /// It plays by itself (rather than opening a page of things that do).
    pub fn plays(self) -> bool {
        matches!(self, Kind::Episode | Kind::Movie | Kind::Song | Kind::Video)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EpisodeInfo {
    pub season: u32,
    pub season_id: String,
    /// "4", or empty for specials with no number
    pub number: String,
    pub name: String,
    pub duration_secs: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub id: String,
    pub kind: Kind,
    /// The show's name (for an episode, its series; for a song, the song).
    pub title: String,
    /// The series an episode or season belongs to, to open its page.
    pub series_id: Option<String>,
    /// The album a song is on.
    pub album_id: Option<String>,
    pub episode: Option<EpisodeInfo>,
    pub year: Option<u32>,
    pub season_count: Option<u32>,
    pub episode_count: Option<u32>,
    pub description: String,
    /// 16:9 artwork, card size.
    pub image: Option<String>,
    /// Screen-size art for behind a hero.
    pub backdrop: Option<String>,
    /// 2:3 poster (square for music), grid size.
    pub poster: Option<String>,
    /// The title as a transparent logo.
    pub logo: Option<String>,
    /// BlurHash of the poster (else the card image): drawn while the picture loads.
    pub blur: Option<String>,
    /// Watched share, 0..=1, for a progress bar.
    pub progress: Option<f32>,
    /// Seen to the end (for a series: every episode).
    pub watched: bool,
    pub favourite: bool,
    /// Episodes not seen yet (series and seasons).
    pub unplayed: Option<u32>,
    /// "12A", "TV-14"…
    pub maturity: Option<String>,
    /// Community rating out of 10.
    pub rating: Option<f32>,
    /// When it came out or was added (ISO 8601), for grids sorted by date.
    pub date: Option<String>,
    /// An album's or song's artist.
    pub artist: Option<String>,
    /// That artist's id, for their other albums.
    pub artist_id: Option<String>,
    pub genres: Vec<String>,
    /// A library's kind ("movies", "tvshows", "music"…).
    pub collection: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub title: String,
    pub cards: Vec<Card>,
}

/// A picture somewhere on the server: whose it is, which kind, its tag.
#[derive(Clone, Copy)]
struct Pic<'a> {
    owner: &'a str,
    kind: &'static str,
    tag: &'a str,
}

impl Pic<'_> {
    fn url(&self, base: &str, width: u32) -> String {
        image_url(base, self.owner, self.kind, self.tag, px(width))
    }
}

impl Card {
    /// A card for anything the screens show, or `None` for kinds they don't.
    pub fn from_item(item: &Item, base: &str) -> Option<Card> {
        let kind = Kind::from_wire(&item.kind)?;
        let own = |image_kind: &'static str| item.tag(image_kind).map(|tag| Pic { owner: &item.id, kind: image_kind, tag });
        let own_backdrop = item.backdrop_image_tags.first().map(|tag| Pic { owner: &item.id, kind: "Backdrop", tag });
        let parent_backdrop = item
            .parent_backdrop_item_id
            .as_deref()
            .zip(item.parent_backdrop_image_tags.first())
            .map(|(owner, tag)| Pic { owner, kind: "Backdrop", tag });
        let parent_thumb =
            item.parent_thumb_item_id.as_deref().zip(item.parent_thumb_image_tag.as_deref()).map(|(owner, tag)| Pic { owner, kind: "Thumb", tag });
        let parent_logo =
            item.parent_logo_item_id.as_deref().zip(item.parent_logo_image_tag.as_deref()).map(|(owner, tag)| Pic { owner, kind: "Logo", tag });
        let series_primary =
            item.series_id.as_deref().zip(item.series_primary_image_tag.as_deref()).map(|(owner, tag)| Pic { owner, kind: "Primary", tag });
        let album_primary =
            item.album_id.as_deref().zip(item.album_primary_image_tag.as_deref()).map(|(owner, tag)| Pic { owner, kind: "Primary", tag });

        // the chains: first choice first
        let (image, poster) = match kind {
            Kind::Episode => (own("Primary").or(parent_thumb).or(parent_backdrop), series_primary),
            Kind::Season => (own("Thumb").or(parent_backdrop), own("Primary").or(series_primary)),
            Kind::Song => (own("Primary").or(album_primary), own("Primary").or(album_primary)),
            Kind::Album | Kind::Artist | Kind::Playlist => (own("Primary"), own("Primary")),
            _ => (own("Thumb").or(own_backdrop).or(own("Primary")), own("Primary")),
        };
        let backdrop = own_backdrop.or(parent_backdrop);
        let logo = own("Logo").or(parent_logo);
        let blur_of = |pic: &Option<Pic>| {
            let pic = pic.as_ref()?;
            if pic.owner == item.id { item.blur_hash(pic.kind, pic.tag).map(String::from) } else { None }
        };
        let blur = blur_of(&poster).or_else(|| blur_of(&image));

        let user = item.user_data.clone().unwrap_or_default();
        let duration_secs = item.run_time_ticks.map(|ticks| (ticks / 10_000_000).max(0) as u32).unwrap_or(0);
        let progress = user.played_percentage.map(|p| (p / 100.0).clamp(0.0, 1.0) as f32).filter(|p| *p > 0.0);
        let episode = match kind {
            Kind::Episode => Some(EpisodeInfo {
                season: item.parent_index_number.unwrap_or(0),
                season_id: item.season_id.clone().unwrap_or_default(),
                number: item.index_number.map(|n| n.to_string()).unwrap_or_default(),
                name: item.name.clone(),
                duration_secs,
            }),
            Kind::Movie | Kind::Song | Kind::Video => {
                Some(EpisodeInfo { name: item.name.clone(), duration_secs, number: item.index_number.map(|n| n.to_string()).unwrap_or_default(), ..Default::default() })
            }
            _ => None,
        };
        let title = match kind {
            Kind::Episode => item.series_name.clone().unwrap_or_else(|| item.name.clone()),
            _ => item.name.clone(),
        };
        Some(Card {
            id: item.id.clone(),
            kind,
            title,
            series_id: item.series_id.clone().or_else(|| (kind == Kind::Series).then(|| item.id.clone())),
            album_id: item.album_id.clone(),
            episode,
            year: item.production_year,
            season_count: (kind == Kind::Series).then_some(item.child_count).flatten(),
            episode_count: match kind {
                Kind::Series => item.recursive_item_count,
                Kind::Season | Kind::Album | Kind::Playlist | Kind::BoxSet => item.child_count,
                _ => None,
            },
            description: item.overview.clone().unwrap_or_default(),
            image: image.map(|pic| pic.url(base, CARD_IMAGE_WIDTH)),
            backdrop: backdrop.map(|pic| pic.url(base, BACKDROP_WIDTH)),
            poster: poster.map(|pic| pic.url(base, POSTER_WIDTH)),
            logo: logo.map(|pic| pic.url(base, LOGO_WIDTH)),
            blur,
            progress: if user.played { Some(1.0) } else { progress },
            watched: user.played,
            favourite: user.is_favorite,
            unplayed: user.unplayed_item_count.filter(|_| matches!(kind, Kind::Series | Kind::Season)),
            maturity: item.official_rating.clone().filter(|r| !r.is_empty()),
            rating: item.community_rating.filter(|r| *r > 0.0),
            date: item.premiere_date.clone().or(item.date_created.clone()),
            artist: item.album_artist.clone().or_else(|| item.album_artists.first().map(|a| a.name.clone())).or_else(|| item.artists.first().cloned()),
            artist_id: item.album_artists.first().map(|a| a.id.clone()),
            genres: item.genres.clone(),
            collection: item.collection_type.clone(),
        })
    }

    /// Cards for every item the screens show, in order.
    /// Cast and crew: the actors first (as Jellyfin lists them), then the director and writers; the role (the
    /// character, or the job) goes in the description.
    pub fn from_people(people: &[crate::dto::Person], base: &str) -> Vec<Card> {
        let rank = |p: &crate::dto::Person| match p.kind.as_deref() {
            Some("Actor") => 0,
            Some("GuestStar") => 1,
            Some("Director") => 2,
            Some("Writer") => 3,
            _ => 4,
        };
        let mut sorted: Vec<&crate::dto::Person> = people.iter().filter(|p| !p.id.is_empty()).collect();
        sorted.sort_by_key(|p| rank(p));
        sorted
            .into_iter()
            .take(40)
            .map(|p| Card {
                id: p.id.clone(),
                kind: Kind::Person,
                title: p.name.clone(),
                description: p
                    .role
                    .clone()
                    .filter(|r| !r.is_empty())
                    .or_else(|| p.kind.clone().filter(|k| k != "Actor"))
                    .unwrap_or_default(),
                poster: p.primary_image_tag.as_deref().map(|tag| crate::client::image_url(base, &p.id, "Primary", tag, 300)),
                ..Default::default()
            })
            .collect()
    }

    pub fn from_items(items: &[Item], base: &str) -> Vec<Card> {
        items.iter().filter_map(|item| Card::from_item(item, base)).collect()
    }
}

/// A season tab on a series page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Season {
    pub id: String,
    pub name: String,
    pub number: Option<u32>,
    pub unplayed: Option<u32>,
}

/// A series' or film's page.
#[derive(Clone, Debug, Default)]
pub struct Show {
    pub card: Card,
    pub seasons: Vec<Season>,
    /// the episode to watch next (with its progress)
    pub up_next: Option<Card>,
    /// cast and crew
    pub people: Vec<Card>,
    /// behind the scenes, trailers
    pub extras: Vec<Card>,
    /// the collection it's in
    pub collection: Option<Card>,
    /// the rest of what the server knows, for the About page
    pub details: Details,
}

/// What the About page lists beside the full synopsis.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub tagline: Option<String>,
    pub original_title: Option<String>,
    pub studios: Vec<String>,
    /// first aired or released (ISO 8601)
    pub premiere: Option<String>,
    /// last aired (a series that's ended)
    pub ended: Option<String>,
    /// "Continuing", "Ended"
    pub status: Option<String>,
    pub runtime_mins: Option<u32>,
}

impl Details {
    pub fn from_item(item: &Item) -> Details {
        Details {
            tagline: item.taglines.first().cloned().filter(|t| !t.is_empty()),
            original_title: item.original_title.clone().filter(|t| !t.is_empty() && *t != item.name),
            studios: item.studios.iter().map(|s| s.name.clone()).filter(|n| !n.is_empty()).collect(),
            premiere: item.premiere_date.clone(),
            ended: item.end_date.clone(),
            status: item.status.clone().filter(|s| !s.is_empty()),
            runtime_mins: item.run_time_ticks.filter(|t| *t > 0).map(|t| (t / 600_000_000) as u32),
        }
    }
}

/// A track on an album page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub id: String,
    pub name: String,
    pub number: Option<u32>,
    pub disc: Option<u32>,
    pub duration_secs: u32,
    pub artist: Option<String>,
    pub favourite: bool,
    /// "FLAC", "MP3"…
    pub container: Option<String>,
}

impl Track {
    pub fn from_item(item: &Item) -> Track {
        Track {
            id: item.id.clone(),
            name: item.name.clone(),
            number: item.index_number,
            disc: item.parent_index_number,
            duration_secs: item.run_time_ticks.map(|ticks| (ticks / 10_000_000).max(0) as u32).unwrap_or(0),
            artist: item.artists.first().cloned().or(item.album_artist.clone()),
            favourite: item.user_data.as_ref().is_some_and(|u| u.is_favorite),
            container: item.container.as_ref().map(|c| c.to_ascii_uppercase()),
        }
    }
}

/// An album's page.
#[derive(Clone, Debug, Default)]
pub struct Album {
    pub card: Card,
    pub tracks: Vec<Track>,
}

/// "3:58", "1:02:05".
pub fn clock(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::Item;

    const BASE: &str = "http://nas:8096";

    fn item(json: &str) -> Item {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn an_episode_without_a_still_falls_back_to_its_series_art() {
        let card = Card::from_item(
            &item(r#"{"Id":"e1","Type":"Episode","Name":"Pilot","SeriesName":"Low Tide","SeriesId":"s1",
                     "IndexNumber":1,"ParentIndexNumber":2,"ParentThumbItemId":"s1","ParentThumbImageTag":"th",
                     "ParentBackdropItemId":"s1","ParentBackdropImageTags":["bd"],"ParentLogoItemId":"s1",
                     "ParentLogoImageTag":"lg","SeriesPrimaryImageTag":"sp","RunTimeTicks":14400000000}"#),
            BASE,
        )
        .unwrap();
        assert_eq!(card.title, "Low Tide", "an episode card is titled by its series");
        assert!(card.image.as_deref().unwrap().contains("/Items/s1/Images/Thumb?tag=th"));
        assert!(card.backdrop.as_deref().unwrap().contains("/Items/s1/Images/Backdrop/0?tag=bd"));
        assert!(card.logo.as_deref().unwrap().contains("/Items/s1/Images/Logo?tag=lg"));
        assert!(card.poster.as_deref().unwrap().contains("/Items/s1/Images/Primary?tag=sp"));
        let episode = card.episode.unwrap();
        assert_eq!((episode.season, episode.number.as_str(), episode.duration_secs), (2, "1", 1440));
    }

    #[test]
    fn a_film_prefers_its_thumb_then_its_backdrop_for_cards() {
        let with_thumb = Card::from_item(&item(r#"{"Id":"m","Type":"Movie","ImageTags":{"Thumb":"t","Primary":"p"},"BackdropImageTags":["b"]}"#), BASE).unwrap();
        assert!(with_thumb.image.unwrap().contains("Images/Thumb?tag=t"));
        let without = Card::from_item(&item(r#"{"Id":"m","Type":"Movie","ImageTags":{"Primary":"p"},"BackdropImageTags":["b"]}"#), BASE).unwrap();
        assert!(without.image.unwrap().contains("Images/Backdrop/0?tag=b"));
        let bare = Card::from_item(&item(r#"{"Id":"m","Type":"Movie","ImageTags":{"Primary":"p"}}"#), BASE).unwrap();
        assert!(bare.image.unwrap().contains("Images/Primary?tag=p"));
    }

    #[test]
    fn a_song_without_its_own_cover_uses_its_albums() {
        let card = Card::from_item(
            &item(r#"{"Id":"t","Type":"Audio","Name":"Marram Grass","AlbumId":"al","AlbumPrimaryImageTag":"c","AlbumArtist":"The Marram Collective"}"#),
            BASE,
        )
        .unwrap();
        assert!(card.poster.unwrap().contains("/Items/al/Images/Primary?tag=c"));
        assert_eq!(card.artist.as_deref(), Some("The Marram Collective"));
        assert!(card.kind.is_music());
    }

    #[test]
    fn progress_comes_from_user_data_and_played_means_done() {
        let half = Card::from_item(&item(r#"{"Id":"m","Type":"Movie","UserData":{"PlayedPercentage":50.0}}"#), BASE).unwrap();
        assert_eq!(half.progress, Some(0.5));
        let done = Card::from_item(&item(r#"{"Id":"m","Type":"Movie","UserData":{"Played":true}}"#), BASE).unwrap();
        assert!(done.watched);
        assert_eq!(done.progress, Some(1.0));
        let series = Card::from_item(&item(r#"{"Id":"s","Type":"Series","UserData":{"UnplayedItemCount":3}}"#), BASE).unwrap();
        assert_eq!(series.unplayed, Some(3));
    }

    #[test]
    fn kinds_the_screens_dont_show_are_dropped() {
        assert!(Card::from_item(&item(r#"{"Id":"x","Type":"Person"}"#), BASE).is_none());
    }

    #[test]
    fn clocks() {
        assert_eq!(clock(238), "3:58");
        assert_eq!(clock(3725), "1:02:05");
    }
}
