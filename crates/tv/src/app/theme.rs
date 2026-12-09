//! Colours, sizes and the text the screens share. The Crunchy fork's look (near-black, picture-led, a white pill for
//! the focus) with Kipper's mint in place of Crunchyroll orange.

use kipper_jf::api::RowSpec;
use kipper_jf::model::{Card, Kind};

use crate::gfx::Color;

use super::i18n::{self, Text, singular, t, tr};

pub const BG: Color = Color::rgb(0x0b0b0e);
pub const TEXT: Color = Color::rgb(0xf5f5f7);
pub const MUTED: Color = Color(0.92, 0.92, 0.96, 0.6);
pub const DIM: Color = Color(0.92, 0.92, 0.96, 0.42);
pub const SURFACE: Color = Color::rgb(0x1c1c21);
/// Kipper's accent: eyebrows, progress, badges, the mark.
pub const ACCENT: Color = Color::rgb(0x4fd1c5);
pub const GOLD: Color = Color::rgb(0xffc94d);
/// A control at rest: a light veil over whatever is behind.
pub const VEIL: Color = Color(1.0, 1.0, 1.0, 0.12);
pub const VEIL_STRONG: Color = Color(1.0, 1.0, 1.0, 0.22);

/// Side margin of every screen.
pub const PAD: f32 = 48.0;
pub const CARD_W: f32 = 384.0;
pub const CARD_H: f32 = 216.0;
/// Card plus the gap to the next one.
pub const CARD_STEP: f32 = 432.0;
pub const RADIUS: f32 = 14.0;

/// A home row's title, in the interface's language for the rows we name.
pub fn row_title(spec: &RowSpec) -> Text {
    match spec {
        RowSpec::ContinueWatching => Text::Key("Continue watching"),
        RowSpec::NextUp => Text::Key("Next up"),
        RowSpec::Libraries => Text::Key("My libraries"),
        RowSpec::Latest { name, .. } => Text::Plain(tr!("Latest in {}", name)),
    }
}

/// The line under a card's title: "S1 · E5 — Name", "2023 · 2 seasons", "2019 · Film", an album's artist.
pub fn card_subtitle(card: &Card) -> String {
    match card.kind {
        Kind::Episode => match &card.episode {
            Some(episode) => {
                let mut out = tr!("S{}", episode.season);
                if !episode.number.is_empty() {
                    out.push_str(&format!(" · {}", tr!("E{}", episode.number)));
                }
                if !episode.name.is_empty() {
                    out.push_str(&format!(" — {}", episode.name));
                }
                out
            }
            None => String::new(),
        },
        Kind::Series => {
            let mut parts = Vec::new();
            if let Some(year) = card.year {
                parts.push(year.to_string());
            }
            if let Some(seasons) = card.season_count.filter(|count| *count > 0) {
                parts.push(seasons_text(seasons));
            }
            parts.join(" · ")
        }
        Kind::Movie | Kind::Video => match card.year {
            Some(year) => format!("{year} · {}", t("Film")),
            None => t("Film").into(),
        },
        Kind::Album => {
            let mut parts: Vec<String> = card.artist.iter().cloned().collect();
            if let Some(year) = card.year {
                parts.push(year.to_string());
            }
            parts.join(" · ")
        }
        Kind::Song => card.artist.clone().unwrap_or_default(),
        Kind::Artist => t("Artist").into(),
        Kind::BoxSet => card.episode_count.map(|n| tr!("{} items", n)).unwrap_or_else(|| t("Collection").into()),
        Kind::Playlist => card.episode_count.map(|n| tr!("{} items", n)).unwrap_or_else(|| t("Playlist").into()),
        Kind::Library => t("Library").into(),
        Kind::Person => card.description.clone(),
        Kind::Season => String::new(),
    }
}

pub fn seasons_text(count: u32) -> String {
    if singular(count) { tr!("{} season", count) } else { tr!("{} seasons", count) }
}

/// "1 title", "12 titles".
pub fn titles_text(count: usize) -> String {
    if singular(count as u32) { tr!("{} title", count) } else { tr!("{} titles", count) }
}

pub fn episodes_text(count: u32) -> String {
    if singular(count) { tr!("{} episode", count) } else { tr!("{} episodes", count) }
}

/// "7.8", or "7,8" where the decimal mark is a comma.
pub fn rating_text(rating: f32) -> String {
    i18n::one_decimal(rating)
}

/// What kind of thing it is, for the eyebrow over a hero.
pub fn eyebrow(kind: Kind) -> &'static str {
    match kind {
        Kind::Movie | Kind::Video => t("FILM"),
        Kind::Album => t("ALBUM"),
        Kind::Artist => t("ARTIST"),
        Kind::Song => t("SONG"),
        Kind::BoxSet => t("COLLECTION"),
        Kind::Playlist => t("PLAYLIST"),
        Kind::Library => t("LIBRARY"),
        Kind::Person => t("PERSON"),
        Kind::Episode => t("EPISODE"),
        Kind::Series | Kind::Season => t("SERIES"),
    }
}

/// Moves `current` toward `target`, frame-rate independent (`speed` per second).
pub fn approach(current: f32, target: f32, dt: f32, speed: f32) -> f32 {
    let t = 1.0 - (-dt * speed).exp();
    let next = current + (target - current) * t;
    if (target - next).abs() < 0.5 { target } else { next }
}
