//! Native Shell (`nshm`) dynamic `libmpv` playback, media metadata/cover art inspection, and
//! SRT/WebVTT/ASS subtitle module backed by [`libmpv_rs`].
//!
//! `nsh-mpv` re-exports the pure-Rust [`libmpv_rs`] crate and wraps it with Native Shell capability
//! enforcement (`capabilities.application`, `capabilities.fs.read`, `capabilities.fs.write`, and
//! `capabilities.network`) plus JS/TSX bindings exported under `"nsh-mpv"`.

#![deny(missing_docs)]
#![forbid(unsafe_code)]

#[cfg(feature = "nsh")]
pub mod nsh_api;

pub use libmpv_rs::{
    ChapterInfo, CoverArtData, KeyValueOption, LibmpvProbeResult, MediaMetadata, MpvCreateOptions, MpvError,
    MpvPlayer, PictureInfo, PlayerState, Result, SavedCoverArt, ScreenshotMode, SeekMode, ShiftedSubtitles,
    SubtitleCue, SubtitleDocument, SubtitleFormat, SubtitleSearchMatch, TagPair, TrackInfo, active_cues_at,
    convert_subtitles, detect_subtitle_format, extract_cover_art, format_subtitles, inspect_media_metadata,
    parse_subtitles, probe_libmpv, save_cover_art, search_subtitles, shift_subtitles,
};
#[cfg(feature = "nsh")]
pub use nsh_api::{
    Mpv, MpvPlayer as NshMpvPlayer, authorize_application_access, authorize_fs_path, authorize_media_url,
    authorize_property_write, authorize_raw_command,
};

/// Native Shell (`nshm`) entry point exporting `Mpv` and `MpvPlayer` under `"nsh-mpv"`.
#[cfg(feature = "nsh")]
#[nsh_core::element::native_module("nsh-mpv")]
fn native(registry: &mut nsh_core::element::Registry) {
    registry.module::<nsh_api::Mpv>().class::<nsh_api::MpvPlayer>();
}
