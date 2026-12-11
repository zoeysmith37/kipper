<p align="center"><img src="docs/icon.png" width="112" alt="Kipper icon"></p>

<h1 align="center">Kipper</h1>

<p align="center">
An unofficial, <b>native</b> Jellyfin client for LG webOS TVs and desktop Linux, written in Rust.<br>
No browser engine, no web view, no JavaScript: the interface is drawn with OpenGL ES 2 straight on a Wayland
surface on the TV, or in a plain window on the desktop.
</p>

> [!IMPORTANT]
> **Iteration 2.** Films, episodes and music play: on the TV through LG's own media pipeline, on the desktop
> through mpv. Intro skipping, trickplay thumbnails while you scrub, and a music queue that keeps playing while
> you browse all work. Still rough in places: see *Coming next*.

![Home](docs/screenshots/home.jpg)

| Film grid | Film page |
|---|---|
| ![Films](docs/screenshots/films.jpg) | ![Film](docs/screenshots/film.jpg) |

| Series page | Album page |
|---|---|
| ![Series](docs/screenshots/show.jpg) | ![Album](docs/screenshots/album.jpg) |

<sub>The screenshots use Kipper's built-in demo library with artwork from the Blender Foundation's open films
(see *Demo artwork* below).</sub>

## Why

Jellyfin's own webOS app does everything, but it is a web app running in the TV's browser engine: slow to start
and sluggish to move around. Kipper is one small Rust process that draws its own interface, and speed is the
point of it. It's forked from [Crunchy for webOS](https://github.com/zoeysmith37/crunchyroll-native-rust), whose
renderer, input handling and look it keeps, with the Crunchyroll parts swapped out for a Jellyfin client.

## What works

- **Connecting:** servers found on your network (Jellyfin's UDP discovery), or typed in by address; the server's
  user list; password sign-in; **Quick Connect** (approve a code from your phone). The session is remembered, and
  an expired one sends you back to sign in.
- **Home:** Continue watching, Next up, your libraries, and the latest in each library, with the focused title's
  backdrop, logo, rating and progress behind the rows.
- **Films, Series, Music and Favourites tabs:** a side bar with search, sorting (A–Z, recently added, release
  date, rating), an Unwatched filter, genres and libraries, and an A–Z rail to jump with. Five ways to lay a
  library out (Grid, Sections by letter, Pages, Shelves by genre, List), remembered for each kind of library.
  Music browses albums, artists and playlists.
- **Series pages:** seasons, episodes with progress and watched marks, mark a season watched or unwatched, and
  sort order. **Film pages** have More like this, cast, extras and collections, and an About panel with the full
  synopsis. **Album pages** have the track list.
- **Home rows** can be reordered and hidden in Settings.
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

## Playback

The server decides how each file plays (`PlaybackInfo` against a profile of what the player takes). Most files
play as they are. Anything the TV refuses, and AV1 or VP9 files it can play but not seek in, go through the
server as a progressive MPEG-TS stream: the video copied as it is where it can be (H.264, HEVC, MPEG-2),
converted to H.264 where it can't. Playback picks up where you left off, and progress goes
back to the server, so Continue Watching and watched marks keep up.

- **TV:** the TV's media service (`com.webos.media`) is handed the stream URL and plays it into a video window under the app. Subtitles
  (ASS, SRT, VTT) are fetched separately and drawn by Kipper, so nothing is burned in. OK pauses, Left and Right
  skip back 10 s and forward 30 s, Up picks subtitles, Down picks the audio track, and Back stops.
- **Desktop:** [mpv](https://mpv.io) plays the file in its own window, with full ASS styling. It needs to be
  installed. `KIPPER_MPV` points at another binary, and `KIPPER_MPV_ARGS` adds arguments.
- **Music:** Play, Shuffle or a track on an album page plays the album in turn.
- **Skipping:** where the server knows an episode's intro, recap or credits (Jellyfin 10.10's media segments, or
  the intro-skipper plugin), a button offers to skip them. The next episode follows after a 10 s "Up next".
- **Seeking** shows trickplay thumbnails where the server has made them, and a spinner while the picture catches
  up. Seeking a server stream starts it again at the new time, as Jellyfin's own clients do.
- **Previous and next episode** buttons in the player.

## Coming next

- Occasional short hitches while browsing big libraries.
- The desktop's own touches: back buttons, no on-screen keyboard, copy and paste, desktop settings.
- A Flatpak.

## Install on the TV

Kipper is a developer-mode IPK. Grab `org.kipper.tv_<version>_arm.ipk` from the latest
[Actions run](../../actions) or release, and install it with
[webOS Dev Manager](https://github.com/webosbrew/dev-manager-desktop) or `ares-install`. It needs webOS 4.x or
newer (glibc 2.28); it's being built against an OLED B3 on webOS 24.

## Run on Linux

```sh
cargo run -p kipper --release
```

`KIPPER_DEMO=1` skips sign-in and uses the built-in demo library. Add `KIPPER_DEMO_ART=docs/demo-art` for real
artwork, which also limits the library to the titles it has pictures for. `KIPPER_WINDOW=1920x1080` sets the window size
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
| `crates/player` | The TV's media pipeline (`com.webos.media` over luna) and subtitle drawing |
| `docs/architecture.md` | How the pieces fit |

## Demo artwork

`docs/demo-art` holds stills and posters from the Blender Foundation's open films. They are used under
[Creative Commons Attribution](https://creativecommons.org/licenses/by/3.0/), cropped and resized:

- *Big Buck Bunny* (2008), *Elephants Dream* (2006), *Sintel* (2010), *Tears of Steel* (2012) and *Caminandes*
  (2013): © copyright Blender Foundation, [studio.blender.org](https://studio.blender.org)
- The *Elephants Dream* film score cover: Jan Morgenstern, © Blender Foundation

Their logos are not covered by the licence. The ratings and some details in the demo library are made up.

## Licence

MIT (`LICENSE`); third-party parts are listed in `THIRD-PARTY-NOTICES.md`. "Jellyfin" is a trademark of the
Jellyfin project, and "LG" and "webOS" are trademarks of LG Electronics. Kipper isn't affiliated with or endorsed
by either.
