# How Kipper fits together

Two threads and a channel each way. The **UI thread** owns the window and the GL context and draws every frame
immediately, from state it holds itself. It never waits on the network. The **worker** is a Tokio runtime on
another thread that owns the Jellyfin client, the session and the picture cache. Screens send it `Command`s
(`app/worker.rs`) and it answers with `Event`s, which the app hands to whichever screen asked, matched by a key.
A screen that has gone away just never sees its answer.

```
 platform (winit window / webOS Wayland+EGL)
        │ Input (keys, pointer, wheel, typed text)
        ▼
 KipperApp (app/mod.rs) ── Screen: Starting │ SignIn │ Main(top bar + page stack)
        │ Command                         ▲ Event
        ▼                                 │
 worker (Tokio) ── Backend::Server(kipper_jf::Client) │ Backend::Demo
                └─ images: download → decode → resize → GPU upload queue
```

## Crates

- **`crates/jf`** knows Jellyfin and nothing about drawing. `client.rs` is the HTTP API. `dto.rs` holds the wire
  types (PascalCase, every field defaulted so that newer servers adding fields can't break it). `model.rs` turns
  items into `Card`s, choosing pictures through fallback chains (an episode's still, then its series' thumb, then
  the series backdrop, and so on). `api.rs` is the `Backend` the worker calls, either a real server or `demo.rs`.
- **`crates/tv`** is the app. `gfx` is the GLES2 renderer (text through fontdue, vector icons through tiny-skia,
  textures with a budget). `platform` is the window and input. `app` holds the screens:

| File | Screen |
|---|---|
| `signin.rs` | Server, Users, Password and Quick Connect steps |
| `home.rs` + `feed.rs` | Home: the hero area and the rows |
| `grid.rs` | Every grid: the tabs, a library, a collection, an artist, search |
| `show.rs` | Series and film pages |
| `album.rs` | Album page |
| `settings.rs` | Settings |
| `topbar.rs` | The bar and the avatar menu |

## Speed rules

- Nothing on the UI thread blocks: no file or network I/O, and no image decoding.
- Pictures are asked for at the size they're drawn (`fillWidth`), at quality 90, and cached on disk. Big ones go
  up to the GPU as RGB565.
- Rows and grids ask for one page at a time (50 cards) and fetch the next page before you reach it.
- Every list request names only the `Fields` it draws, so the server doesn't build what nobody reads.

## Playback (iteration 2)

The Starfish media pipeline glue from the fork is in `crates/player` and `docs/later-player-*.rs.txt`. The plan is
direct play where the TV can, and Jellyfin's HLS remux or transcode where it can't, with libass for ASS
subtitles. The desktop will use libmpv's render API.
