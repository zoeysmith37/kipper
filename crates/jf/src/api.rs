//! What the worker asks for, in the screens' terms: the home's rows, a page of a grid, a series' page, an album.
//! Behind it is either a real server ([`Backend::Server`]) or the built-in demo library ([`Backend::Demo`]), which
//! answers the same calls with made-up items and pictures, so every screen can be seen without a server.

use anyhow::Result;

use crate::client::{Client, ItemQuery};
use crate::demo;
use crate::model::{Album, Card, Details, Kind, Season, Show, Track};

/// The rows of the home, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum RowSpec {
    ContinueWatching,
    NextUp,
    /// the user's libraries, as cards
    Libraries,
    /// the newest in one library
    Latest { library_id: String, name: String, collection: Option<String> },
}

impl RowSpec {
    /// What the row is called in settings (its place and whether it's shown): the same from one run to the next.
    pub fn key(&self) -> String {
        match self {
            RowSpec::ContinueWatching => "continue".into(),
            RowSpec::NextUp => "next-up".into(),
            RowSpec::Libraries => "libraries".into(),
            RowSpec::Latest { library_id, .. } => format!("latest:{library_id}"),
        }
    }

    /// The row's title: ours for the rows we name, the library's for the others.
    pub fn title(&self) -> String {
        match self {
            RowSpec::ContinueWatching => "Continue watching".into(),
            RowSpec::NextUp => "Next up".into(),
            RowSpec::Libraries => "My libraries".into(),
            RowSpec::Latest { name, .. } => format!("Latest in {name}"),
        }
    }
}

/// How a grid is sorted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    DateAdded,
    Released,
    Rating,
    Random,
}

impl Sort {
    fn wire(self) -> (&'static str, bool) {
        match self {
            Sort::Name => ("SortName", false),
            Sort::DateAdded => ("DateCreated,SortName", true),
            Sort::Released => ("PremiereDate,ProductionYear,SortName", true),
            Sort::Rating => ("CommunityRating,SortName", true),
            Sort::Random => ("Random", false),
        }
    }
}

/// What a grid shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Browse {
    /// "Movie", "Series", "MusicAlbum"…; empty for everything a parent holds
    pub types: String,
    /// one library or collection, else all of them
    pub parent: Option<String>,
    pub sort: Sort,
    pub unwatched_only: bool,
    pub favourites_only: bool,
    pub search: Option<String>,
    /// an artist's albums
    pub artist: Option<String>,
    /// what someone was in
    pub person: Option<String>,
    /// one genre
    pub genre: Option<String>,
    /// names from this letter on
    pub name_from: Option<String>,
    /// names before this letter (the A–Z rail counts these to find where a letter starts)
    pub name_before: Option<String>,
    /// look through everything under the parent (a library), not just its top level (a collection)
    pub recursive: bool,
}

impl Browse {
    fn query(&self, start: usize, count: usize) -> ItemQuery {
        let (sort_by, descending) = self.sort.wire();
        let mut filters = Vec::new();
        if self.unwatched_only {
            filters.push("IsUnplayed");
        }
        if self.favourites_only {
            filters.push("IsFavorite");
        }
        ItemQuery {
            parent_id: self.parent.clone(),
            include_item_types: Some(self.types.clone()).filter(|t| !t.is_empty()),
            recursive: self.recursive,
            sort_by: Some(sort_by.into()),
            descending,
            filters: Some(filters.join(",")).filter(|f| !f.is_empty()),
            search_term: self.search.clone().filter(|s| !s.trim().is_empty()),
            artist_ids: self.artist.clone(),
            person_ids: self.person.clone(),
            genres: self.genre.clone(),
            name_from: self.name_from.clone(),
            name_before: self.name_before.clone(),
            start_index: start,
            limit: Some(count),
            ..Default::default()
        }
    }
}

/// A page of a grid: its cards, and how many there are in all.
#[derive(Clone, Debug, Default)]
pub struct Page {
    pub cards: Vec<Card>,
    pub total: usize,
}

/// Where the answers come from.
#[derive(Clone)]
pub enum Backend {
    Server(Client),
    Demo,
}

/// The library kinds whose newest additions get a home row.
const LATEST_KINDS: [&str; 5] = ["movies", "tvshows", "music", "homevideos", "musicvideos"];

impl Backend {
    pub async fn home(&self) -> Result<Vec<RowSpec>> {
        let views = match self {
            Backend::Server(client) => Card::from_items(&client.views().await?, &client.base),
            Backend::Demo => demo::libraries(),
        };
        let mut specs = vec![RowSpec::ContinueWatching, RowSpec::NextUp, RowSpec::Libraries];
        for view in views {
            let kind = view.collection.clone();
            if kind.as_deref().is_none_or(|k| LATEST_KINDS.contains(&k)) {
                specs.push(RowSpec::Latest { library_id: view.id, name: view.title, collection: kind });
            }
        }
        Ok(specs)
    }

    pub async fn row(&self, spec: &RowSpec) -> Result<Vec<Card>> {
        let Backend::Server(client) = self else { return Ok(demo::row(spec)) };
        let base = &client.base;
        Ok(match spec {
            RowSpec::ContinueWatching => Card::from_items(&client.resume(24).await?, base),
            RowSpec::NextUp => Card::from_items(&client.next_up(24).await?, base),
            RowSpec::Libraries => Card::from_items(&client.views().await?, base),
            RowSpec::Latest { library_id, .. } => Card::from_items(&client.latest(library_id, 24).await?, base),
        })
    }

    pub async fn libraries(&self) -> Result<Vec<Card>> {
        match self {
            Backend::Server(client) => Ok(Card::from_items(&client.views().await?, &client.base)),
            Backend::Demo => Ok(demo::libraries()),
        }
    }

    pub async fn genres(&self, types: &str, parent: Option<&str>) -> Result<Vec<String>> {
        match self {
            Backend::Server(client) => client.genres(types, parent).await,
            Backend::Demo => Ok(demo::genres(types)),
        }
    }

    pub async fn grid(&self, browse: &Browse, start: usize, count: usize) -> Result<Page> {
        let Backend::Server(client) = self else { return Ok(demo::grid(browse, start, count)) };
        let result = client.items(&browse.query(start, count)).await?;
        Ok(Page { cards: Card::from_items(&result.items, &client.base), total: result.total_record_count })
    }

    pub async fn similar(&self, id: &str) -> Result<Vec<Card>> {
        match self {
            Backend::Server(client) => Ok(Card::from_items(&client.similar(id, 24).await?, &client.base)),
            Backend::Demo => Ok(demo::similar(id)),
        }
    }

    /// A series' or film's page: the item, its seasons and the episode to watch next.
    pub async fn show(&self, id: &str) -> Result<Show> {
        let Backend::Server(client) = self else { return demo::show(id) };
        let item = client.item(id).await?;
        let card = Card::from_item(&item, &client.base).ok_or_else(|| anyhow::anyhow!("{} can't be shown", item.kind))?;
        let people = Card::from_people(&item.people, &client.base);
        let (extras, collection) = tokio::join!(client.extras(id), self.collection_of(client, id));
        let extras = Card::from_items(&extras.unwrap_or_default(), &client.base);
        if card.kind != Kind::Series {
            return Ok(Show { card, seasons: Vec::new(), up_next: None, people, extras, collection, details: Details::from_item(&item) });
        }
        let (seasons, next) = tokio::join!(client.seasons(id), client.next_up_in(id));
        let seasons = seasons?
            .iter()
            .map(|season| Season {
                id: season.id.clone(),
                name: season.name.clone(),
                number: season.index_number,
                unplayed: season.user_data.as_ref().and_then(|u| u.unplayed_item_count),
            })
            .collect();
        let up_next = next.ok().flatten().and_then(|item| Card::from_item(&item, &client.base));
        Ok(Show { card, seasons, up_next, people, extras, collection, details: Details::from_item(&item) })
    }

    /// The collection (box set) a title is in, if any. Jellyfin can't be asked that directly, so the server's
    /// collections are listed once a session and remembered.
    async fn collection_of(&self, client: &Client, id: &str) -> Option<Card> {
        use std::collections::HashMap;
        use std::sync::Mutex;
        static MEMBERS: Mutex<Option<(String, HashMap<String, Card>)>> = Mutex::new(None);
        let held = MEMBERS.lock().ok()?.as_ref().filter(|(base, _)| *base == client.base).map(|(_, map)| map.get(id).cloned());
        if let Some(found) = held {
            return found;
        }
        let sets = client
            .items(&ItemQuery { include_item_types: Some("BoxSet".into()), recursive: true, limit: Some(200), ..Default::default() })
            .await
            .ok()?;
        // side by side: a server can have a good few collections
        let handles: Vec<_> = sets
            .items
            .iter()
            .map(|set| {
                let (client, query) = (client.clone(), ItemQuery { parent_id: Some(set.id.clone()), limit: Some(500), ..Default::default() });
                tokio::spawn(async move { client.items(&query).await })
            })
            .collect();
        let mut lists = Vec::new();
        for handle in handles {
            lists.push(handle.await.map_err(anyhow::Error::from).and_then(|r| r));
        }
        let mut map = HashMap::new();
        for (set, list) in sets.items.iter().zip(lists) {
            let (Some(card), Ok(list)) = (Card::from_item(set, &client.base), list) else { continue };
            for member in list.items {
                map.entry(member.id).or_insert_with(|| card.clone());
            }
        }
        let found = map.get(id).cloned();
        *MEMBERS.lock().ok()? = Some((client.base.clone(), map));
        found
    }

    pub async fn episodes(&self, series_id: &str, season_id: &str) -> Result<Vec<Card>> {
        match self {
            Backend::Server(client) => Ok(Card::from_items(&client.episodes(series_id, season_id).await?, &client.base)),
            Backend::Demo => Ok(demo::episodes(series_id, season_id)),
        }
    }

    pub async fn album(&self, id: &str) -> Result<Album> {
        let Backend::Server(client) = self else { return demo::album(id) };
        let (item, tracks) = tokio::join!(client.item(id), client.tracks(id));
        let item = item?;
        let card = Card::from_item(&item, &client.base).ok_or_else(|| anyhow::anyhow!("{} isn't an album", item.kind))?;
        // a playlist keeps its own order
        let tracks = if card.kind == Kind::Playlist { client.playlist_tracks(id).await? } else { tracks? };
        Ok(Album { card, tracks: tracks.iter().map(Track::from_item).collect() })
    }

    pub async fn set_favourite(&self, id: &str, on: bool) -> Result<()> {
        match self {
            Backend::Server(client) => client.set_favourite(id, on).await,
            Backend::Demo => Ok(()),
        }
    }

    pub async fn set_played(&self, id: &str, on: bool) -> Result<()> {
        match self {
            Backend::Server(client) => client.set_played(id, on).await,
            Backend::Demo => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grid_query_says_what_it_filters_and_how_it_sorts() {
        let browse = Browse { types: "Series".into(), sort: Sort::DateAdded, unwatched_only: true, favourites_only: true, recursive: true, ..Default::default() };
        let query = browse.query(50, 50);
        assert_eq!(query.include_item_types.as_deref(), Some("Series"));
        assert_eq!(query.filters.as_deref(), Some("IsUnplayed,IsFavorite"));
        assert_eq!(query.sort_by.as_deref(), Some("DateCreated,SortName"));
        assert!(query.descending && query.recursive);
        assert_eq!((query.start_index, query.limit), (50, Some(50)));
        let plain = Browse { search: Some("  ".into()), ..Default::default() }.query(0, 10);
        assert_eq!(plain.filters, None);
        assert_eq!(plain.search_term, None, "a blank search searches for nothing");
    }

    #[test]
    fn the_demo_home_has_a_latest_row_per_library() {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let specs = runtime.block_on(Backend::Demo.home()).unwrap();
        assert_eq!(specs[..3], [RowSpec::ContinueWatching, RowSpec::NextUp, RowSpec::Libraries]);
        assert!(specs.iter().any(|spec| matches!(spec, RowSpec::Latest { name, .. } if name == "Anime")));
        for spec in &specs {
            assert!(!runtime.block_on(Backend::Demo.row(spec)).unwrap().is_empty(), "{spec:?} has cards");
        }
    }
}
