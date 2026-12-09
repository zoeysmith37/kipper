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
- **The browser clients' advice is to turn fMP4 off on webOS,** and Kipper found out why the hard way (below). The
  server's streams to the TV are MPEG-TS, as Plex sends LG sets.

## The AV1 file behind all this

`[Trix] CITY THE ANIMATION - 09 (WEB 1080p AV1 Opus)`: the TV reports it `seekable: true, trickable: true`, then
answers a resume with `702 Resume error` and every seek, even 11 s in, with `700 seek Failure`. That's the TV's
reader failing on this file, not how Kipper asks, so the fix is the server streaming it from where it's wanted.

### Sound over black from the server, and what fixed it

Every stream the server made, copied or converted, played its sound and subtitles over a black screen while the TV
reported its decoder running (`videoInfo`) and no error. What didn't help, in order:

- a live MKV copy, then a fragmented MP4 copy (the MP4 sometimes showed after a few seconds);
- starting the copy at a true key frame, read from the file's Cues;
- the server's own HLS (the TV's HLS player failed on Jellyfin's playlists with `40400`, an HTTP 404 inside it);
- converting to H.264 in fragmented MP4 (black, so not an AV1 matter);
- a fresh video window for each stream.

What fixed it: **MPEG-TS**. The server's streams (`/Videos/{id}/stream.ts?static=false…`) copy H.264, HEVC and MPEG-2
and convert anything else (AV1, VP9) to H.264; the TV's TS reader starts from whatever timestamps it's given. Direct
play from the file is untouched; a file the TV refuses a seek or resume in goes to the server from then on.
