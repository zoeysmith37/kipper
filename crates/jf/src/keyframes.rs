//! Where an AV1 MKV can really be started from.
//!
//! An MKV marks its seek points in its Cues. In many AV1 encodes ("open GOP") a marked point is a frame a decoder
//! can't start from: an intra-only frame, or one that shows a frame decoded earlier. A copy the server starts there
//! plays sound over a black picture until the next true key frame, seconds later (the TV's own seeks in such a file
//! fail outright). So before asking for a copy, the Cues are read, and the first bytes of the frames they mark, a
//! few kilobytes at a time, to find the last true key frame before the time wanted.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::Method;

use crate::client::Client;

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const INFO: u32 = 0x1549_A966;
const TIMECODE_SCALE: u32 = 0x2A_D7B1;
const TRACKS: u32 = 0x1654_AE6B;
const TRACK_ENTRY: u32 = 0xAE;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_TYPE: u32 = 0x83;
const CODEC_ID: u32 = 0x86;
const CUES: u32 = 0x1C53_BB6B;
const CUE_POINT: u32 = 0xBB;
const CUE_TIME: u32 = 0xB3;
const CUE_TRACK_POSITIONS: u32 = 0xB7;
const CUE_TRACK: u32 = 0xF7;
const CUE_CLUSTER_POSITION: u32 = 0xF1;
const CUE_RELATIVE_POSITION: u32 = 0xF0;
const CLUSTER: u32 = 0x1F43_B675;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;

/// Bytes read at a time.
const CHUNK: u64 = 64 * 1024;
/// Marked points looked at, back from the time wanted, before giving up.
const LOOK_BACK: usize = 16;

/// An element: its ID, where its data starts and how long it is (`None`: unknown, to the end of its parent).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Element {
    id: u32,
    at: usize,
    data: usize,
    size: Option<u64>,
}

/// A variable-length integer at `at`: its value (with the length marker kept for IDs) and its length.
fn vint(bytes: &[u8], at: usize, keep_marker: bool) -> Option<(u64, usize)> {
    let first = *bytes.get(at)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let mut value = if keep_marker { first as u64 } else { (first as u64) & (0xFF >> len) };
    for i in 1..len {
        value = (value << 8) | *bytes.get(at + i)? as u64;
    }
    Some((value, len))
}

fn element(bytes: &[u8], at: usize) -> Option<Element> {
    let (id, id_len) = vint(bytes, at, true)?;
    let (size, size_len) = vint(bytes, at + id_len, false)?;
    let unknown = size == (1u64 << (7 * size_len)) - 1;
    Some(Element { id: id as u32, at, data: at + id_len + size_len, size: (!unknown).then_some(size) })
}

/// The elements one after another in `bytes[from..to]` (as far as their headers can be read).
fn children(bytes: &[u8], from: usize, to: usize) -> Vec<Element> {
    let mut out = Vec::new();
    let mut at = from;
    while at < to.min(bytes.len()) {
        let Some(e) = element(bytes, at) else { break };
        out.push(e);
        match e.size {
            Some(size) => at = e.data + size as usize,
            None => break,
        }
    }
    out
}

fn uint(bytes: &[u8], e: &Element) -> Option<u64> {
    let size = e.size? as usize;
    let data = bytes.get(e.data..e.data + size)?;
    (size <= 8).then(|| data.iter().fold(0u64, |v, b| (v << 8) | *b as u64))
}

fn end(e: &Element, bytes: &[u8]) -> usize {
    e.size.map_or(bytes.len(), |s| e.data + s as usize).min(bytes.len())
}

/// What the start of the file says: where the segment's data starts, the time unit, the video track, and where the
/// Info, Tracks and Cues are (from the segment's data start) when they aren't in these first bytes.
#[derive(Debug, Default, PartialEq)]
struct Head {
    segment: usize,
    timecode_scale: Option<u64>,
    video: Option<(u64, String)>,
    tracks_at: Option<u64>,
    cues_at: Option<u64>,
}

fn head(bytes: &[u8]) -> Result<Head> {
    let ebml = element(bytes, 0).context("not EBML")?;
    if ebml.id != EBML {
        bail!("not an MKV");
    }
    let segment = element(bytes, end(&ebml, bytes)).context("no segment")?;
    if segment.id != SEGMENT {
        bail!("no segment");
    }
    let mut head = Head { segment: segment.data, ..Default::default() };
    for e in children(bytes, segment.data, end(&segment, bytes)) {
        match e.id {
            SEEK_HEAD => {
                for seek in children(bytes, e.data, end(&e, bytes)).iter().filter(|s| s.id == SEEK) {
                    let fields = children(bytes, seek.data, end(seek, bytes));
                    let id = fields.iter().find(|f| f.id == SEEK_ID).and_then(|f| uint(bytes, f));
                    let position = fields.iter().find(|f| f.id == SEEK_POSITION).and_then(|f| uint(bytes, f));
                    match (id, position) {
                        (Some(id), Some(at)) if id == CUES as u64 => head.cues_at = Some(at),
                        (Some(id), Some(at)) if id == TRACKS as u64 => head.tracks_at = Some(at),
                        _ => {}
                    }
                }
            }
            INFO => {
                let scale = children(bytes, e.data, end(&e, bytes)).into_iter().find(|f| f.id == TIMECODE_SCALE);
                head.timecode_scale = scale.and_then(|f| uint(bytes, &f));
            }
            TRACKS if end(&e, bytes) == e.data + e.size.unwrap_or(0) as usize => head.video = video_track(bytes, &e),
            _ => {}
        }
    }
    Ok(head)
}

/// The video track in a Tracks element: its number and codec.
fn video_track(bytes: &[u8], tracks: &Element) -> Option<(u64, String)> {
    children(bytes, tracks.data, end(tracks, bytes)).iter().filter(|t| t.id == TRACK_ENTRY).find_map(|entry| {
        let fields = children(bytes, entry.data, end(entry, bytes));
        let number = fields.iter().find(|f| f.id == TRACK_NUMBER).and_then(|f| uint(bytes, f))?;
        let kind = fields.iter().find(|f| f.id == TRACK_TYPE).and_then(|f| uint(bytes, f))?;
        let codec = fields.iter().find(|f| f.id == CODEC_ID).and_then(|f| bytes.get(f.data..f.data + f.size? as usize))?;
        (kind == 1).then(|| (number, String::from_utf8_lossy(codec).trim_end_matches('\0').to_string()))
    })
}

/// A marked point of the video track: its time (in the file's units), its cluster (from the segment's data start),
/// and where its frame is in that cluster's data, when the file says.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cue {
    time: u64,
    cluster: u64,
    relative: Option<u64>,
}

fn cues(bytes: &[u8], cues: &Element, track: u64) -> Vec<Cue> {
    let mut out = Vec::new();
    for point in children(bytes, cues.data, end(cues, bytes)).iter().filter(|p| p.id == CUE_POINT) {
        let fields = children(bytes, point.data, end(point, bytes));
        let Some(time) = fields.iter().find(|f| f.id == CUE_TIME).and_then(|f| uint(bytes, f)) else { continue };
        for position in fields.iter().filter(|f| f.id == CUE_TRACK_POSITIONS) {
            let inner = children(bytes, position.data, end(position, bytes));
            let field = |id| inner.iter().find(|f| f.id == id).and_then(|f| uint(bytes, f));
            if field(CUE_TRACK) == Some(track)
                && let Some(cluster) = field(CUE_CLUSTER_POSITION)
            {
                out.push(Cue { time, cluster, relative: field(CUE_RELATIVE_POSITION) });
            }
        }
    }
    out.sort_by_key(|c| c.time);
    out
}

/// A block's frame data, if `bytes[at..]` holds a SimpleBlock or a BlockGroup of `track`.
fn block_frame(bytes: &[u8], at: usize, track: u64) -> Option<&[u8]> {
    let e = element(bytes, at)?;
    let block = match e.id {
        SIMPLE_BLOCK => e,
        BLOCK_GROUP => children(bytes, e.data, end(&e, bytes)).into_iter().find(|c| c.id == BLOCK)?,
        _ => return None,
    };
    let (number, len) = vint(bytes, block.data, false)?;
    // the track, then a 2-byte timecode and the flags (no lacing for video)
    let frame = block.data + len + 3;
    (number == track).then(|| &bytes[frame.min(bytes.len())..end(&block, bytes)])
}

/// The first video frame in a cluster's first bytes (`bytes` starts at the cluster).
fn first_frame_in_cluster(bytes: &[u8], track: u64) -> Option<&[u8]> {
    let cluster = element(bytes, 0).filter(|e| e.id == CLUSTER)?;
    children(bytes, cluster.data, end(&cluster, bytes)).iter().find_map(|e| block_frame(bytes, e.at, track))
}

/// What an AV1 frame is, from the start of its temporal unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Av1Frame {
    /// a key frame: a decoder can start here
    Key,
    Inter,
    /// intra-only: no references, but no reset either (an open GOP's "key" frame); a decoder can't start here
    IntraOnly,
    Switch,
    /// shows a frame decoded earlier
    ShowExisting,
}

/// The first frame's kind in a temporal unit's OBUs (MKV's low-overhead format, sizes in each header).
pub fn av1_frame(data: &[u8]) -> Option<Av1Frame> {
    let mut at = 0;
    let mut reduced_still = false;
    while at < data.len() {
        let header = data[at];
        let kind = (header >> 3) & 0x0F;
        let extension = header & 0x04 != 0;
        let has_size = header & 0x02 != 0;
        let mut payload = at + 1 + extension as usize;
        let size = if has_size {
            let (size, len) = leb128(data, payload)?;
            payload += len;
            size as usize
        } else {
            data.len() - payload
        };
        let body = data.get(payload..(payload + size).min(data.len()))?;
        match kind {
            // a sequence header: seq_profile(3) still_picture(1) reduced_still_picture_header(1)
            1 => reduced_still = body.first().is_some_and(|b| b & 0x08 != 0),
            // a frame header, or a frame (header and tiles)
            3 | 6 => {
                if reduced_still {
                    return Some(Av1Frame::Key);
                }
                let first = *body.first()?;
                if first & 0x80 != 0 {
                    return Some(Av1Frame::ShowExisting);
                }
                return Some(match (first >> 5) & 0x03 {
                    0 => Av1Frame::Key,
                    1 => Av1Frame::Inter,
                    2 => Av1Frame::IntraOnly,
                    _ => Av1Frame::Switch,
                });
            }
            _ => {}
        }
        at = payload + size;
    }
    None
}

fn leb128(data: &[u8], at: usize) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for i in 0..8 {
        let byte = *data.get(at + i)?;
        value |= ((byte & 0x7F) as u64) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

impl Client {
    /// The file's bytes `from..from + len` (fewer at its end).
    async fn file_bytes(&self, path: &str, from: u64, len: u64) -> Result<Vec<u8>> {
        let request = self.request(Method::GET, path).header("Range", format!("bytes={from}-{}", from + len - 1));
        let response = request.send().await?.error_for_status()?;
        Ok(response.bytes().await?.to_vec())
    }

    /// The last true key frame at or before `target` seconds in an AV1 MKV, if its Cues and frames can be read (a
    /// second at most). `None` leaves the start as it was.
    pub async fn av1_key_before(&self, item_id: &str, source_id: &str, target: f64) -> Option<f64> {
        let url = format!("/Videos/{item_id}/stream.mkv?static=true&mediaSourceId={source_id}");
        match tokio::time::timeout(Duration::from_secs(3), self.find_key(&url, target)).await {
            Ok(Ok(found)) => Some(found),
            Ok(Err(e)) => {
                eprintln!("keyframes: {item_id}: left at {target:.1} s ({e:#})");
                None
            }
            Err(_) => {
                eprintln!("keyframes: {item_id}: left at {target:.1} s (too slow)");
                None
            }
        }
    }

    async fn find_key(&self, url: &str, target: f64) -> Result<f64> {
        let start = self.file_bytes(url, 0, CHUNK * 4).await?;
        let mut head = head(&start)?;
        let segment = head.segment as u64;
        if head.video.is_none() {
            let at = head.tracks_at.context("no Tracks")?;
            let bytes = self.file_bytes(url, segment + at, CHUNK).await?;
            let tracks = element(&bytes, 0).filter(|e| e.id == TRACKS).context("no Tracks there")?;
            head.video = video_track(&bytes, &tracks);
        }
        let (track, codec) = head.video.context("no video track")?;
        if codec != "V_AV1" {
            bail!("{codec}, not AV1");
        }
        let scale = head.timecode_scale.unwrap_or(1_000_000) as f64 / 1e9;
        let cues_at = segment + head.cues_at.context("no Cues in the SeekHead")?;
        let first = self.file_bytes(url, cues_at, 16).await?;
        let element_head = element(&first, 0).filter(|e| e.id == CUES).context("no Cues there")?;
        let size = element_head.data as u64 + element_head.size.context("Cues of unknown size")?;
        let bytes = self.file_bytes(url, cues_at, size).await?;
        let points = cues(&bytes, &element(&bytes, 0).context("Cues")?, track);
        let wanted = (target / scale).round() as u64;
        let before = points.partition_point(|c| c.time <= wanted);
        let mut seen = Vec::new();
        for cue in points[..before].iter().rev().take(LOOK_BACK) {
            let at = segment + cue.cluster;
            let bytes = self.file_bytes(url, at, CHUNK).await?;
            let frame = match cue.relative {
                Some(relative) => {
                    let cluster = element(&bytes, 0).filter(|e| e.id == CLUSTER).context("no cluster at a cue")?;
                    let block_at = cluster.data as u64 + relative;
                    if block_at + 256 <= bytes.len() as u64 {
                        block_frame(&bytes, block_at as usize, track).map(<[u8]>::to_vec)
                    } else {
                        let far = self.file_bytes(url, at + block_at, 4096).await?;
                        block_frame(&far, 0, track).map(<[u8]>::to_vec)
                    }
                }
                None => first_frame_in_cluster(&bytes, track).map(<[u8]>::to_vec),
            };
            let kind = frame.as_deref().and_then(av1_frame);
            let time = cue.time as f64 * scale;
            seen.push(format!("{time:.1} s {}", kind.map_or("?".into(), |k| format!("{k:?}"))));
            if kind == Some(Av1Frame::Key) {
                eprintln!("keyframes: from {time:.1} s for {target:.1} s (marked points: {})", seen.join(", "));
                return Ok(time);
            }
        }
        bail!("no key frame in the {} marked points before it: {}", seen.len(), seen.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An element with a one-byte size.
    fn el(id: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.push(0x80 | data.len() as u8);
        out.extend_from_slice(data);
        out
    }

    fn el_long(id: &[u8], data: &[u8]) -> Vec<u8> {
        // an 8-byte size, as muxers write for big elements
        let mut out = id.to_vec();
        out.push(0x01);
        out.extend_from_slice(&(data.len() as u64).to_be_bytes()[1..]);
        out.extend_from_slice(data);
        out
    }

    fn obu(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![(kind << 3) | 0x02, body.len() as u8];
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn frame_kinds_from_the_first_frame_header() {
        let seq = obu(1, &[0x00, 0x00]);
        // show_existing_frame 0, frame_type in the next two bits
        let key = [seq.clone(), obu(6, &[0b0000_0000, 0xFF])].concat();
        let intra = [seq.clone(), obu(6, &[0b0100_0000, 0xFF])].concat();
        let inter = obu(6, &[0b0010_0000]);
        let existing = obu(3, &[0b1000_0000]);
        assert_eq!(av1_frame(&key), Some(Av1Frame::Key));
        assert_eq!(av1_frame(&intra), Some(Av1Frame::IntraOnly), "an open GOP's marked point");
        assert_eq!(av1_frame(&inter), Some(Av1Frame::Inter));
        assert_eq!(av1_frame(&existing), Some(Av1Frame::ShowExisting));
        let still = [obu(1, &[0x08]), obu(6, &[0xFF])].concat();
        assert_eq!(av1_frame(&still), Some(Av1Frame::Key), "a reduced still picture is a key frame");
    }

    #[test]
    fn the_head_cues_and_a_clusters_first_frame() {
        let ebml = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"matroska"));
        let seek = |id: &[u8], at: u8| el(&[0x4D, 0xBB], &[el(&[0x53, 0xAB], id), el(&[0x53, 0xAC], &[at])].concat());
        let seek_head = el(&[0x11, 0x4D, 0x9B, 0x74], &[seek(&[0x1C, 0x53, 0xBB, 0x6B], 0x70), seek(&[0x16, 0x54, 0xAE, 0x6B], 0x40)].concat());
        let info = el(&[0x15, 0x49, 0xA9, 0x66], &el(&[0x2A, 0xD7, 0xB1], &[0x0F, 0x42, 0x40]));
        let video = el(&[0xAE], &[el(&[0xD7], &[1]), el(&[0x83], &[1]), el(&[0x86], b"V_AV1")].concat());
        let audio = el(&[0xAE], &[el(&[0xD7], &[2]), el(&[0x83], &[2]), el(&[0x86], b"A_OPUS")].concat());
        let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &[audio, video].concat());
        let file = [ebml.clone(), el_long(&[0x18, 0x53, 0x80, 0x67], &[seek_head, info, tracks].concat())].concat();
        let head = head(&file).unwrap();
        assert_eq!(head.segment, ebml.len() + 4 + 8);
        assert_eq!(head.timecode_scale, Some(1_000_000));
        assert_eq!(head.video, Some((1, "V_AV1".into())), "the video track, not the first");
        assert_eq!((head.cues_at, head.tracks_at), (Some(0x70), Some(0x40)));

        let point = |time: u8, track: u8, cluster: u8| {
            el(&[0xBB], &[el(&[0xB3], &[time]), el(&[0xB7], &[el(&[0xF7], &[track]), el(&[0xF1], &[cluster])].concat())].concat())
        };
        let cue_bytes = el(&[0x1C, 0x53, 0xBB, 0x6B], &[point(20, 1, 0x90), point(10, 1, 0x80), point(15, 2, 0x88)].concat());
        let found = cues(&cue_bytes, &element(&cue_bytes, 0).unwrap(), 1);
        assert_eq!(found.iter().map(|c| (c.time, c.cluster)).collect::<Vec<_>>(), [(10, 0x80), (20, 0x90)], "the video track's, in time order");

        // a cluster: its timecode, an audio block, then the video's key frame
        let frame = [obu(1, &[0x00]), obu(6, &[0x00, 0xAA])].concat();
        let block = |track: u8, data: &[u8]| el(&[0xA3], &[&[0x80 | track, 0, 0, 0x80][..], data].concat());
        let cluster = el_long(&[0x1F, 0x43, 0xB6, 0x75], &[el(&[0xE7], &[10]), block(2, &[1, 2, 3]), block(1, &frame)].concat());
        assert_eq!(first_frame_in_cluster(&cluster, 1).and_then(av1_frame), Some(Av1Frame::Key));
    }
}
