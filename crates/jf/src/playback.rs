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

/// How to ask for a stream (all off: the server's own choice, from the start or where it was left).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StreamOptions {
    pub audio: Option<i32>,
    pub start: Option<f64>,
    pub server_side: bool,
    pub max_bitrate: Option<u64>,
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
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct Info {
    media_sources: Vec<Source>,
    play_session_id: Option<String>,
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
}

const TICKS: f64 = 10_000_000.0;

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
                {"Type": "Video", "Container": "ts", "Protocol": "hls", "VideoCodec": "hevc,h264", "AudioCodec": "aac,ac3,eac3",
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
        let StreamOptions { audio: audio_index, start, server_side, max_bitrate } = options;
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
        let source = info.media_sources.into_iter().next().context("the server has no media for this")?;
        let session = info.play_session_id.unwrap_or_default();
        let video = source.media_streams.iter().any(|s| s.kind == "Video");
        let (url, method) = if direct && (source.supports_direct_play || source.supports_direct_stream) {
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
        } else {
            let mut url = source.transcoding_url.clone().context("the server can't stream this")?;
            if start_ticks > 0 && !url.to_ascii_lowercase().contains("starttimeticks=") {
                url.push_str(&format!("&StartTimeTicks={start_ticks}"));
            }
            (url, PlayMethod::Transcode)
        };
        let offset_secs = if method == PlayMethod::Transcode { start_ticks as f64 / TICKS } else { 0.0 };
        let subtitles = source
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
        let resume_ticks = item.ok().and_then(|item| item.user_data).map(|data| data.playback_position_ticks).unwrap_or(0);
        Ok(Stream {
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
    pub async fn segments(&self, item_id: &str) -> Vec<Segment> {
        #[derive(Deserialize, Default)]
        #[serde(rename_all = "PascalCase", default)]
        struct Wire {
            #[serde(rename = "Type")]
            kind: String,
            start_ticks: i64,
            end_ticks: i64,
        }
        #[derive(Deserialize, Default)]
        #[serde(rename_all = "PascalCase", default)]
        struct Reply {
            items: Vec<Wire>,
        }
        let reply: Reply = self.get(&format!("/MediaSegments/{item_id}"), &[]).await.unwrap_or_default();
        reply
            .items
            .into_iter()
            .filter(|s| s.end_ticks > s.start_ticks)
            .map(|s| Segment { kind: s.kind, start_secs: s.start_ticks as f64 / TICKS, end_secs: s.end_ticks as f64 / TICKS })
            .collect()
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

    /// A subtitle file's bytes.
    pub async fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        Ok(self.http.get(url).send().await?.error_for_status()?.bytes().await?.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tv_profile_keeps_subtitles_apart_and_transcodes_to_hls() {
        let profile = device_profile(Profile::LgTv);
        let subs = profile["SubtitleProfiles"].as_array().unwrap();
        assert!(subs.iter().any(|s| s["Format"] == "ass" && s["Method"] == "External"), "ASS isn't burned in");
        assert_eq!(profile["TranscodingProfiles"][0]["Protocol"], "hls");
        assert!(!profile["DirectPlayProfiles"][0]["AudioCodec"].as_str().unwrap().contains("dts"), "the B3 has no DTS");
    }
}
