<p align="center"><img src="docs/icon.png" width="112" alt="Kipper icon"></p>

<h1 align="center">Kipper</h1>

<p align="center">
An unofficial, <b>native</b> Jellyfin client for LG webOS tellies and desktop Linux, written in Rust.<br>
There's no browser engine, no web view and no JavaScript. Kipper draws its own interface with OpenGL ES 2,
straight onto a Wayland surface on the telly or into a plain window on the desktop.
</p>

> [!IMPORTANT]
> **Iteration 2.** Films, episodes and music all play. The telly uses LG's own media pipeline and the desktop
> uses mpv. Intro skipping works, trickplay thumbnails show up when you scrub, and music keeps going while you
> have a nosey round the rest of the library. It's still a bit rough round the edges in places, so have a look
> at *Coming next*.

![Home](docs/screenshots/home.jpg)

| Film grid | Film page |
|---|---|
| ![Films](docs/screenshots/films.jpg) | ![Film](docs/screenshots/film.jpg) |

| Series page | Album page |
|---|---|
| ![Series](docs/screenshots/show.jpg) | ![Album](docs/screenshots/album.jpg) |

<sub>The screenshots come from Kipper's built-in demo library, dressed up with artwork from the Blender
Foundation's open films. The credits are under *Demo artwork* further down.</sub>

## Why bother

Jellyfin's own webOS app does the lot, but it's a web app running in the telly's browser engine. It's slow to
start and treacle to move around in. Kipper is one small Rust program that draws everything itself, and being
quick is the whole point of it. It started life as a fork of
[Crunchy for webOS](https://github.com/zoeysmith37/crunchyroll-native-rust). The renderer, the remote handling and
the look all came from there, and the Crunchyroll bits were swapped out for a Jellyfin client.

## What works

- **Signing in.** Kipper finds servers on your network by itself (Jellyfin's UDP discovery), or you can type an
  address in. Pick from the server's list of users and sign in with a password, or use **Quick Connect** and
  approve a code from your phone. It remembers you, and if your session runs out it sends you back to sign in.
- **Home.** Continue watching, Next up, your libraries and the latest in each one. Behind the rows sit the
  focused title's backdrop, logo, rating and progress. You can reorder or hide the rows in Settings.
- **Films, Series, Music and Favourites.** Each tab has a side bar with search, sorting (A–Z, recently added,
  release date, rating), an Unwatched filter, genres and libraries. There's also an A–Z rail for jumping about.
  You get five layouts to choose from: Grid, Sections by letter, Pages, Shelves by genre, and List. Kipper
  remembers which one you like for films, series and music separately. Music lets you browse albums, artists and
  playlists.
- **Series pages** have seasons, and episodes with progress and watched marks. You can mark a whole season
  watched or unwatched, and flip the order.
- **Film pages** have More like this, the cast, extras and collections, plus an About panel with the full
  synopsis.
- **Album pages** have the track list.
- **Favourite and watched** buttons, which save to the server.
- **Search** covers films, series, episodes, albums, artists, songs, collections and playlists. Just start typing
  anywhere.
- **Settings:** the clock, the interface size, which tabs the top bar shows, the language (English, Spanish,
  Portuguese, French, German or Italian), a debug log, and signing out.
- **BlurHash placeholders**, so pictures fade in from their own colours instead of grey boxes.
- The Magic Remote's pointer and wheel both work, as do a keyboard and mouse on the desktop.

It works with Jellyfin 10.10 and is built to carry on working with 10.11 and 12.0. It signs requests with the
`Authorization: MediaBrowser …` header rather than the `api_key` query parameter, which 12.0 switches off, and it
uses the newer `/UserItems` and `/UserViews` endpoints.

## Playback

The server decides how each file plays, by checking it against a list of what the player can handle
(`PlaybackInfo`). Most files play as they are. Some go through the server instead:

- anything the telly turns its nose up at;
- AV1 and VP9 files, which the telly will play but won't seek in.

These come back as a progressive MPEG-TS stream. The server copies the video untouched where it can (H.264, HEVC
or MPEG-2) and converts it to H.264 where it can't.

Playback picks up where you left off, and your progress goes back to the server. That keeps Continue watching
and the watched marks right.

- **On the telly,** LG's media service (`com.webos.media`) gets the stream's address and plays it into a video
  window underneath the app. Kipper fetches subtitles (ASS, SRT and VTT) separately and draws them itself, so
  nothing's burned in. On the remote:
  - OK pauses.
  - Left skips back 10 s and Right skips forward 30 s.
  - Up picks the subtitles and Down picks the audio track.
  - Back stops.
- **On the desktop,** [mpv](https://mpv.io) plays the file in its own window, with full ASS styling. You'll need
  it installed. `KIPPER_MPV` points at a different mpv, and `KIPPER_MPV_ARGS` adds arguments.
- **Music.** Play, Shuffle or picking a track on an album page plays through the album.
- **Skipping.** If the server knows where an episode's intro, recap or credits are (Jellyfin 10.10's media
  segments, or the intro-skipper plugin), a button offers to skip them. When an episode ends, there's a 10 s "Up
  next" before the next one starts.
- **Seeking** shows trickplay thumbnails if the server has made them, with a spinner while the picture catches
  up. Seeking in a server stream starts it again from the new time, the same as Jellyfin's own clients do.
- **Previous and next episode** buttons are right there in the player.

## Coming next

- Getting rid of the odd short hitch when browsing big libraries.
- Proper desktop touches: back buttons, no on-screen keyboard, copy and paste, and desktop settings.
- A Flatpak.

## Putting it on the telly

Kipper is a developer-mode IPK. Grab `org.kipper.tv_<version>_arm.ipk` from the latest
[Actions run](../../actions) or release, and install it with
[webOS Dev Manager](https://github.com/webosbrew/dev-manager-desktop) or `ares-install`. You need webOS 4.x or
newer (glibc 2.28). It's being built and tested on an OLED B3 running webOS 24.

## Running it on Linux

```sh
cargo run -p kipper --release
```

A few environment variables help:

- `KIPPER_DEMO=1` skips signing in and uses the built-in demo library.
- `KIPPER_DEMO_ART=docs/demo-art` gives the demo proper artwork. It also trims the library down to the titles it
  has pictures for.
- `KIPPER_WINDOW=1920x1080` sets the window size.

F11 toggles full screen. The arrow keys and Enter move about and choose, Escape and Backspace go back, and typing
searches.

## Building the IPK

You'll need:

- the `armv7-unknown-linux-gnueabi` Rust target;
- [zig](https://ziglang.org) and [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild);
- LG's `ares-package` (`npm i -g @webos-tools/cli`).

Then:

```sh
./tools/build.sh      # build/app: the binary, appinfo.json and icons
./tools/package.sh    # build/org.kipper.tv_<version>_arm.ipk
./tools/release.sh    # both, plus licences, for a release
```

CI (`.github/workflows/build.yml`) runs the tests and builds the IPK and the Linux binary on every push.

## What's where

| | |
|---|---|
| `crates/jf` | The Jellyfin client: the HTTP API, signing in, discovery, the data types, the card model the screens draw, the demo library, and the ASS/VTT subtitle parser |
| `crates/tv` | The app itself: the renderer (`gfx`), the platforms (`platform/webos.rs` and `platform/desktop.rs`) and the screens (`app/`) |
| `crates/player` | The telly's media pipeline (`com.webos.media` over luna) and the subtitle drawing |
| `docs/architecture.md` | How it all fits together |

## Demo artwork

`docs/demo-art` holds stills and posters from the Blender Foundation's open films. They're used under
[Creative Commons Attribution](https://creativecommons.org/licenses/by/3.0/), cropped and resized:

- *Big Buck Bunny* (2008), *Elephants Dream* (2006), *Sintel* (2010), *Tears of Steel* (2012) and *Caminandes*
  (2013): © copyright Blender Foundation, [studio.blender.org](https://studio.blender.org).
- The cover of the *Elephants Dream* film score: Jan Morgenstern, © Blender Foundation.

The films' logos aren't covered by the licence. The ratings and a few other details in the demo library are
made up.

## Licence

MIT (`LICENSE`). Third-party bits are listed in `THIRD-PARTY-NOTICES.md`. "Jellyfin" is a trademark of the
Jellyfin project, and "LG" and "webOS" are trademarks of LG Electronics. Kipper isn't affiliated with or endorsed
by either of them.
