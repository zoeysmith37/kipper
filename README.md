<p align="center"><img src="docs/icon.png" width="112" alt="Kipper icon"></p>

<h1 align="center">Kipper</h1>

<p align="center">
An unofficial, <b>native</b> Jellyfin client for LG webOS TVs and desktop Linux, written in Rust.<br>
No browser engine, no web view, no JavaScript: the interface is drawn with OpenGL ES 2 straight on a Wayland
surface on the TV, or in a plain window on the desktop.
</p>

> [!IMPORTANT]
> **Iteration 1: browsing only.** Sign-in, Home, libraries, films, series, music, favourites, search and settings
> all work against a real Jellyfin server (or the built-in demo library). **Nothing plays yet**: video and music
> playback land in iteration 2.

![Home](docs/screenshots/home.jpg)

| Series page | Album page |
|---|---|
| ![Series](docs/screenshots/show.jpg) | ![Album](docs/screenshots/album.jpg) |

| Films | Music |
|---|---|
| ![Films](docs/screenshots/films.jpg) | ![Music](docs/screenshots/music.jpg) |

## Why

Jellyfin's own webOS app does everything, but it is a web app running in the TV's browser engine: slow to start
and sluggish to move around. Kipper is one small Rust process that draws its own interface, and speed is the
point of it. It's forked from [Crunchy for webOS](https://github.com/zoeysmith37/crunchyroll-native-rust), whose
renderer, input handling and look it keeps, with the Crunchyroll parts swapped out for a Jellyfin client.

## What works (iteration 1)

- **Connecting:** servers found on your network (Jellyfin's UDP discovery), or typed in by address; the server's
  user list; password sign-in; **Quick Connect** (approve a code from your phone). The session is remembered, and
  an expired one sends you back to sign in.
- **Home:** Continue watching, Next up, your libraries, and the latest in each library, with the focused title's
  backdrop, logo, rating and progress behind the rows.
- **Films, Series, Music and Favourites tabs:** grids with sorting (A–Z, recently added, release date, rating),
  an Unwatched filter, and per-library pills. Music browses albums, artists and playlists.
- **Series pages:** seasons, episodes with progress and watched marks, mark a season watched or unwatched, and
  sort order. **Film pages** have More like this. **Album pages** have the track list.
- **Favourite and watched** toggles, saved to the server.
- **Search** across films, series, episodes, albums, artists, songs, collections and playlists. Start typing
  anywhere to search.
- **Settings:** clock, interface resolution, which tabs the top bar shows, interface language (English, Spanish,
  Portuguese, French, German, Italian), debug log, sign out.
- **BlurHash placeholders**, so pictures fade in from their own colours rather than grey boxes.
- The Magic Remote's pointer and wheel, and the keyboard and mouse on the desktop.

Works with Jellyfin 10.10 and is written to keep working on 10.11 and 12.0: it signs requests with the
`Authorization: MediaBrowser …` header (never the `api_key` query parameter, which 12.0 turns off) and uses the
newer `/UserItems` and `/UserViews` endpoints.

## Coming next

Iteration 2 is playback: video through the TV's own pipeline (with ASS subtitles drawn properly), a music player
with a queue, lyrics and Instant Mix, intro and credits skipping from Jellyfin's media segments, and trickplay
thumbnails while seeking. A Flatpak for the desktop follows that.

## Install on the TV

Kipper is a developer-mode IPK. Grab `org.kipper.tv_<version>_arm.ipk` from the latest
[Actions run](../../actions) or release, and install it with
[webOS Dev Manager](https://github.com/webosbrew/dev-manager-desktop) or `ares-install`. It needs webOS 4.x or
newer (glibc 2.28); it's being built against an OLED B3 on webOS 24.

## Run on Linux

```sh
cargo run -p kipper --release
```

`KIPPER_DEMO=1` skips sign-in and uses the built-in demo library. `KIPPER_WINDOW=1920x1080` sets the window size
(F11 toggles fullscreen). Escape and Backspace are Back, arrows and Enter move and choose, and typing searches.

## Building the IPK

Needs the `armv7-unknown-linux-gnueabi` Rust target, [zig](https://ziglang.org) and
[cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild), plus LG's `ares-package`
(`npm i -g @webos-tools/cli`):

```sh
./tools/build.sh      # build/app: the binary, appinfo.json and icons
./tools/package.sh    # build/org.kipper.tv_<version>_arm.ipk
./tools/release.sh    # both, plus licences, for a release
```

CI (`.github/workflows/build.yml`) runs the tests and builds the IPK and the Linux binary on every push.

## Layout

| | |
|---|---|
| `crates/jf` | The Jellyfin client: HTTP API, sign-in, discovery, DTOs, the card model the screens draw, the demo library, and the ASS/VTT subtitle parser |
| `crates/tv` | The app: renderer (`gfx`), platforms (`platform/webos.rs`, `platform/desktop.rs`), screens (`app/`) |
| `crates/player` | The TV's media pipeline glue from the fork, kept for iteration 2 (outside the workspace for now) |
| `docs/architecture.md` | How the pieces fit |

## Licence

MIT (`LICENSE`); third-party parts are listed in `THIRD-PARTY-NOTICES.md`. "Jellyfin" is a trademark of the
Jellyfin project, and "LG" and "webOS" are trademarks of LG Electronics. Kipper isn't affiliated with or endorsed
by either.
