//! Kipper's Jellyfin side: a small typed client ([`client`]), the wire types it reads ([`dto`]), the plain data the
//! screens draw ([`model`]), the calls the worker makes in the screens' terms ([`api`]), the built-in demo library
//! ([`demo`]) and the subtitle parser ([`subtitles`]). No UI and no rendering here.

pub mod api;
pub mod client;
pub mod demo;
pub mod dto;
pub mod keyframes;
pub mod model;
pub mod playback;
pub mod subtitles;

pub use client::{Client, Device, Session};
