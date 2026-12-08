//! The HTTP side: one [`Client`] per server, carrying the device's identity and, once signed in, the user's token.
//! Every request authenticates with the `Authorization: MediaBrowser …` header, never a query string: 12.0 turned
//! the old `api_key` parameter off by default (PR 15559).

use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::{Method, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::dto::{AuthenticationResult, Item, PublicSystemInfo, QueryResult, QuickConnectResult, UserDto};

/// The client's name, as the server's dashboard shows it.
pub const CLIENT_NAME: &str = "Kipper";

/// Fields list endpoints ask for: what cards, heroes and grids draw. Anything more is bytes the TV parses for
/// nothing (Speed first: ask for less).
pub const LIST_FIELDS: &str = "Overview,PrimaryImageAspectRatio,ChildCount,RecursiveItemCount,Genres,DateCreated";
/// The image types list endpoints include tags for.
const LIST_IMAGES: &str = "Primary,Backdrop,Logo,Thumb";

/// Who this device is: sent with every request, so the server can tell its sessions apart.
#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub version: String,
}

/// A signed-in user on a server.
#[derive(Clone, Debug)]
pub struct Session {
    pub user_id: String,
    pub user_name: String,
    pub token: String,
}

#[derive(Clone)]
pub struct Client {
    pub(crate) http: reqwest::Client,
    /// "http://192.168.1.10:8096", no trailing slash
    pub base: String,
    pub device: Device,
    pub session: Option<Session>,
}

/// What `/Items` returns, and how it's sorted and filtered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemQuery {
    pub parent_id: Option<String>,
    /// "Movie", "Series", "MusicAlbum,MusicArtist"…
    pub include_item_types: Option<String>,
    pub recursive: bool,
    /// "SortName", "DateCreated", "PremiereDate", "CommunityRating", "DatePlayed", "Random"
    pub sort_by: Option<String>,
    pub descending: bool,
    /// "IsUnplayed", "IsFavorite", "IsResumable", "IsPlayed"
    pub filters: Option<String>,
    pub search_term: Option<String>,
    pub genres: Option<String>,
    pub artist_ids: Option<String>,
    /// what someone was in
    pub person_ids: Option<String>,
    /// names from this letter on ("Jump A–Z")
    pub name_from: Option<String>,
    /// names before this letter (to count how far down a letter starts)
    pub name_before: Option<String>,
    pub start_index: usize,
    pub limit: Option<usize>,
}

impl ItemQuery {
    fn params(&self, user_id: &str) -> Vec<(&'static str, String)> {
        let mut out = vec![
            ("userId", user_id.to_string()),
            ("fields", LIST_FIELDS.to_string()),
            ("enableImageTypes", LIST_IMAGES.to_string()),
            ("imageTypeLimit", "1".to_string()),
            ("enableUserData", "true".to_string()),
            ("startIndex", self.start_index.to_string()),
            // 12.0 changed when /Items recurses: say it every time rather than lean on a default
            ("recursive", self.recursive.to_string()),
        ];
        let mut add = |key, value: &Option<String>| {
            if let Some(value) = value.as_ref().filter(|v| !v.is_empty()) {
                out.push((key, value.clone()));
            }
        };
        add("parentId", &self.parent_id);
        add("includeItemTypes", &self.include_item_types);
        add("sortBy", &self.sort_by);
        add("filters", &self.filters);
        add("searchTerm", &self.search_term);
        add("genres", &self.genres);
        add("artistIds", &self.artist_ids);
        add("personIds", &self.person_ids);
        add("nameStartsWithOrGreater", &self.name_from);
        add("nameLessThan", &self.name_before);
        if self.sort_by.is_some() {
            out.push(("sortOrder", if self.descending { "Descending" } else { "Ascending" }.to_string()));
        }
        if let Some(limit) = self.limit {
            out.push(("limit", limit.to_string()));
        }
        out
    }
}

/// A server's address as typed: a scheme added when there's none, the trailing slash dropped.
pub fn normalize_address(typed: &str) -> String {
    let typed = typed.trim().trim_end_matches('/');
    if typed.starts_with("http://") || typed.starts_with("https://") {
        typed.to_string()
    } else {
        format!("http://{typed}")
    }
}

/// Addresses worth trying for what was typed, likeliest first. With no port, Jellyfin's default (8096) comes first,
/// then HTTPS and plain HTTP as typed (a reverse proxy). With no scheme but a port, HTTP, then HTTPS on that port.
pub fn candidate_addresses(typed: &str) -> Vec<String> {
    let typed = typed.trim().trim_end_matches('/');
    if typed.starts_with("http://") || typed.starts_with("https://") {
        let has_port = typed.split("://").nth(1).and_then(|h| h.split('/').next()).is_some_and(has_port);
        if has_port || typed.starts_with("https://") {
            return vec![typed.to_string()];
        }
    }
    let rest = typed.trim_start_matches("http://");
    let (authority, path) = rest.split_once('/').map_or((rest, String::new()), |(a, p)| (a, format!("/{p}")));
    if has_port(authority) {
        return vec![format!("http://{authority}{path}"), format!("https://{authority}{path}")];
    }
    vec![format!("http://{authority}:8096{path}"), format!("https://{authority}{path}"), format!("http://{authority}{path}")]
}

fn has_port(authority: &str) -> bool {
    authority.rsplit_once(':').is_some_and(|(_, port)| port.parse::<u16>().is_ok())
}

/// A value safe inside the header's quotes.
fn quoted(value: &str) -> String {
    value.chars().filter(|c| *c != '"' && *c != '\n' && *c != '\r').collect()
}

impl Client {
    pub fn new(base: &str, device: Device) -> Result<Client> {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .context("http client")?;
        Ok(Client { http, base: normalize_address(base), device, session: None })
    }

    pub fn with_session(mut self, session: Session) -> Client {
        self.session = Some(session);
        self
    }

    /// The `Authorization` header: the device always, the token once signed in.
    pub fn auth_header(&self) -> String {
        let mut header = format!(
            "MediaBrowser Client=\"{}\", Device=\"{}\", DeviceId=\"{}\", Version=\"{}\"",
            CLIENT_NAME,
            quoted(&self.device.name),
            quoted(&self.device.id),
            quoted(&self.device.version)
        );
        if let Some(session) = &self.session {
            header.push_str(&format!(", Token=\"{}\"", quoted(&session.token)));
        }
        header
    }

    pub(crate) fn user_id(&self) -> Result<&str> {
        Ok(&self.session.as_ref().context("not signed in")?.user_id)
    }

    pub(crate) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, format!("{}{}", self.base, path)).header("Authorization", self.auth_header())
    }

    pub(crate) async fn send<T: DeserializeOwned>(&self, request: RequestBuilder) -> Result<T> {
        let response = request.send().await?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            bail!(Unauthorized);
        }
        let response = response.error_for_status()?;
        Ok(response.json().await?)
    }

    pub(crate) async fn send_empty(&self, request: RequestBuilder) -> Result<()> {
        let response = request.send().await?;
        if response.status() == StatusCode::UNAUTHORIZED {
            bail!(Unauthorized);
        }
        response.error_for_status()?;
        Ok(())
    }

    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Result<T> {
        self.send(self.request(Method::GET, path).query(query)).await
    }

    // ---- before signing in ----

    pub async fn public_info(&self) -> Result<PublicSystemInfo> {
        self.get("/System/Info/Public", &[]).await
    }

    pub async fn public_users(&self) -> Result<Vec<UserDto>> {
        self.get("/Users/Public", &[]).await
    }

    pub async fn authenticate_by_name(&self, name: &str, password: &str) -> Result<Session> {
        let request = self.request(Method::POST, "/Users/AuthenticateByName").json(&json!({ "Username": name, "Pw": password }));
        let result: AuthenticationResult = self.send(request).await?;
        Ok(Session { user_id: result.user.id, user_name: result.user.name, token: result.access_token })
    }

    pub async fn quick_connect_enabled(&self) -> Result<bool> {
        self.get("/QuickConnect/Enabled", &[]).await
    }

    /// A Quick Connect code: `POST`, as 12.0 requires (it removed the `GET`), falling back to `GET` for servers from
    /// before the `POST` form.
    pub async fn quick_connect_initiate(&self) -> Result<QuickConnectResult> {
        let response = self.request(Method::POST, "/QuickConnect/Initiate").send().await?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND || status == StatusCode::METHOD_NOT_ALLOWED {
            return self.get("/QuickConnect/Initiate", &[]).await;
        }
        if status == StatusCode::UNAUTHORIZED {
            bail!("Quick Connect is turned off on this server");
        }
        Ok(response.error_for_status()?.json().await?)
    }

    pub async fn quick_connect_poll(&self, secret: &str) -> Result<QuickConnectResult> {
        self.get("/QuickConnect/Connect", &[("secret", secret.to_string())]).await
    }

    pub async fn authenticate_with_quick_connect(&self, secret: &str) -> Result<Session> {
        let request = self.request(Method::POST, "/Users/AuthenticateWithQuickConnect").json(&json!({ "Secret": secret }));
        let result: AuthenticationResult = self.send(request).await?;
        Ok(Session { user_id: result.user.id, user_name: result.user.name, token: result.access_token })
    }

    // ---- signed in ----

    pub async fn me(&self) -> Result<UserDto> {
        self.get("/Users/Me", &[]).await
    }

    /// Tells the server what this client can do, so its dashboard lists the session properly.
    pub async fn report_capabilities(&self) -> Result<()> {
        let body = json!({ "PlayableMediaTypes": ["Audio", "Video"], "SupportedCommands": [], "SupportsMediaControl": false });
        self.send_empty(self.request(Method::POST, "/Sessions/Capabilities/Full").json(&body)).await
    }

    /// The user's libraries.
    /// The genres among `types` under `parent` (a library), by name.
    pub async fn genres(&self, types: &str, parent: Option<&str>) -> Result<Vec<String>> {
        let mut params = vec![("userId", self.user_id()?.to_string()), ("sortBy", "SortName".to_string()), ("includeItemTypes", types.to_string())];
        if let Some(parent) = parent {
            params.push(("parentId", parent.to_string()));
        }
        let result: QueryResult = self.get("/Genres", &params).await?;
        Ok(result.items.into_iter().map(|item| item.name).filter(|n| !n.is_empty()).collect())
    }

    pub async fn views(&self) -> Result<Vec<Item>> {
        let result: QueryResult = self.get("/UserViews", &[("userId", self.user_id()?.to_string())]).await?;
        Ok(result.items)
    }

    fn list_params(&self, limit: usize) -> Result<Vec<(&'static str, String)>> {
        Ok(vec![
            ("userId", self.user_id()?.to_string()),
            ("fields", LIST_FIELDS.to_string()),
            ("enableImageTypes", LIST_IMAGES.to_string()),
            ("imageTypeLimit", "1".to_string()),
            ("enableUserData", "true".to_string()),
            ("limit", limit.to_string()),
        ])
    }

    /// Continue Watching: video started and not finished.
    pub async fn resume(&self, limit: usize) -> Result<Vec<Item>> {
        let mut params = self.list_params(limit)?;
        params.push(("mediaTypes", "Video".to_string()));
        let result: QueryResult = self.get("/UserItems/Resume", &params).await?;
        Ok(result.items)
    }

    pub async fn next_up(&self, limit: usize) -> Result<Vec<Item>> {
        let mut params = self.list_params(limit)?;
        params.push(("enableResumable", "false".to_string()));
        let result: QueryResult = self.get("/Shows/NextUp", &params).await?;
        Ok(result.items)
    }

    /// The newest additions to a library (episodes grouped into their series).
    pub async fn latest(&self, parent_id: &str, limit: usize) -> Result<Vec<Item>> {
        let mut params = self.list_params(limit)?;
        params.push(("parentId", parent_id.to_string()));
        params.push(("groupItems", "true".to_string()));
        self.get("/Items/Latest", &params).await
    }

    pub async fn items(&self, query: &ItemQuery) -> Result<QueryResult> {
        self.get("/Items", &query.params(self.user_id()?)).await
    }

    pub async fn item(&self, id: &str) -> Result<Item> {
        let params = [("userId", self.user_id()?.to_string()), ("fields", format!("{LIST_FIELDS},Status,Trickplay,People,Studios,Taglines,OriginalTitle"))];
        self.get(&format!("/Items/{id}"), &params).await
    }

    /// Behind the scenes, interviews and the like, then trailers.
    pub async fn extras(&self, id: &str) -> Result<Vec<Item>> {
        let params = [("userId", self.user_id()?.to_string())];
        let (features_path, trailers_path) = (format!("/Items/{id}/SpecialFeatures"), format!("/Items/{id}/LocalTrailers"));
        let (features, trailers) =
            tokio::join!(self.get::<Vec<Item>>(&features_path, &params), self.get::<Vec<Item>>(&trailers_path, &params));
        let mut out = features.unwrap_or_default();
        out.extend(trailers.unwrap_or_default());
        Ok(out)
    }

    pub async fn seasons(&self, series_id: &str) -> Result<Vec<Item>> {
        let params = [("userId", self.user_id()?.to_string()), ("enableUserData", "true".to_string())];
        let result: QueryResult = self.get(&format!("/Shows/{series_id}/Seasons"), &params).await?;
        Ok(result.items)
    }

    pub async fn episodes(&self, series_id: &str, season_id: &str) -> Result<Vec<Item>> {
        let params = [
            ("userId", self.user_id()?.to_string()),
            ("seasonId", season_id.to_string()),
            ("fields", "Overview".to_string()),
            ("enableUserData", "true".to_string()),
            ("enableImageTypes", "Primary,Thumb".to_string()),
        ];
        let result: QueryResult = self.get(&format!("/Shows/{series_id}/Episodes"), &params).await?;
        Ok(result.items)
    }

    /// The episode to watch next in one series.
    pub async fn next_up_in(&self, series_id: &str) -> Result<Option<Item>> {
        let mut params = self.list_params(1)?;
        params.push(("seriesId", series_id.to_string()));
        let result: QueryResult = self.get("/Shows/NextUp", &params).await?;
        Ok(result.items.into_iter().next())
    }

    pub async fn similar(&self, id: &str, limit: usize) -> Result<Vec<Item>> {
        let result: QueryResult = self.get(&format!("/Items/{id}/Similar"), &self.list_params(limit)?).await?;
        Ok(result.items)
    }

    /// An album's tracks, in disc and track order.
    pub async fn tracks(&self, album_id: &str) -> Result<Vec<Item>> {
        let query = ItemQuery {
            parent_id: Some(album_id.to_string()),
            include_item_types: Some("Audio".into()),
            recursive: true,
            sort_by: Some("ParentIndexNumber,IndexNumber,SortName".into()),
            ..Default::default()
        };
        Ok(self.items(&query).await?.items)
    }

    /// The user's playlists of music.
    pub async fn playlists(&self) -> Result<Vec<Item>> {
        let query = ItemQuery { include_item_types: Some("Playlist".into()), recursive: true, sort_by: Some("SortName".into()), limit: Some(200), ..Default::default() };
        Ok(self.items(&query).await?.items)
    }

    /// A playlist's items, in its own order.
    pub async fn playlist_tracks(&self, id: &str) -> Result<Vec<Item>> {
        let query = ItemQuery { parent_id: Some(id.into()), include_item_types: Some("Audio".into()), ..Default::default() };
        Ok(self.items(&query).await?.items)
    }

    pub async fn add_to_playlist(&self, playlist_id: &str, item_id: &str) -> Result<()> {
        let path = format!("/Playlists/{playlist_id}/Items?ids={item_id}&userId={}", self.user_id()?);
        self.send_empty(self.request(Method::POST, &path)).await
    }

    pub async fn set_favourite(&self, id: &str, on: bool) -> Result<()> {
        let method = if on { Method::POST } else { Method::DELETE };
        let path = format!("/UserFavoriteItems/{id}?userId={}", self.user_id()?);
        self.send_empty(self.request(method, &path)).await
    }

    pub async fn set_played(&self, id: &str, on: bool) -> Result<()> {
        let method = if on { Method::POST } else { Method::DELETE };
        let path = format!("/UserPlayedItems/{id}?userId={}", self.user_id()?);
        self.send_empty(self.request(method, &path)).await
    }

    // ---- pictures ----

    /// An image's address at the width it's drawn (`fillWidth`), keyed by its tag: a new tag is a new picture, so a
    /// cached file never needs checking again.
    pub fn image_url(&self, item_id: &str, kind: &str, tag: &str, width: u32) -> String {
        image_url(&self.base, item_id, kind, tag, width)
    }

    pub fn user_image_url(&self, user_id: &str, tag: &str, width: u32) -> String {
        format!("{}/Users/{user_id}/Images/Primary?tag={tag}&fillWidth={width}&quality=90", self.base)
    }
}

/// An image's address on `base` (see [`Client::image_url`]). Backdrops are indexed: the first one is asked for.
pub fn image_url(base: &str, item_id: &str, kind: &str, tag: &str, width: u32) -> String {
    let kind_path = if kind == "Backdrop" { "Backdrop/0".to_string() } else { kind.to_string() };
    format!("{base}/Items/{item_id}/Images/{kind_path}?tag={tag}&fillWidth={width}&quality=90")
}

/// The server turned the token down: signed out elsewhere, or the token was revoked.
#[derive(Debug)]
pub struct Unauthorized;

impl std::fmt::Display for Unauthorized {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the server signed this device out")
    }
}

impl std::error::Error for Unauthorized {}

/// A server found on the LAN.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub address: String,
    pub id: String,
}

/// Asks the LAN for Jellyfin servers: a UDP broadcast of `who is JellyfinServer?` to port 7359, and every answer
/// within `wait`.
pub async fn discover(wait: Duration) -> Result<Vec<Found>> {
    let socket = tokio::net::UdpSocket::bind("0.0.0.0:0").await?;
    socket.set_broadcast(true)?;
    socket.send_to(b"who is JellyfinServer?", "255.255.255.255:7359").await?;
    let mut found = Vec::new();
    let deadline = tokio::time::Instant::now() + wait;
    let mut buffer = [0u8; 2048];
    while let Ok(Ok((len, _))) = tokio::time::timeout_at(deadline, socket.recv_from(&mut buffer)).await {
        if let Some(server) = parse_discovery(&buffer[..len])
            && !found.iter().any(|f: &Found| f.id == server.id)
        {
            found.push(server);
        }
    }
    Ok(found)
}

fn parse_discovery(bytes: &[u8]) -> Option<Found> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let s = |key: &str| value.get(key).and_then(Value::as_str).map(String::from);
    Some(Found { name: s("Name").unwrap_or_default(), address: s("Address")?, id: s("Id").unwrap_or_default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> Device {
        Device { id: "dev-1".into(), name: "LG \"OLED\"".into(), version: "0.1.0".into() }
    }

    #[test]
    fn addresses_get_a_scheme_and_lose_the_slash() {
        assert_eq!(normalize_address("192.168.1.10:8096/"), "http://192.168.1.10:8096");
        assert_eq!(normalize_address(" https://jf.example.org "), "https://jf.example.org");
    }

    #[test]
    fn an_address_without_a_port_is_also_tried_on_8096() {
        assert_eq!(candidate_addresses("nas.local"), ["http://nas.local:8096", "https://nas.local", "http://nas.local"]);
        assert_eq!(candidate_addresses("192.168.1.10/"), ["http://192.168.1.10:8096", "https://192.168.1.10", "http://192.168.1.10"]);
        assert_eq!(candidate_addresses("nas.local:8920"), ["http://nas.local:8920", "https://nas.local:8920"]);
        assert_eq!(candidate_addresses("http://nas.local:8096"), ["http://nas.local:8096"]);
        assert_eq!(candidate_addresses("https://jf.example.org"), ["https://jf.example.org"]);
        assert_eq!(candidate_addresses("http://box/jellyfin"), ["http://box:8096/jellyfin", "https://box/jellyfin", "http://box/jellyfin"]);
    }

    #[test]
    fn the_header_carries_the_device_and_then_the_token() {
        let client = Client::new("nas:8096", device()).unwrap();
        let header = client.auth_header();
        assert!(header.starts_with("MediaBrowser Client=\"Kipper\""));
        assert!(header.contains("Device=\"LG OLED\""), "quotes in the name can't break the header: {header}");
        assert!(!header.contains("Token="));
        let client = client.with_session(Session { user_id: "u".into(), user_name: "Zoey".into(), token: "t0k".into() });
        assert!(client.auth_header().ends_with(", Token=\"t0k\""));
    }

    #[test]
    fn queries_always_say_whether_they_recurse() {
        let query = ItemQuery { include_item_types: Some("Series".into()), sort_by: Some("SortName".into()), ..Default::default() };
        let params = query.params("u1");
        assert!(params.contains(&("recursive", "false".to_string())));
        assert!(params.contains(&("sortOrder", "Ascending".to_string())));
        assert!(params.contains(&("userId", "u1".to_string())));
        assert!(!params.iter().any(|(key, _)| *key == "parentId"), "no empty parameters");
    }

    #[test]
    fn images_are_asked_for_at_their_drawn_width() {
        let url = image_url("http://nas:8096", "abc", "Backdrop", "t1", 1920);
        assert_eq!(url, "http://nas:8096/Items/abc/Images/Backdrop/0?tag=t1&fillWidth=1920&quality=90");
    }

    #[test]
    fn discovery_answers_parse() {
        let found = parse_discovery(br#"{"Address":"http://192.168.1.10:8096","Id":"abc","Name":"Attic","EndpointAddress":null}"#);
        assert_eq!(found, Some(Found { name: "Attic".into(), address: "http://192.168.1.10:8096".into(), id: "abc".into() }));
        assert_eq!(parse_discovery(b"not json"), None);
    }
}
