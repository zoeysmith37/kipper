# Changelog

## 0.2.0 — unreleased

### Added

- Playback. Jellyfin decides how each file plays (direct play, remux or HLS transcode) for the TV's or the
  desktop's profile. It resumes where you left off, and start, progress and stop are reported to the server.
- On the TV, LG's media pipeline plays the stream URL into the video window, and Kipper draws ASS, SRT and VTT
  subtitles itself. Subtitle and audio track menus.
- On the desktop, mpv plays the file, steered over its IPC socket.
- Music: an album plays in order or shuffled, from any track.
- Fallback fonts for Japanese, Chinese, Korean and Cyrillic; Quick Connect first at sign-in; 8096 tried first.
- Libraries pinned to the top bar; library pages keep the bar.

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
