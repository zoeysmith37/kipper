# How other webOS clients play video, and what Kipper takes from them

Notes from reading other clients' public documentation (December 2026). PLX Native (a Plex client) and Native Jelly
(its Jellyfin port) are GPL-3.0; Kipper is MIT, so nothing here is their code: only what their docs report about the
TV, in our words.

## The two ways to play on webOS

- **By URI** (Kipper's way, and the official app's through its browser): `luna://com.webos.media/load` with
  `type: "media"`, a URL and the app's video window. The TV fetches and demuxes the file itself. Its own MKV reader,
  its own seeking.
- **By feeding the decoder** (PLX Native's first engine; Kodi and Moonlight do it too): the app loads
  `StarfishMediaAPIs` from `libplayerAPIs.so.1` in its own process (an undocumented C++ class, called by its mangled
  symbols), loads it with `mediaTransportType: "BUFFERSTREAM"`, demuxes the file itself (a bundled FFmpeg) and hands
  the decoder each frame with its timestamp. Seeking is then the app's own business, so a TV whose MKV reader is
  broken for some file can't spoil it. The cost: a C++ shim, a cross-compiled FFmpeg in the package, binding the
  video plane by hand, and back-pressure handling.

PLX Native built the feed engine first, then put a great deal of work into moving back to URI-first, because the TV's
own pipeline handles HDR, Dolby Vision and audio passthrough for free. On webOS 5 and 10 their testers' URI playback of
HEVC MKVs paused, resumed and seeked cleanly. **Kipper stays URI-first.** Feeding the decoder is the last resort if
the server can't be made to stream what the TV won't seek in.

## What they found that bears on Kipper

- **Seeks finish on an event.** The `seek` call's reply only acknowledges it; the service reports
  `{"seekDone": {...}}` on the subscription about 110 ms later. That event, not the reply, means the seek landed.
- **A resume can be a `seek` after `loadCompleted` and before `play`**, instead of `transmission.playTime.start` in
  the load. Kipper uses `playTime` and corrects with a seek if the TV starts elsewhere.
- **The TV's audio track order can differ from the server's.** Selecting by the server's index can pick a codec the
  TV can't play (`Audio Codec Not Supported (200)`). Kipper never calls `selectTrack`: a new audio track is a new
  stream from the server, so this doesn't bite.
- **What the TV found and whether it's drawing**: `sourceInfo` (tracks, `seekable`) comes once a stream is opened,
  `videoInfo` once pictures decode. Kipper treats sound with no `videoInfo` as a failure (see the player's
  no-picture check).
- **AV1 direct play only where the TV's codec table lists an AV1 decoder** (2022 and later sets).
- **The browser clients' advice is to turn fMP4 off on webOS:** HLS in fMP4 and remuxes into MP4 have been reported
  to seek badly and to put subtitles out of time. Kipper's server copy is MP4 (it fixed a black picture with a live MKV
  copy of an AV1 file); if seeking or subtitle timing in that copy goes wrong, MPEG-TS is the next container to try.

## The AV1 file behind all this

`[Trix] CITY THE ANIMATION - 09 (WEB 1080p AV1 Opus)`: the TV reports it `seekable: true, trickable: true`, then
answers a resume with `702 Resume error` and every seek, even 11 s in, with `700 seek Failure`. That's the TV's
reader failing on this file, not how Kipper asks, so the fix is the server streaming it from where it's wanted.

### Sound over black after a copy (and why)

With the copy in MP4, the TV reports `videoInfo` (its decoder started) within two seconds every time, plays sound and
reports no error, yet the picture stays black for seconds or for good. The likely reason: the file is "open GOP".
Its marked seek points are intra-only frames, which a decoder can't start from, so a copy started at one shows
nothing until the next true key frame. The TV's own seeks in the file failing (700) fits the same cause. Kipper now
reads the file's Cues and the frames they mark (range requests, a few kilobytes each) and starts the copy at the last
true key frame before the time wanted (`crates/jf/src/keyframes.rs`). The log says what it found:
`keyframes: from 331.2 s for 339.2 s (marked points: 339.0 s IntraOnly, 331.2 s Key)`.
