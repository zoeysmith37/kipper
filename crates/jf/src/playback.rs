//! Playing something: the server decides how (`/Items/{id}/PlaybackInfo` against a device profile: the file as it
//! is, remuxed, or transcoded), hands back a URL the player can open by itself, and hears where playback got to
//! (`/Sessions/Playing`, `…/Progress`, `…/Stopped`), so Continue Watching and watched marks follow.
//!
//! Players open URLs without our headers, so stream and subtitle URLs carry the token as `ApiKey`, the query
//! parameter Jellyfin keeps for media URLs.

use anyhow::{Context, Result};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client::Client;

/// What the player at hand can take as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// LG's media pipeline (webOS 24 on an OLED B3 is the reference): MKV, MP4 and TS with H.264, HEVC, VP9 and AV1,
    /// and most audio; no DTS, so DTS is transcoded. Subtitles come apart from the video, drawn by the app.
    LgTv,
    /// mpv on the desktop: everything plays as it is.
    Desktop,
}

/// How a stream reaches the player, as Jellyfin reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayMethod {
    DirectPlay,
    DirectStream,
    Transcode,
}

impl PlayMethod {
    fn wire(self) -> &'static str {
        match self {
            PlayMethod::DirectPlay => "DirectPlay",
            PlayMethod::DirectStream => "DirectStream",
            PlayMethod::Transcode => "Transcode",
        }
    }
}

/// Where an item's preview thumbnails are: sheet `n` is at `url(n)`, `columns` × `rows` thumbnails of `width` ×
/// `height`, one every `interval` seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Trickplay {
    pub base: String,
    pub width: u32,
    pub height: u32,
    pub columns: u32,
    pub rows: u32,
    pub count: u32,
    pub interval: f64,
}

impl Trickplay {
    /// The sheet holding the thumbnail for `secs` in, and where in it (left, top, right, bottom as fractions).
    pub fn at(&self, secs: f64) -> Option<(String, [f32; 4])> {
        if self.count == 0 || self.columns == 0 || self.rows == 0 || self.interval <= 0.0 {
            return None;
        }
        let n = ((secs.max(0.0) / self.interval) as u32).min(self.count - 1);
        let per_sheet = self.columns * self.rows;
        let (sheet, inside) = (n / per_sheet, n % per_sheet);
        let (col, row) = (inside % self.columns, inside / self.columns);
        // the last sheet may be short: it's as tall as the rows it holds
        let rows_here = if sheet == (self.count - 1) / per_sheet { (self.count - sheet * per_sheet).div_ceil(self.columns).min(self.rows) } else { self.rows };
        let (fw, fh) = (1.0 / self.columns as f32, 1.0 / rows_here as f32);
        let url = self.base.replace("{n}", &sheet.to_string());
        Some((url, [col as f32 * fw, row as f32 * fh, (col + 1) as f32 * fw, (row + 1) as f32 * fh]))
    }
}

/// Playback preferences kept on the server: languages as ISO 639-2 ("eng", "jpn"; empty for any), and when
/// subtitles show ("Default", "Always", "OnlyForced", "None", "Smart").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prefs {
    pub audio_language: String,
    pub subtitle_language: String,
    pub subtitle_mode: String,
}

/// How to ask for a stream (all off: the server's own choice, from the start or where it was left).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StreamOptions {
    pub audio: Option<i32>,
    pub start: Option<f64>,
    pub server_side: bool,
    pub max_bitrate: Option<u64>,
    /// the server copies the file's video and audio as they are into a fresh stream from `start` (no decoding:
    /// cheap for the server, and a seek is a new stream); for a file the TV plays but won't seek in
    pub remux: bool,
}

/// A chapter of a file, as the server lists it.
#[derive(Deserialize, Default, Clone, Debug)]
#[serde(rename_all = "PascalCase", default)]
pub struct Chapter {
    pub start_position_ticks: i64,
    pub name: Option<String>,
}

/// One media segment from the server, whichever way its type is written (Jellyfin sends the name; some providers
/// and versions the number).
fn segment_of(value: &serde_json::Value) -> Option<Segment> {
    let kind = match value.get("Type")? {
        serde_json::Value::String(name) => name.clone(),
        serde_json::Value::Number(n) => match n.as_u64()? {
            1 => "Commercial",
            2 => "Preview",
            3 => "Recap",
            4 => "Outro",
            5 => "Intro",
            _ => "Unknown",
        }
        .to_string(),
        _ => return None,
    };
    let start = value.get("StartTicks")?.as_f64()?;
    let end = value.get("EndTicks")?.as_f64()?;
    (end > start).then(|| Segment { kind, start_secs: start / TICKS, end_secs: end / TICKS })
}

/// What the chapter names say is skippable: an opening, a recap, the credits, a preview of the next one. Each runs
/// to the next chapter (the last to the end).
pub fn chapter_segments(chapters: &[Chapter], duration_secs: f64) -> Vec<Segment> {
    let kind_of = |name: &str| -> Option<&'static str> {
        let name = name.trim().to_lowercase();
        let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
        let has = |w: &str| words.contains(&w);
        if has("op") || has("opening") || has("intro") || has("introduction") || name.contains("opening") {
            Some("Intro")
        } else if has("ed") || has("ending") || has("credits") || has("outro") || name.contains("ending") {
            Some("Outro")
        } else if has("recap") || has("previously") {
            Some("Recap")
        } else if has("preview") || name.contains("next episode") || name.contains("next time") {
            Some("Preview")
        } else {
            None
        }
    };
    let mut out = Vec::new();
    for (i, chapter) in chapters.iter().enumerate() {
        let Some(kind) = chapter.name.as_deref().and_then(kind_of) else { continue };
        let start = chapter.start_position_ticks as f64 / TICKS;
        let end = chapters.get(i + 1).map_or(duration_secs, |next| next.start_position_ticks as f64 / TICKS);
        if end > start + 1.0 {
            out.push(Segment { kind: kind.into(), start_secs: start, end_secs: end });
        }
    }
    out
}

/// A part of an item: "Intro", "Recap", "Outro" (credits), "Preview", "Commercial".
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub kind: String,
    pub start_secs: f64,
    pub end_secs: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubtitleTrack {
    pub index: i32,
    pub title: String,
    /// "ass", "vtt", "srt"…
    pub format: String,
    pub default: bool,
    pub forced: bool,
    /// where the text comes from (`None`: only burned in, picture subtitles such as PGS)
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioTrack {
    pub index: i32,
    pub title: String,
    pub default: bool,
}

/// A stream ready to open.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    /// preview thumbnails for scrubbing, when the server made them
    pub trickplay: Option<Trickplay>,
    /// where the stream starts in the item: a transcode asked to start later begins there, and its positions
    /// count from it
    pub offset_secs: f64,
    pub item_id: String,
    pub media_source_id: String,
    pub play_session_id: String,
    pub url: String,
    pub method: PlayMethod,
    pub duration_secs: f64,
    /// where it was left, to start from
    pub resume_secs: f64,
    pub subtitles: Vec<SubtitleTrack>,
    pub audio: Vec<AudioTrack>,
    pub video: bool,
    /// the server can copy its video into a fresh stream the TV starts cleanly (H.264, HEVC, MPEG-2 into TS; AV1's
    /// copies played sound over black, and TS carries no AV1 or VP9:
    /// copies of it played sound over black), so it's copied before it's converted
    pub copyable: bool,
    /// the subtitle track the user's preferences pick (index into `subtitles`), when the server said:
    /// `Some(None)` means none
    pub default_subtitle: Option<Option<usize>>,
    /// fonts attached to the file (name, URL), for libass
    pub fonts: Vec<(String, String)>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct Info {
    media_sources: Vec<Source>,
    play_session_id: Option<String>,
    /// why the server can't play it at all ("NotAllowed", "NoCompatibleStream"…)
    error_code: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct Source {
    id: String,
    container: Option<String>,
    supports_direct_play: bool,
    supports_direct_stream: bool,
    transcoding_url: Option<String>,
    run_time_ticks: Option<i64>,
    media_streams: Vec<MediaStream>,
    /// the tracks the user's own preferences pick (-1: no subtitles)
    default_audio_stream_index: Option<i32>,
    default_subtitle_stream_index: Option<i32>,
    /// files inside the file: fansubs' fonts
    media_attachments: Vec<Attachment>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct Attachment {
    index: i32,
    codec: Option<String>,
    mime_type: Option<String>,
    file_name: Option<String>,
    delivery_url: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct MediaStream {
    #[serde(rename = "Type")]
    kind: String,
    index: i32,
    codec: Option<String>,
    display_title: Option<String>,
    title: Option<String>,
    language: Option<String>,
    is_default: bool,
    is_forced: bool,
    delivery_url: Option<String>,
    is_text_subtitle_stream: bool,
    profile: Option<String>,
    bit_depth: Option<u32>,
    width: Option<u32>,
    height: Option<u32>,
    channels: Option<u32>,
}

/// The server's progressive stream of the file with its video and audio copied as they are (into Matroska, which
/// takes any codec), from `start_ticks`. Jellyfin copies a track when the codec asked for is the track's own.
fn remux_url(item_id: &str, source: &Source, session: &str, device_id: &str, audio_index: Option<i32>, start_ticks: i64) -> String {
    server_stream_url(item_id, source, session, device_id, audio_index, start_ticks, None)
}

/// The server converting the video to H.264 at up to `bitrate`, in the same progressive stream as a copy. Not the
/// server's HLS: the TV's own HLS player fails on Jellyfin's playlists (a 404, error 40400, on every try).
fn convert_url(item_id: &str, source: &Source, session: &str, device_id: &str, audio_index: Option<i32>, start_ticks: i64, bitrate: u64) -> String {
    server_stream_url(item_id, source, session, device_id, audio_index, start_ticks, Some(bitrate))
}

/// A progressive MPEG-TS stream from the server from `start_ticks`: the video copied, or converted to H.264 at up to
/// `convert` bits a second.
fn server_stream_url(item_id: &str, source: &Source, session: &str, device_id: &str, audio_index: Option<i32>, start_ticks: i64, convert: Option<u64>) -> String {
    let video = match convert {
        Some(_) => "h264".to_string(),
        None => source.media_streams.iter().find(|s| s.kind == "Video").and_then(|s| s.codec.clone()).unwrap_or_else(|| "copy".into()),
    };
    let audio_stream = audio_index
        .or(source.default_audio_stream_index)
        .and_then(|i| source.media_streams.iter().find(|s| s.kind == "Audio" && s.index == i))
        .or_else(|| source.media_streams.iter().find(|s| s.kind == "Audio"));
    // into MPEG-TS, the broadcast stream a TV starts from whatever timestamps it's given (as Plex streams to LG sets):
    // a fragmented MP4 from the server played sound over a black screen, converted to H.264 or copied. Sound TS
    // carries well is copied; the rest (Opus, FLAC, DTS…) becomes AAC.
    let audio = audio_stream.and_then(|s| s.codec.clone()).unwrap_or_else(|| "aac".into()).to_lowercase();
    let (audio, copy_audio) = match audio.as_str() {
        "aac" | "ac3" | "eac3" | "mp3" => (audio.clone(), true),
        _ => ("aac".to_string(), false),
    };
    let mut url = format!(
        "/Videos/{item_id}/stream.ts?static=false&mediaSourceId={}&playSessionId={session}&deviceId={device_id}&VideoCodec={video}&AudioCodec={audio}&AllowVideoStreamCopy={}&AllowAudioStreamCopy={copy_audio}&BreakOnNonKeyFrames=false",
        source.id,
        convert.is_none()
    );
    if let Some(bitrate) = convert {
        // the sound's share off the top
        url.push_str(&format!("&VideoBitrate={}&AudioBitrate=192000", bitrate.saturating_sub(192_000).max(1_000_000)));
    }
    if let Some(stream) = audio_stream {
        url.push_str(&format!("&AudioStreamIndex={}", stream.index));
    }
    if start_ticks > 0 {
        url.push_str(&format!("&StartTimeTicks={start_ticks}"));
    }
    url
}

/// A URL fit for a log: the token in it hidden.
pub fn redact(url: &str) -> String {
    let Some((path, query)) = url.split_once('?') else { return url.to_string() };
    let query: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some((key, _)) if key.eq_ignore_ascii_case("api_key") || key.eq_ignore_ascii_case("apikey") => format!("{key}=…"),
            _ => pair.to_string(),
        })
        .collect();
    format!("{path}?{}", query.join("&"))
}

const TICKS: f64 = 10_000_000.0;

/// The server's conversion with no quality cap: enough for 1080p H.264 to look like its source.
const CONVERT_BITRATE: u64 = 20_000_000;

/// The device profile the server decides against.
pub fn device_profile(profile: Profile) -> Value {
    let text_subs = json!([
        {"Format": "ass", "Method": "External"}, {"Format": "ssa", "Method": "External"},
        {"Format": "srt", "Method": "External"}, {"Format": "subrip", "Method": "External"},
        {"Format": "vtt", "Method": "External"}, {"Format": "webvtt", "Method": "External"},
        {"Format": "pgssub", "Method": "Encode"}, {"Format": "dvdsub", "Method": "Encode"}
    ]);
    match profile {
        Profile::LgTv => json!({
            "Name": "Kipper (webOS)",
            "MaxStreamingBitrate": 120_000_000,
            "MaxStaticBitrate": 200_000_000,
            "MusicStreamingTranscodingBitrate": 320_000,
            "DirectPlayProfiles": [
                {"Type": "Video", "Container": "mkv,mp4,m4v,mov,ts,m2ts,webm",
                 "VideoCodec": "h264,hevc,vp9,av1,mpeg2video", "AudioCodec": "aac,mp3,ac3,eac3,flac,opus,vorbis,pcm_s16le,pcm_s24le,truehd"},
                {"Type": "Audio", "Container": "mp3,flac,m4a,aac,ogg,opus,wav,webma", "AudioCodec": "mp3,flac,aac,alac,vorbis,opus,pcm_s16le,pcm_s24le"}
            ],
            "TranscodingProfiles": [
                {"Type": "Video", "Container": "ts", "Protocol": "hls", "VideoCodec": "h264,hevc", "AudioCodec": "aac,ac3,eac3",
                 "Context": "Streaming", "MaxAudioChannels": "6", "BreakOnNonKeyFrames": true, "MinSegments": 1},
                {"Type": "Audio", "Container": "mp3", "Protocol": "http", "AudioCodec": "mp3", "Context": "Streaming"}
            ],
            "ContainerProfiles": [],
            "CodecProfiles": [],
            "SubtitleProfiles": text_subs,
        }),
        Profile::Desktop => json!({
            "Name": "Kipper (desktop)",
            "MaxStreamingBitrate": 1_000_000_000,
            "MaxStaticBitrate": 1_000_000_000,
            "DirectPlayProfiles": [{"Type": "Video"}, {"Type": "Audio"}],
            "TranscodingProfiles": [
                {"Type": "Video", "Container": "ts", "Protocol": "hls", "VideoCodec": "h264", "AudioCodec": "aac", "Context": "Streaming"},
                {"Type": "Audio", "Container": "mp3", "Protocol": "http", "AudioCodec": "mp3", "Context": "Streaming"}
            ],
            "SubtitleProfiles": text_subs,
        }),
    }
}

impl Client {
    fn token(&self) -> Result<&str> {
        Ok(&self.session.as_ref().context("not signed in")?.token)
    }

    /// A server path with the token on it, as a full URL.
    /// For the log, when an HLS stream fails on the TV: fetches it the way the TV does (the playlist, its first
    /// variant, the first segment's opening bytes) and says what the server answered at each step.
    pub async fn probe_hls(&self, url: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut at = url.to_string();
        for step in ["playlist", "variant", "segment"] {
            let request = self.http.get(&at).header("Range", "bytes=0-4095");
            match request.send().await {
                Err(error) => {
                    out.push(format!("{step}: no answer ({error})"));
                    break;
                }
                Ok(response) => {
                    let status = response.status();
                    let kind = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("?").to_string();
                    let body = response.bytes().await.unwrap_or_default();
                    // all of it, to find the next URL (a playlist's lines run long); the start of it for the log
                    let text = String::from_utf8_lossy(&body).to_string();
                    let shown: String = text.chars().take(600).collect();
                    out.push(format!("{step}: {status} {kind}, {} bytes", body.len()));
                    if !status.is_success() || step == "segment" {
                        if !status.is_success() {
                            out.push(format!("{step} said: {}", shown.replace('\n', " | ")));
                        }
                        break;
                    }
                    // the next URL: the first line that isn't a tag, relative to this one
                    let Some(next) = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')) else {
                        out.push(format!("{step} has no entries: {}", shown.replace('\n', " | ")));
                        break;
                    };
                    at = if next.starts_with("http") {
                        next.to_string()
                    } else {
                        let dir = at.split('?').next().unwrap_or(&at);
                        let dir = &dir[..dir.rfind('/').map_or(dir.len(), |i| i + 1)];
                        format!("{dir}{next}")
                    };
                }
            }
        }
        out
    }

    pub fn media_url(&self, path: &str) -> Result<String> {
        let sep = if path.contains('?') { '&' } else { '?' };
        let mut url = format!("{}{}", self.base, path);
        if !path.contains("ApiKey=") && !path.contains("api_key=") {
            url = format!("{url}{sep}ApiKey={}", self.token()?);
        }
        Ok(url)
    }

    /// How to play `item_id` (video or a song), with its tracks, from where it was left.
    /// `start`: where a transcode should begin (seeking in one restarts it there, as Jellyfin's own clients do).
    /// `server_side`: no direct play: the server streams it (copying what it can), for a file the TV can't seek in
    /// or an audio track it can't switch to. `max_bitrate`: a quality cap, which the server meets by transcoding.
    pub async fn stream(&self, item_id: &str, profile: Profile, options: StreamOptions) -> Result<Stream> {
        let StreamOptions { audio: audio_index, start, server_side, max_bitrate, remux } = options;
        let direct = !server_side && max_bitrate.is_none();
        let user_id = self.user_id()?.to_string();
        let mut body = json!({
            "UserId": user_id,
            "DeviceProfile": device_profile(profile),
            "EnableDirectPlay": direct,
            "EnableDirectStream": direct,
            "EnableTranscoding": true,
            "AllowVideoStreamCopy": true,
            "AllowAudioStreamCopy": true,
            "AutoOpenLiveStream": true,
        });
        if let Some(index) = audio_index {
            body["AudioStreamIndex"] = index.into();
        }
        if let Some(bitrate) = max_bitrate {
            body["MaxStreamingBitrate"] = bitrate.into();
            body["DeviceProfile"]["MaxStreamingBitrate"] = bitrate.into();
        }
        let start_ticks = start.map_or(0, |s| (s.max(0.0) * TICKS) as i64);
        if start_ticks > 0 {
            body["StartTimeTicks"] = start_ticks.into();
        }
        let request = self.request(Method::POST, &format!("/Items/{item_id}/PlaybackInfo")).query(&[("userId", user_id.as_str())]).json(&body);
        let (info, item): (Info, Result<crate::dto::Item>) = tokio::join!(
            async { self.send::<Info>(request).await.unwrap_or_default() },
            self.item(item_id)
        );
        if let Some(code) = &info.error_code {
            eprintln!("playback: {item_id}: the server says {code}");
        }
        let source = info.media_sources.into_iter().next().context("the server has no media for this")?;
        // what the server knows of the file, and what it decided: the first thing to read when something won't play
        let tracks: Vec<String> = source
            .media_streams
            .iter()
            .filter(|s| s.kind == "Video" || s.kind == "Audio")
            .map(|s| {
                let mut line = format!("{} #{} {}", s.kind.to_lowercase(), s.index, s.codec.as_deref().unwrap_or("?"));
                if let Some(profile) = &s.profile {
                    line.push_str(&format!(" {profile}"));
                }
                if let (Some(w), Some(h)) = (s.width, s.height) {
                    line.push_str(&format!(" {w}x{h}"));
                }
                if let Some(bits) = s.bit_depth {
                    line.push_str(&format!(" {bits}-bit"));
                }
                if let Some(ch) = s.channels {
                    line.push_str(&format!(" {ch}ch"));
                }
                if s.is_default {
                    line.push_str(" (default)");
                }
                line
            })
            .collect();
        eprintln!(
            "playback: {item_id}: {} · direct play {} · direct stream {} · asked: start {:.1}s, server-side {server_side}, audio {:?}, cap {:?} · {}",
            source.container.as_deref().unwrap_or("?"),
            source.supports_direct_play,
            source.supports_direct_stream,
            start.unwrap_or(0.0),
            audio_index,
            max_bitrate,
            tracks.join(", ")
        );
        if let Some(url) = &source.transcoding_url {
            let reasons = url.split(['?', '&']).find_map(|p| p.strip_prefix("TranscodeReasons=")).unwrap_or("none given");
            eprintln!("playback: {item_id}: the server would transcode because {reasons}");
        }
        let session = info.play_session_id.unwrap_or_default();
        let video = source.media_streams.iter().any(|s| s.kind == "Video");
        let (url, method) = if remux && video {
            (remux_url(&item_id, &source, &session, &self.device.id, audio_index, start_ticks), PlayMethod::Transcode)
        } else if direct && (source.supports_direct_play || source.supports_direct_stream) {
            let path = if video { "Videos" } else { "Audio" };
            let container = source.container.clone().unwrap_or_default();
            let ext = container.split(',').next().unwrap_or("");
            let mut url = format!(
                "/{path}/{item_id}/stream{}?static=true&mediaSourceId={}&playSessionId={session}&deviceId={}",
                if ext.is_empty() { String::new() } else { format!(".{ext}") },
                source.id,
                self.device.id
            );
            if let Some(index) = audio_index {
                url.push_str(&format!("&audioStreamIndex={index}"));
            }
            (url, if source.supports_direct_play { PlayMethod::DirectPlay } else { PlayMethod::DirectStream })
        } else if video {
            // converted by the server: a progressive H.264 MP4, capped at the quality asked (else generously)
            let bitrate = max_bitrate.unwrap_or(CONVERT_BITRATE);
            (convert_url(item_id, &source, &session, &self.device.id, audio_index, start_ticks, bitrate), PlayMethod::Transcode)
        } else {
            let mut url = source.transcoding_url.clone().context("the server can't stream this")?;
            if start_ticks > 0 && !url.to_ascii_lowercase().contains("starttimeticks=") {
                url.push_str(&format!("&StartTimeTicks={start_ticks}"));
            }
            (url, PlayMethod::Transcode)
        };
        let offset_secs = if method == PlayMethod::Transcode { start_ticks as f64 / TICKS } else { 0.0 };
        eprintln!("playback: {item_id}: playing by {method:?} from {:.1}s · {}", offset_secs, redact(&url));
        let subtitles: Vec<SubtitleTrack> = source
            .media_streams
            .iter()
            .filter(|s| s.kind == "Subtitle")
            .map(|s| SubtitleTrack {
                index: s.index,
                title: s.display_title.clone().or(s.title.clone()).or(s.language.clone()).unwrap_or_else(|| format!("#{}", s.index)),
                format: s.codec.clone().unwrap_or_default().to_ascii_lowercase(),
                default: s.is_default,
                forced: s.is_forced,
                url: s
                    .delivery_url
                    .as_deref()
                    .filter(|_| s.is_text_subtitle_stream)
                    .and_then(|path| self.media_url(path).ok()),
            })
            .collect();
        let audio = source
            .media_streams
            .iter()
            .filter(|s| s.kind == "Audio")
            .map(|s| AudioTrack {
                index: s.index,
                title: s.display_title.clone().or(s.language.clone()).unwrap_or_else(|| format!("#{}", s.index)),
                default: s.is_default,
            })
            .collect();
        let item = item.ok();
        let resume_ticks = item.as_ref().and_then(|item| item.user_data.as_ref()).map(|data| data.playback_position_ticks).unwrap_or(0);
        // the trickplay size nearest 320 px wide
        let trickplay = item
            .as_ref()
            .and_then(|item| item.trickplay.as_ref())
            .and_then(|all| all.get(&source.id).or_else(|| all.values().next()))
            .and_then(|sizes| sizes.values().min_by_key(|info| (info.width as i64 - 320).abs()).cloned())
            .and_then(|info| {
                let path = format!("/Videos/{item_id}/Trickplay/{}/{{n}}.jpg?mediaSourceId={}", info.width, source.id);
                let base = self.media_url(&path).ok()?;
                Some(Trickplay {
                    base,
                    width: info.width,
                    height: info.height,
                    columns: info.tile_width,
                    rows: info.tile_height,
                    count: info.thumbnail_count,
                    interval: info.interval as f64 / 1000.0,
                })
            });
        let fonts = source
            .media_attachments
            .iter()
            .filter(|a| {
                let name = a.file_name.as_deref().unwrap_or_default().to_ascii_lowercase();
                let mime = a.mime_type.as_deref().unwrap_or_default();
                let codec = a.codec.as_deref().unwrap_or_default();
                mime.contains("font") || ["ttf", "otf"].contains(&codec) || [".ttf", ".otf", ".ttc"].iter().any(|e| name.ends_with(e))
            })
            .filter_map(|a| {
                let path = a.delivery_url.clone().unwrap_or_else(|| format!("/Videos/{item_id}/{}/Attachments/{}", source.id, a.index));
                Some((a.file_name.clone().unwrap_or_default(), self.media_url(&path).ok()?))
            })
            .collect();
        let default_subtitle = source.default_subtitle_stream_index.map(|index| subtitles.iter().position(|s: &SubtitleTrack| s.index == index));
        Ok(Stream {
            fonts,
            default_subtitle,
            trickplay,
            offset_secs,
            item_id: item_id.to_string(),
            media_source_id: source.id,
            play_session_id: session,
            url: self.media_url(&url)?,
            method,
            duration_secs: source.run_time_ticks.unwrap_or(0) as f64 / TICKS,
            resume_secs: resume_ticks as f64 / TICKS,
            subtitles,
            audio,
            video,
            // the copy is MPEG-TS, which carries H.264, HEVC and MPEG-2 (not AV1 or VP9: those are converted)
            copyable: source.media_streams.iter().filter(|s| s.kind == "Video").all(|s| {
                s.codec.as_deref().is_some_and(|c| ["h264", "hevc", "h265", "mpeg2video"].contains(&c.to_ascii_lowercase().as_str()))
            }),
        })
    }

    fn report_body(stream: &Stream, position_secs: f64, paused: bool) -> Value {
        json!({
            "ItemId": stream.item_id,
            "MediaSourceId": stream.media_source_id,
            "PlaySessionId": stream.play_session_id,
            "PositionTicks": (position_secs.max(0.0) * TICKS) as i64,
            "IsPaused": paused,
            "PlayMethod": stream.method.wire(),
            "CanSeek": true,
        })
    }

    pub async fn report_start(&self, stream: &Stream, position_secs: f64) -> Result<()> {
        self.send_empty(self.request(Method::POST, "/Sessions/Playing").json(&Self::report_body(stream, position_secs, false))).await
    }

    pub async fn report_progress(&self, stream: &Stream, position_secs: f64, paused: bool) -> Result<()> {
        let body = Self::report_body(stream, position_secs, paused);
        self.send_empty(self.request(Method::POST, "/Sessions/Playing/Progress").json(&body)).await
    }

    /// Playback ended: the server stops any transcode and keeps the position (or marks it watched near the end).
    pub async fn report_stopped(&self, stream: &Stream, position_secs: f64) -> Result<()> {
        self.send_empty(self.request(Method::POST, "/Sessions/Playing/Stopped").json(&Self::report_body(stream, position_secs, false))).await
    }

    /// The parts of an item the server knows (intro, recap, credits…), from `/MediaSegments` (10.10 and later; the
    /// intro-skipper plugin fills it too). Older servers have none.
    /// The skippable parts of an item: its media segments (from the server's segment providers), else what the
    /// file's chapter names say ("Opening", "ED", "Credits"…).
    pub async fn segments(&self, item_id: &str) -> Vec<Segment> {
        #[derive(Deserialize, Default)]
        #[serde(rename_all = "PascalCase", default)]
        struct Reply {
            items: Vec<serde_json::Value>,
        }
        let reply: Result<Reply> = self.get(&format!("/MediaSegments/{item_id}"), &[]).await;
        if let Err(error) = &reply {
            eprintln!("kipper: media segments for {item_id}: {error:#}");
        }
        let segments: Vec<Segment> = reply.unwrap_or_default().items.iter().filter_map(segment_of).collect();
        if !segments.is_empty() {
            return segments;
        }
        #[derive(Deserialize, Default)]
        #[serde(rename_all = "PascalCase", default)]
        struct WithChapters {
            chapters: Vec<Chapter>,
            run_time_ticks: Option<i64>,
        }
        let Ok(user_id) = self.user_id() else { return Vec::new() };
        let params = [("userId", user_id.to_string()), ("fields", "Chapters".to_string())];
        let item: WithChapters = self.get(&format!("/Items/{item_id}"), &params).await.unwrap_or_default();
        chapter_segments(&item.chapters, item.run_time_ticks.unwrap_or(0) as f64 / TICKS)
    }

    /// The episode after `item_id` in its series (across seasons), if there's one.
    pub async fn next_episode(&self, series_id: &str, item_id: &str) -> Result<Option<crate::dto::Item>> {
        let params = [
            ("userId", self.user_id()?.to_string()),
            ("startItemId", item_id.to_string()),
            ("limit", "2".to_string()),
            ("fields", "Overview".to_string()),
            ("enableUserData", "true".to_string()),
            ("enableImageTypes", "Primary,Thumb,Backdrop".to_string()),
        ];
        let result: crate::dto::QueryResult = self.get(&format!("/Shows/{series_id}/Episodes"), &params).await?;
        Ok(result.items.into_iter().find(|item| item.id != item_id))
    }

    /// The episode before `item_id` in its series (across seasons), if there's one.
    pub async fn previous_episode(&self, series_id: &str, item_id: &str) -> Result<Option<crate::dto::Item>> {
        let params = [
            ("userId", self.user_id()?.to_string()),
            // the one before, this one and the one after, in order
            ("adjacentTo", item_id.to_string()),
            ("fields", "Overview".to_string()),
            ("enableUserData", "true".to_string()),
            ("enableImageTypes", "Primary,Thumb,Backdrop".to_string()),
        ];
        let result: crate::dto::QueryResult = self.get(&format!("/Shows/{series_id}/Episodes"), &params).await?;
        let at = result.items.iter().position(|item| item.id == item_id);
        Ok(at.and_then(|at| at.checked_sub(1)).and_then(|before| result.items.into_iter().nth(before)))
    }

    /// Songs like this one (or this album's, or artist's): Jellyfin's Instant Mix.
    pub async fn instant_mix(&self, id: &str) -> Result<Vec<crate::dto::Item>> {
        let params = [
            ("userId", self.user_id()?.to_string()),
            ("limit", "60".to_string()),
            ("fields", "Genres".to_string()),
            ("enableImageTypes", "Primary,Backdrop".to_string()),
        ];
        let result: crate::dto::QueryResult = self.get(&format!("/Items/{id}/InstantMix"), &params).await?;
        Ok(result.items)
    }

    /// A song's lyrics: lines, each with its start in seconds when they're synced. Empty when there are none.
    pub async fn lyrics(&self, id: &str) -> Vec<(Option<f64>, String)> {
        #[derive(Deserialize, Default)]
        #[serde(rename_all = "PascalCase", default)]
        struct Line {
            text: String,
            start: Option<i64>,
        }
        #[derive(Deserialize, Default)]
        #[serde(rename_all = "PascalCase", default)]
        struct Reply {
            lyrics: Vec<Line>,
        }
        let reply: Reply = self.get(&format!("/Audio/{id}/Lyrics"), &[]).await.unwrap_or_default();
        reply.lyrics.into_iter().map(|line| (line.start.map(|t| t as f64 / TICKS), line.text)).collect()
    }

    /// Asks the server to scan every library for new and changed files (an administrator's to ask).
    pub async fn refresh_libraries(&self) -> Result<()> {
        self.send_empty(self.request(Method::POST, "/Library/Refresh")).await
    }

    /// The user's playback preferences, kept on the server (so every app follows them).
    pub async fn prefs(&self) -> Result<Prefs> {
        let user: Value = self.get(&format!("/Users/{}", self.user_id()?), &[]).await?;
        let c = &user["Configuration"];
        let text = |key: &str| c[key].as_str().unwrap_or_default().to_string();
        Ok(Prefs { audio_language: text("AudioLanguagePreference"), subtitle_language: text("SubtitleLanguagePreference"), subtitle_mode: text("SubtitleMode") })
    }

    /// Saves the preferences, keeping the rest of the user's configuration as it is.
    pub async fn set_prefs(&self, prefs: &Prefs) -> Result<()> {
        let user_id = self.user_id()?.to_string();
        let user: Value = self.get(&format!("/Users/{user_id}"), &[]).await?;
        let mut config = user["Configuration"].clone();
        if !config.is_object() {
            anyhow::bail!("the server didn't send its configuration");
        }
        config["AudioLanguagePreference"] = prefs.audio_language.clone().into();
        config["SubtitleLanguagePreference"] = prefs.subtitle_language.clone().into();
        config["SubtitleMode"] = prefs.subtitle_mode.clone().into();
        self.send_empty(self.request(Method::POST, &format!("/Users/{user_id}/Configuration")).json(&config)).await
    }

    /// A subtitle file's bytes.
    pub async fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        Ok(self.http.get(url).send().await?.error_for_status()?.bytes().await?.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trickplay_finds_the_sheet_and_the_tile() {
        let t = Trickplay { base: "http://x/{n}.jpg".into(), width: 320, height: 180, columns: 10, rows: 10, count: 250, interval: 10.0 };
        let (url, uv) = t.at(0.0).unwrap();
        assert_eq!((url.as_str(), uv), ("http://x/0.jpg", [0.0, 0.0, 0.1, 0.1]));
        // thumbnail 123: sheet 1, row 2, column 3
        let (url, uv) = t.at(1235.0).unwrap();
        assert_eq!(url, "http://x/1.jpg");
        assert!((uv[0] - 0.3).abs() < 1e-6 && (uv[1] - 0.2).abs() < 1e-6);
        // the last sheet holds 50: five rows tall
        let (url, uv) = t.at(2400.0).unwrap();
        assert_eq!(url, "http://x/2.jpg");
        assert!((uv[3] - uv[1] - 0.2).abs() < 1e-6, "{uv:?}");
    }

    #[test]
    fn the_tv_profile_keeps_subtitles_apart_and_transcodes_to_hls() {
        let profile = device_profile(Profile::LgTv);
        let subs = profile["SubtitleProfiles"].as_array().unwrap();
        assert!(subs.iter().any(|s| s["Format"] == "ass" && s["Method"] == "External"), "ASS isn't burned in");
        assert_eq!(profile["TranscodingProfiles"][0]["Protocol"], "hls");
        assert!(!profile["DirectPlayProfiles"][0]["AudioCodec"].as_str().unwrap().contains("dts"), "the B3 has no DTS");
    }

    #[test]
    fn segments_are_read_with_their_type_as_a_name_or_a_number() {
        let named = serde_json::json!({"Type": "Intro", "StartTicks": 600_000_000i64, "EndTicks": 1_500_000_000i64});
        let numbered = serde_json::json!({"Type": 4, "StartTicks": 13_000_000_000i64, "EndTicks": 14_000_000_000i64});
        assert_eq!(segment_of(&named).map(|s| (s.kind, s.start_secs, s.end_secs)), Some(("Intro".into(), 60.0, 150.0)));
        assert_eq!(segment_of(&numbered).map(|s| s.kind), Some("Outro".into()));
    }

    #[test]
    fn chapter_names_mark_openings_and_credits() {
        let ch = |secs: i64, name: &str| Chapter { start_position_ticks: secs * 10_000_000, name: Some(name.into()) };
        let chapters = [ch(0, "Prologue"), ch(90, "Opening"), ch(180, "Part A"), ch(1200, "ED"), ch(1290, "Preview")];
        let found: Vec<(String, f64, f64)> = chapter_segments(&chapters, 1320.0).into_iter().map(|s| (s.kind, s.start_secs, s.end_secs)).collect();
        assert_eq!(found, vec![("Intro".into(), 90.0, 180.0), ("Outro".into(), 1200.0, 1290.0), ("Preview".into(), 1290.0, 1320.0)]);
        assert!(chapter_segments(&[ch(0, "Chapter 1"), ch(300, "Chapter 2")], 600.0).is_empty(), "plain chapters skip nothing");
    }

    #[test]
    fn a_logged_url_hides_the_token() {
        assert_eq!(redact("http://nas/videos/x/master.m3u8?MediaSourceId=x&ApiKey=secret&a=1"), "http://nas/videos/x/master.m3u8?MediaSourceId=x&ApiKey=…&a=1");
        assert_eq!(redact("http://nas/Videos/x/stream.mkv?static=true&api_key=secret"), "http://nas/Videos/x/stream.mkv?static=true&api_key=…");
    }

    #[test]
    fn a_remux_copies_the_video_into_mp4_from_the_start_asked() {
        let source = Source {
            id: "src".into(),
            media_streams: vec![
                MediaStream { kind: "Video".into(), index: 0, codec: Some("av1".into()), ..Default::default() },
                MediaStream { kind: "Audio".into(), index: 1, codec: Some("opus".into()), ..Default::default() },
                MediaStream { kind: "Audio".into(), index: 2, codec: Some("aac".into()), ..Default::default() },
            ],
            default_audio_stream_index: Some(1),
            ..Default::default()
        };
        let url = remux_url("item", &source, "ps", "dev", None, 4_550_000_000);
        assert!(url.starts_with("/Videos/item/stream.ts?static=false"));
        for part in ["VideoCodec=av1", "AllowVideoStreamCopy=true", "AudioCodec=aac", "AllowAudioStreamCopy=false", "AudioStreamIndex=1", "StartTimeTicks=4550000000", "playSessionId=ps", "mediaSourceId=src"] {
            assert!(url.contains(part), "{part} in {url}");
        }
        let english = remux_url("item", &source, "ps", "dev", Some(2), 0);
        assert!(english.contains("AudioCodec=aac") && english.contains("AllowAudioStreamCopy=true"), "AAC goes as it is");
        assert!(english.contains("AudioStreamIndex=2") && !english.contains("StartTimeTicks"));
        let converted = convert_url("item", &source, "ps", "dev", None, 4_550_000_000, 8_000_000);
        assert!(converted.starts_with("/Videos/item/stream.ts?static=false"), "progressive TS, not the server's HLS: {converted}");
        for part in ["VideoCodec=h264", "AllowVideoStreamCopy=false", "VideoBitrate=7808000", "AudioCodec=aac", "StartTimeTicks=4550000000"] {
            assert!(converted.contains(part), "{part} in {converted}");
        }
    }
}

