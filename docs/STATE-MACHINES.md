# Kipper's state machines

Every part of Kipper that changes state over time is listed here: what states it can be in, what must always be true of it (its invariants), and what moves it from one state to the next. Most of these machines are implicit. They live in a few `Option`s and `bool`s, not an `enum`, so this file names the states those fields add up to.

The second half lists the invalid states the code could actually reach. Each one gives the sequence that reaches it, how it was fixed and the test that holds the fix.

**Keeping this up to date.** Update this file in the same commit when you add a field that holds state to `Music`, `PlayerPage`, `ShowPage`, `SignIn` or the worker, or change what a transition does. Every fix in the findings table names its regression test. If you change one of those behaviours, change its row here.

---

## 1. How state changes at all

- **One UI thread, one worker.** Everything a screen holds is changed on the UI thread, inside `KipperApp::frame` (input, then `tick`: worker events, then the music, then drawing). The worker (`app/worker.rs`) runs on its own Tokio runtime with two threads.
- **Most commands run side by side.** Each `Command` is spawned as its own task, so replies come back in any order and at any time. That includes after the page that asked for them has gone, and after the user has signed out.
- **The exception is the ordered lane.** Commands that write to the server or end the session run one at a time, in the order they were sent (`is_ordered`, `in_order`). These are `Report`, `SetFavourite`, `SetPlayed`, `AddToPlaylist`, `SetPrefs` and `SignOut`.
- **Replies are matched by key.** Every request that has a reply carries a key from `next_key()` (a counter starting at 2^50, so never 0). A page keeps the key of the request it's waiting for and ignores replies with any other key. Changing the key is how a request is cancelled, because the stale reply is then simply dropped.
- **Generations.** Quick Connect polling and picture downloads use a shared counter instead of keys. A loop stops as soon as the counter has moved past the value it started with.

Invariant **K1**: once a key or generation is replaced, nothing done with the reply to the old one is visible. Every finding in §4 was a breach of K1, or of the page-closing rule P1 below.

---

## 2. The app

### 2.1 Screen (`app/mod.rs`, `enum Screen`)

| State | Meaning |
|---|---|
| `Starting { failed, failures, retry_at }` | the saved session is being checked; on failure it retries with backoff |
| `SignIn(SignIn)` | choosing a server and signing in (§2.3) |
| `Main(Main)` | signed in: the top bar, one page per tab, and the stack of pushed pages over them |

| From | Event / input | To | Side effects |
|---|---|---|---|
| (launch) | — | `Starting` | `Command::Start` |
| `Starting` | `StartFailed` | `Starting` | `failures += 1`, `retry_at` = backoff |
| `Starting` | `retry_at` passes, or OK after a failure | `Starting` | `Command::Start` again |
| `Starting` | Back | `Starting` | `Command::SignOut` (the worker answers `NeedsServer`) |
| any | `NeedsServer` | `SignIn` | **`close_everything()`**, account forgotten |
| any | `SignedIn(account)` | `Main` (Home) | **`close_everything()`**, account set, Home loads |
| `Main` | alert → Sign out | `Starting` | **`close_everything()`**, then `Command::SignOut` |

`close_everything()` closes every page on the stack (§2.2) and stops the music. That way neither the player nor the music outlives the account it was started under.

Also part of the app: `alert: Option<Alert>`, a modal that takes all keys while it's open, and `message`, a toast that times out on its own.

### 2.2 The page stack

`stack: Vec<Box<dyn Page>>` sits over the current tab's page.

**P1 (invariant):** a page leaves the stack only through `close_top` or `close_all`, and both call `Page::closing(env)`. `PlayerPage::closing` stops the engine, tells the server where playback stopped and lets go of the TV's video window.

| Transition | Where |
|---|---|
| push | `Nav::Push`. A page that names itself `single()` (Now Playing) isn't pushed onto a copy of itself |
| pop | `Nav::Back` or `Nav::Bar` from a page, `BarNav::Back`, `finished()` at the end of a frame |
| clear | `BarNav::Show(tab)` (a tab chosen while a pushed page shows the bar), and `close_everything()` |

Music suspension depends on the stack too. After each frame, if the music is suspended and no player is left on the stack, it resumes (§3.1).

### 2.3 Sign-in (`app/signin.rs`, `enum Step`)

| State | Holds |
|---|---|
| `Server { found, searching, address, connecting, error, focus }` | servers found on the network, the address field |
| `Users { server, focus }` | public users, Quick Connect, someone else, another server |
| `Password { server, user, name, password, busy, error, focus }` | typing a name and password |
| `Code { server, code, error }` | Quick Connect code shown, the worker polling |

| From | Event | To |
|---|---|---|
| `Server` | `Servers(list)` | `Server` (found, focus 0) |
| `Server` | `ConnectFailed` | `Server` (error) |
| `Server` | `Connected(server)`, no users, QC on | `Code` + `Command::QuickConnect` |
| `Server` | `Connected(server)`, no users | `Password` |
| `Server` | `Connected(server)`, users | `Users` |
| `Users` | pick a user, Someone else, Quick Connect | `Password` / `Code` |
| `Password` | `SignInFailed` | `Password` (error, not busy) |
| `Code` | `Code(c)` / `CodeFailed` | `Code` |
| `Code` | Back | `Users` + `Command::StopQuickConnect` |
| any | `SignedIn` | the screen becomes `Main` (§2.1) |

**Invariants.**
- **S1:** a Quick Connect generation that was replaced (left, or left and opened again) neither shows its code nor signs in.
- **S2:** a reply for a step that has been left is ignored, because the match is on `(step, event)`.

### 2.4 Top bar (`app/topbar.rs`)

The bar's state is `tab` (current), `focus` (an item), `menu: Option<usize>` (the avatar menu, open) and `unfurl` (how far the avatar chip has opened, animated).

**Invariants.**
- **T1:** a menu is only open while the bar has the focus. `leave()` closes it.
- **T2:** `unfurl` never grows past the room between the tab track and the avatar. While the name is out and the clock would touch the track, the clock isn't drawn.

---

## 3. Playback

### 3.1 Music (`app/music.rs`, `struct Music`)

The fields behind the states are `queue`, `at`, `key`, `stream`, `engine`, `state`, `failed`, `suspended`, `start_from`, `next` and `paused` (what the listener wants).

| State | Fields |
|---|---|
| **Idle** | `queue` empty |
| **Loading** | queue, `engine` None, `failed` None, `suspended` None; a `Stream` with `key` is on its way |
| **Playing** | `engine` Some, `paused` false |
| **Paused** | `engine` Some, `paused` true |
| **Failed** | `engine` None, `failed` Some |
| **Suspended** | `suspended` Some(seconds), `engine` None, `key` replaced |
| + **Prefetching** (alongside Playing or Paused) | `next = Some((key, at + 1, None or Some(stream)))` |

| From | Trigger | To | Side effects |
|---|---|---|---|
| any | `play(queue, at)` | Loading | stop (Stopped report), `paused = false`, `Command::Stream` |
| Loading | `Stream` Ok for `key` | Playing / Paused | engine opens; paused straight away if `paused`; Start report |
| Loading | `Stream` Err | Failed | |
| Loading | Toggle | Loading | `paused` flips (shown at once, held for when it opens) |
| Playing ⇄ Paused | Toggle | | engine pause/resume, Progress report |
| Playing / Paused | 20 s left, more queued | + Prefetching | `Command::Stream` for `at + 1` |
| Playing / Paused | engine Ended | Loading / Playing (next song) or Idle | Stopped report; a prefetched next song opens without a round trip |
| Playing | engine Failed | Failed | |
| any but Idle | Next / Previous / Jump | Loading | Stopped report if it was playing |
| Loading / Playing / Paused / Failed | **video starts** (`suspend`) | Suspended | Stopped report if playing; **`key` replaced**, `next` dropped |
| Suspended | no player left on the stack (`resume`) | Loading | `start_from` = where it was, `paused` kept |
| any | `stop()` / `close_everything()` | Idle | Stopped report if playing |

**Invariants.**
- **M1:** while suspended, no engine is open and no stream reply can open one, because the key was replaced.
- **M2:** `paused` belongs to the listener. Loading, suspending and resuming never change it.
- **M3:** a prefetched stream is only used for the song at `next.1`.

### 3.2 Player page (`app/player.rs`, `PlayerPage`)

The fields behind the states are `key`, `stream`, `engine`, `error`, `last` (the engine's status), `start_at`, `seek_retry`, `server_side`, `started`, `next_card`, `next_asked`, `up_next_until`, `done`, and the controls (`zone`, `menu`).

| State | Fields |
|---|---|
| **Requesting** | `stream` None, a `Stream` with `key` on its way |
| **Waiting for window** (TV) | `stream` Some, `engine` None, no error |
| **Playing / Paused / Buffering** | `engine` Some (`last.state` says which) |
| **Seek on probation** | `seek_retry = Some((when, to))` for 30 s (`SEEK_PROBATION`) after a seek or a resumed start in a direct play |
| **Restarting** | `restart(at)`: engine dropped, `stream` None, new key; a transcode seek, an audio or quality change, or the seek-refusal fallback |
| **Up next** | `engine` None, `up_next_until` Some (10 s countdown, or a day when it waits for OK) |
| **Error** | `error` Some |
| **Done** | `done`; the app closes the page at the end of the frame |

| From | Trigger | To | Side effects |
|---|---|---|---|
| Requesting | `Stream` Ok, a transcode that should start part-way | Requesting | asked again from that time (new key) |
| Requesting | `Stream` Ok | Waiting / Playing | segments asked for (media segments, else chapter names); the next episode asked for (`next_asked`); subtitle picked; **Start report (`started = true`)** |
| Requesting | `Stream` Err | Error | |
| Waiting | the video window's id arrives | Playing | engine opens |
| Playing | seek in a transcode / audio / quality | Restarting → Requesting | **Stopped report if `started`** |
| Playing (a direct play) | engine Failed | Restarting (the server **copies** it: `remux`) | from the seek target if one is on probation, else from where it stopped (`fallback_from`); the file goes on `WONT_SEEK` |
| Playing (the server's copy) | engine Failed | Restarting (the server **converts** it: `server_side`, HLS) | |
| Playing (converted, or a transcode from the start) | engine Failed | Error (once) | an HLS stream's playlist, variant and first segment are fetched for the log (`ProbeHls`) |
| Requesting (a direct play of a file on `WONT_SEEK`, resuming part-way) | `Stream` Ok | Requesting (the server's copy from there) | |
| Playing (a direct play of a file on `WONT_SEEK`) | seek | Restarting (the server's copy from there) | |
| Playing | Ended, next episode known | Up next | stop (Stopped report) |
| Playing | Ended, **next episode still being asked for (< 15 s)** | Playing (waits) | |
| Playing | Ended, more in the queue | Requesting (next item) | stop |
| Playing | Ended, nothing after | Done | stop |
| Up next | countdown ends or OK | Requesting (next episode) | |
| Playing | Previous episode (known once `NextEpisode` answers with `previous`) | Requesting (that episode, in this one's place) | stop |
| Up next / Error / Playing | Back | Done / popped | stop |
| any | **`closing`** (any pop or clear) | gone | stop |

**Invariants.**
- **V1:** every Start the server was sent gets a Stopped. `started` tracks it, and `stop` and `restart` report Stopped when `started` is set, whether or not an engine ever opened.
- **V2:** replies for an old key (after a restart, or for the next item) are ignored.
- **V3:** the player never closes because it heard about the next episode late.

### 3.3 The TV's media pipeline (`player/src/uri.rs`)

Each `UriPlayer` runs on its own thread: register on the bus → `load` → play → (on Stop) `unload` → wait about 300 ms → unregister. Dropping a player only *asks* its thread to stop, so the unload happens after the app has moved on.

**U2 (invariant):** a failure sticks: once the service reports an error, a later "playing" doesn't hide it (`set_state`).

**U1 (invariant):** one player thread holds the pipeline at a time. A new player waits (up to 3 s) in `take_pipeline` until the last one has unloaded and left the bus, and it doesn't load at all if it was stopped while waiting.

### 3.4 Video window (TV, `platform::want_video_window`)

A flag, wanted or not. The player wants it while a video stream is opening or playing. `PlayerPage::stop` lets it go, and `closing` makes sure that happens on every way out (P1).

---

## 4. Loaders

| Machine | States | Invariants |
|---|---|---|
| **Home** (`home.rs`) | Unrequested → Requesting(`key`) → Loaded(`specs`, `all`) or Failed(`failures`, `retry_at`) → Requesting | Rows from an old `key` are dropped. After a settings change, the rows are rebuilt only if the visible order or the hidden set changed |
| **Feed row** (`feed.rs`) | Unrequested → Requested → Loaded, or Failed(`retry_at`) → Unrequested | Only rows near the one in view are asked for. A row that has loaded never goes back to Failed |
| **Show page** (`show.rs`) | the series: Loading → Loaded or Failed; a season list: unrequested / requested / loaded / retrying (`list_retry`); the shelf: none / Similar / Cast / Extras / Collection, each Loading(`key`) or Loaded | The shelf's key is its own. Cast and Extras arrive with the page, so they never wait. Pressing the open shelf again goes back to the episodes (a series) or to More like this (a film) |
| **Grid** (`grid.rs`) | pages by `key`; a new query replaces the key. Focus zones: `Header(i)` and `Pills` make up the side bar (one list, top to bottom), and `Grid` | Left from the grid's first column goes to the side bar from any row, to the place it was left from (`side_return`). Up from the first row goes to the top bar. Up from the top of the side bar goes to the top bar; Right, or Down past its end, goes back to the grid |
| **Settings** | browsing, or a row's options open (`open: Some((row, focus, scroll))`) | Home rows are listed by their place in the order chosen |
| **Picture** (`images.rs`) | absent → `Pending{tries}` → `Ready` or `Failed{at, tries}` → `Pending` (backoff 2 s × 2^tries, 3 tries at most) | Ready pictures are evicted least-recently-used |
| **Collections cache** (`jf/api.rs`) | empty → filled for one server address | Filled once per session per address |

---

## 5. Findings

The issues below are grouped by the fix they share. GitHub issues couldn't be opened from this session (the `gh` CLI isn't signed in), so the issues are kept here. Copy them across as they are if you want them tracked there.

| ID | Impact | What could happen | How it's reached (evidence) | Status | Test |
|---|---|---|---|---|---|
| **A1** | High | A song plays over a video | Choose a song, then start a video before the song's stream arrives. `suspend()` only acted when `engine` was Some, so nothing was suspended and the stream reply, still matching `key`, opened the engine during the video | Fixed: `suspend` acts on any non-idle state and replaces `key` | `music::tests::a_song_still_loading_when_a_video_starts_waits_for_the_video` |
| **A2** | Medium | Music paused before a video plays by itself afterwards | `resume()` reloads, and `start()` never paused. Pause was only held in the engine's `state` | Fixed: `paused` is the listener's, applied on open | `music::tests::music_paused_before_a_video_is_still_paused_after_it` |
| **A3** | Low | Pause pressed while a song loads is ignored | `Toggle` did nothing while `engine` was None | Fixed: same `paused` | `music::tests::pause_pressed_while_a_song_loads_holds` |
| **B1** | High | After sign-out or a revoked session, the last account's music keeps playing. Sign in as someone else and its plays are reported to the new account | `NeedsServer` and `SignedIn` cleared the stack but never touched `Music`. Reports go to whichever backend the worker has now | Fixed: `close_everything()` stops the music | `tests::signing_out_stops_the_music_and_tells_the_server` |
| **B2** | Medium | A player dropped from the stack never reports Stopped. On the TV the video window stays wanted | `stack.clear()` (sign-out, a tab from the bar, `SignedIn`) and some pops dropped the page without calling `stop()`. The engine's `Drop` stopped the media, but nothing told the server | Fixed: `Page::closing` on every pop and clear (P1) | `tests::a_player_closed_by_signing_out_reports_where_it_stopped` |
| **C1** | Medium | The server's dashboard shows a play that never ends | A Start report was sent as soon as the stream came, but Stopped only when an engine existed. Reached when `Engine::open` fails, on Back while the TV waits for the video window, or on a restart before the window | Fixed: `started` flag (V1) | `player::tests::a_stream_that_wont_play_still_ends_its_session`, `…a_restart_before_the_engine_opened_stops_the_session_it_started` |
| **C2** | Medium | The server ends up with a different favourite or watched state from the screen. A Progress report lands after Stopped and the item looks still playing | Every command was its own task, so two quick toggles, or a Progress and a Stopped close together, could reach the server in either order | Fixed: ordered lane | `worker::tests::writes_to_the_server_run_in_the_order_asked`, `…reports_toggles_and_signing_out_take_the_ordered_lane` |
| **D1** | Low | The last episode in the queue closes the player even though another episode follows | The episode ends (a short one, or a slow server) before `NextEpisode` answers. `tick` saw no `next_card` and closed | Fixed: waits up to 15 s while `next_asked` | `player::tests::an_episode_that_ends_before_the_next_is_known_waits_for_it` |
| **E1** | Low | Quick Connect signs in after the person left the code screen | The approval was noticed, then `authenticate_with_quick_connect` was awaited without checking the generation again | Fixed by inspection: the generation is checked before signing in | none (needs an HTTP server; noted) |
| **F1** | Medium | A direct-played file whose seek the TV refuses slowly (more than 10 s, as with a large AV1 MKV over the network) shows "-1 unknown error" instead of going server-side | The fallback only covered failures within 10 s of a seek | Fixed: any failure of a direct play goes server-side once, from the seek target if one is within 30 s | `player::tests::a_direct_play_the_tv_gives_up_on_goes_server_side_from_the_seek` |
| **F2** | Medium | Skip intro and Skip credits never show | A segment whose `Type` came as a number failed to parse, and the whole reply was silently dropped. Files with only chapter names had nothing to go on | Fixed: types read as names or numbers; chapter names as a fallback; the count is logged | `playback::tests::segments_are_read_with_their_type_as_a_name_or_a_number`, `…chapter_names_mark_openings_and_credits` |
| **G1** | High | Every other song fails with -1; skipping the credits into the next episode fails with Media Not Found (202); the server fallback for a refused seek fails too | A new `UriPlayer` registered as `com.webos.media.client.kipper` and called `load` while the one just dropped was still unloading and still registered. The early-fetched next song hit this every time (no network round trip to hide it); so did a restart or the next episode | Fixed: U1 | `uri::tests::a_new_player_waits_for_the_last_to_let_go_of_the_pipeline` |
| **G3** | High | Server-side streams (the fallback for a refused seek, every seek after it, a resume) fail with Media Not Found (202): the subtitles show for a moment, then the feed closes | The load sent no `mediaTransportType`, so the pipeline took the server's HLS playlist for a plain file. A resume also loaded from the top and then seeked, which some files refuse | Fixed: `.m3u8` loads as HLS; a start part-way goes in the load as `transmission.playTime.start`, with a seek only if the pipeline ignored it | `uri::tests::a_server_stream_is_loaded_as_hls_and_a_resume_starts_where_it_left_off` |
| **G2** | Low | The next or previous episode asks for the last episode's audio track by number | `next()` kept `audio` (and the skipped list) from the item before | Fixed: `load_current` starts every item afresh | `player::tests::the_previous_episode_plays_in_this_ones_place_with_nothing_carried_over` |
| **G4** | High | An AV1/Opus MKV the TV plays but won't resume or seek in (702, 700) can't be resumed, scrubbed or skipped: the server's HLS answers its first segment with 40400, then 202 | The only fallback was the server converting to HLS, which fails on this server for reasons only it knows | Fixed around it: the server first **copies** the file (video and audio as they are, into Matroska, from the time wanted; every seek is a new copy), converting only if that fails; files the TV refused go straight to the copy for the rest of the session; a failing HLS stream is probed and the server's answers logged | `player::tests::a_stream_the_tv_gives_up_on_is_copied_by_the_server_then_converted`, `…a_file_the_tv_wont_seek_in_resumes_and_seeks_through_the_server_from_then_on`, `playback::tests::a_remux_copies_the_files_own_codecs_from_the_start_asked` |
| **G5** | Medium | A refused resume plays from 0:00 with no fallback | The service sent "Resume error (702)" then "playing" a moment later; the error lasted less than a frame and was never seen | Fixed: U2 | `uri::tests::a_refused_resume_stays_a_failure_when_the_tv_plays_on_from_the_top` |
| **G6** | Low | "giving up" logged on every frame after a failure | The failed state was acted on every frame | Fixed: acted on once, while no error is shown | (by inspection) |
| **E2** | Low | The code shown belongs to a cancelled attempt, so approving it does nothing | Leave the code screen and come back quickly on a slow server. The first attempt's `Code` event could arrive after the second's | Fixed by inspection: stale generations don't send `Code` | none (as E1) |

### Known and not fixed (yet)

| ID | Impact | What | Why it waits |
|---|---|---|---|
| K-1 | Low | A song that fails leaves the queue at that song, shown as loading. Next still works | Skipping on its own could run through a whole queue during a network blip. That needs a decision on the behaviour first |
| K-2 | Low | A prefetched stream that's never used (a skip, a stop) leaves a PlaybackInfo session the server forgets on its own | Harmless; the server times it out |
| K-3 | Low | The collections cache is per server address, not per user, and never refreshes in a session | Collections rarely differ between users. A restart refreshes it |
| K-4 | Low | Settings' Home rows come from what Home last loaded (a global). If Home reloads while an option list is open, a row's index can point at a different row for one press | Needs keying the rows by key instead of by place |
| K-5 | Low | Pressing Connect twice with different addresses: the first answer to arrive wins, which may be the old address | Sign-in replies carry no key. A small change, not urgent |
