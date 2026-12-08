//! Jellyfin's JSON as it comes over the wire: only the fields Kipper reads, everything optional, so a server a
//! version ahead (or behind) that adds or drops a field still parses. PascalCase as Jellyfin writes it.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// `GET /System/Info/Public`: no sign-in needed.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PublicSystemInfo {
    pub server_name: String,
    pub version: String,
    pub id: String,
    pub local_address: Option<String>,
}

/// A user as the sign-in screen and `/Users/Me` see them.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UserDto {
    pub id: String,
    pub name: String,
    pub server_id: Option<String>,
    pub primary_image_tag: Option<String>,
    pub has_password: Option<bool>,
}

/// What a successful sign-in returns.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AuthenticationResult {
    pub user: UserDto,
    pub access_token: String,
    pub server_id: String,
}

/// A Quick Connect request: the code to show, and the secret to poll with.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct QuickConnectResult {
    pub authenticated: bool,
    pub secret: String,
    pub code: String,
}

/// A page of items.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct QueryResult {
    pub items: Vec<Item>,
    pub total_record_count: usize,
    pub start_index: usize,
}

/// A user's state on an item.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UserData {
    pub played_percentage: Option<f64>,
    pub playback_position_ticks: i64,
    pub played: bool,
    pub is_favorite: bool,
    pub unplayed_item_count: Option<u32>,
}

/// A name with an id (album artists, studios).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct NameId {
    pub name: String,
    pub id: String,
}

/// Someone in the cast or crew.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Person {
    pub name: String,
    pub id: String,
    /// the character played, or the job ("Director")
    pub role: Option<String>,
    /// "Actor", "Director", "Writer", "Producer", "GuestStar"…
    #[serde(rename = "Type")]
    pub kind: Option<String>,
    pub primary_image_tag: Option<String>,
}

/// Jellyfin's `BaseItemDto`, cut down to what the screens draw.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Item {
    pub id: String,
    pub name: String,
    /// "Movie", "Series", "Season", "Episode", "MusicAlbum", "MusicArtist", "Audio", "BoxSet", "Playlist",
    /// "CollectionFolder", "UserView", "Folder", "Video"…
    #[serde(rename = "Type")]
    pub kind: String,
    /// a library's kind: "movies", "tvshows", "music", "boxsets", "playlists", "homevideos"…
    pub collection_type: Option<String>,
    pub overview: Option<String>,
    pub production_year: Option<u32>,
    pub premiere_date: Option<String>,
    pub date_created: Option<String>,
    pub end_date: Option<String>,
    pub official_rating: Option<String>,
    pub community_rating: Option<f32>,
    pub run_time_ticks: Option<i64>,
    /// "flac", "mp3", "mkv"…
    pub container: Option<String>,
    /// trickplay sheets, by media source, then by thumbnail width
    pub trickplay: Option<std::collections::HashMap<String, std::collections::HashMap<String, TrickplayInfo>>>,
    /// an episode's number, a track's number
    pub index_number: Option<u32>,
    /// an episode's season number, a track's disc
    pub parent_index_number: Option<u32>,
    pub series_name: Option<String>,
    pub series_id: Option<String>,
    pub season_id: Option<String>,
    pub season_name: Option<String>,
    pub album: Option<String>,
    pub album_id: Option<String>,
    pub album_artist: Option<String>,
    pub album_artists: Vec<NameId>,
    pub artists: Vec<String>,
    /// a series' seasons, a season's episodes, an album's tracks, a box set's items
    pub child_count: Option<u32>,
    pub recursive_item_count: Option<u32>,
    pub genres: Vec<String>,
    pub status: Option<String>,
    pub user_data: Option<UserData>,
    pub primary_image_aspect_ratio: Option<f64>,
    /// image type ("Primary", "Logo", "Thumb", "Banner", "Art", "Disc") -> tag
    pub image_tags: HashMap<String, String>,
    pub backdrop_image_tags: Vec<String>,
    /// image type -> tag -> BlurHash
    pub image_blur_hashes: HashMap<String, HashMap<String, String>>,
    pub parent_backdrop_item_id: Option<String>,
    pub parent_backdrop_image_tags: Vec<String>,
    pub parent_logo_item_id: Option<String>,
    pub parent_logo_image_tag: Option<String>,
    pub parent_thumb_item_id: Option<String>,
    pub parent_thumb_image_tag: Option<String>,
    pub series_primary_image_tag: Option<String>,
    pub album_primary_image_tag: Option<String>,
    /// cast and crew (only when asked for)
    pub people: Vec<Person>,
    pub studios: Vec<NameId>,
    pub taglines: Vec<String>,
    pub original_title: Option<String>,
}

impl Item {
    /// The tag of an image type the item has itself.
    pub fn tag(&self, kind: &str) -> Option<&str> {
        self.image_tags.get(kind).map(String::as_str)
    }

    /// The BlurHash of an image, when the server sent one.
    pub fn blur_hash(&self, kind: &str, tag: &str) -> Option<&str> {
        self.image_blur_hashes.get(kind)?.get(tag).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An episode as 10.10 sends it, trimmed: the fields Kipper reads, plus some it doesn't.
    const EPISODE: &str = r#"{
        "Name": "The Causeway", "ServerId": "s1", "Id": "e4", "Type": "Episode", "IndexNumber": 4,
        "ParentIndexNumber": 1, "SeriesName": "Low Tide", "SeriesId": "lt", "SeasonId": "lt-s1",
        "RunTimeTicks": 14400000000, "ImageTags": {"Primary": "p1"}, "BackdropImageTags": [],
        "ParentBackdropItemId": "lt", "ParentBackdropImageTags": ["b1"], "ParentLogoItemId": "lt",
        "ParentLogoImageTag": "l1", "SeriesPrimaryImageTag": "sp",
        "ImageBlurHashes": {"Primary": {"p1": "LEHV6nWB2yk8pyo0adR*.7kCMdnj"}},
        "UserData": {"PlayedPercentage": 62.5, "PlaybackPositionTicks": 9000000000, "PlayCount": 0,
                     "IsFavorite": false, "Played": false, "Key": "x"},
        "SomethingNew": {"In": "a later server"}
    }"#;

    #[test]
    fn an_episode_parses_and_unknown_fields_are_ignored() {
        let item: Item = serde_json::from_str(EPISODE).unwrap();
        assert_eq!(item.kind, "Episode");
        assert_eq!(item.index_number, Some(4));
        assert_eq!(item.series_id.as_deref(), Some("lt"));
        assert_eq!(item.tag("Primary"), Some("p1"));
        assert_eq!(item.blur_hash("Primary", "p1"), Some("LEHV6nWB2yk8pyo0adR*.7kCMdnj"));
        assert_eq!(item.user_data.unwrap().played_percentage, Some(62.5));
    }

    #[test]
    fn a_nearly_empty_item_still_parses() {
        let item: Item = serde_json::from_str(r#"{"Id":"x","Type":"Folder"}"#).unwrap();
        assert!(item.name.is_empty());
        assert!(item.image_tags.is_empty());
    }
}

/// One size of an item's trickplay thumbnails: sheets of `tile_width` × `tile_height` thumbnails, one every
/// `interval` ms.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct TrickplayInfo {
    pub width: u32,
    pub height: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub thumbnail_count: u32,
    pub interval: u32,
}
