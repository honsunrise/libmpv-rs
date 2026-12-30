//! `libmpv-rs` — dynamic `libmpv` playback engine, pure-Rust `lofty` media metadata/cover inspector,
//! and pure-Rust SRT/WebVTT/ASS subtitle toolkit.
//!
//! - **Dynamic `libmpv` client bridge** ([`probe_libmpv`], [`MpvPlayer`]): loads `libmpv` at runtime
//!   via `libloading` with zero compile-time C library linking.
//! - **Pure-Rust media metadata & cover art** ([`inspect_media_metadata`], [`extract_cover_art`],
//!   [`save_cover_art`]): powered by `lofty`, works natively with zero `libmpv` dependency.
//! - **Pure-Rust subtitle engine** ([`parse_subtitles`], [`convert_subtitles`], [`shift_subtitles`],
//!   [`active_cues_at`], [`search_subtitles`]): parses, converts, shifts/scales, and searches SRT,
//!   WebVTT, and ASS/SSA documents natively.

#![deny(missing_docs)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod error;
pub mod metadata;
pub mod mpv_ffi;
pub mod player;
pub mod subtitle;
pub mod types;

pub use error::{MpvError, Result};
pub use metadata::{extract_cover_art, inspect_media_metadata, save_cover_art};
pub use mpv_ffi::probe_libmpv;
pub use player::MpvPlayer;
pub use subtitle::{
    active_cues_at, convert_subtitles, detect_subtitle_format, format_subtitles, parse_subtitles,
    search_subtitles, shift_subtitles,
};
pub use types::{
    ChapterInfo, CoverArtData, KeyValueOption, LibmpvProbeResult, MediaMetadata, MpvCreateOptions,
    PictureInfo, PlayerState, SavedCoverArt, ScreenshotMode, SeekMode, ShiftedSubtitles, SubtitleCue,
    SubtitleDocument, SubtitleFormat, SubtitleSearchMatch, TagPair, TrackInfo,
};
