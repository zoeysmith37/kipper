# Changelog

## 0.1.0 — unreleased

The first iteration of Kipper: a Jellyfin client for browsing, forked from Crunchy for webOS 1.3.0 (whose own
changelog is in that project's history).

### Added

- `crates/jf`, a Jellyfin client: UDP server discovery, password and Quick Connect sign-in, the
  `MediaBrowser` authorisation header, home rows, library grids with sorting and filters, series, seasons,
  episodes, albums, similar titles, favourites and watched state, image URLs with BlurHash, and a demo library.
- Sign-in screens: servers on the network or typed in, the server's users, password, Quick Connect.
- Home with Continue watching, Next up, libraries and the latest per library.
- Films, Series, Music (albums, artists, playlists), Favourites and Search tabs; series, film and album pages.
- BlurHash placeholders for pictures as they load.
- A desktop Linux build: a resizable window, keyboard, mouse, typing to search, F11 for fullscreen.
- The fish.

### Removed

- Everything Crunchyroll: its API client, profiles, content languages, Widevine playback (the player glue is kept
  under `docs/` and `crates/player` for iteration 2).
