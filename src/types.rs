//! Public data models, options, and result payloads for `libmpv-rs`.

#![forbid(unsafe_code)]

#[cfg(feature = "nsh")]
use nsh_core::element::{JsObject, PropEnum};
use serde::{Deserialize, Serialize};

/// Seek positioning mode passed to `seek(seconds, mode)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "nsh", derive(PropEnum))]
pub enum SeekMode {
    /// Seek to an absolute timestamp in seconds from the start of the stream.
    #[default]
    Absolute,
    /// Seek by a relative delta in seconds from the current playback position.
    Relative,
    /// Seek to a percentage position (`0.0..=100.0`) within the stream duration.
    Percent,
}

impl SeekMode {
    /// Returns the corresponding `libmpv` `seek` command flag string.
    pub(crate) fn as_mpv_flag(self) -> &'static str {
        match self {
            Self::Absolute => "absolute",
            Self::Relative => "relative",
            Self::Percent => "absolute-percent",
        }
    }
}

/// Frame capture layer passed to `takeScreenshot(path, mode)`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "nsh", derive(PropEnum))]
pub enum ScreenshotMode {
    /// Capture the video frame with rendered subtitles.
    #[default]
    Subtitles,
    /// Capture the raw video frame without subtitles or OSD.
    Video,
    /// Capture the full mpv output window including OSD and scaling.
    Window,
}

impl ScreenshotMode {
    /// Returns the corresponding `libmpv` `screenshot-to-file` mode string.
    pub(crate) fn as_mpv_flag(self) -> &'static str {
        match self {
            Self::Subtitles => "subtitles",
            Self::Video => "video",
            Self::Window => "window",
        }
    }
}

/// Subtitle container/syntax format supported by the pure-Rust subtitle engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(feature = "nsh", derive(PropEnum))]
pub enum SubtitleFormat {
    /// SubRip (`.srt`) subtitle format.
    #[default]
    Srt,
    /// Web Video Text Tracks (`.vtt`) subtitle format.
    Vtt,
    /// Advanced SubStation Alpha (`.ass` / `.ssa`) subtitle format.
    Ass,
}

/// Result of probing runtime availability of the dynamic `libmpv` shared library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct LibmpvProbeResult {
    /// Whether `libmpv` was successfully loaded and resolved required symbols.
    pub available: bool,
    /// Resolved shared library name or filesystem path, if discovered.
    pub library_path: Option<String>,
    /// Client API version reported by `mpv_client_api_version()` (e.g. `"2.3"`).
    pub client_api_version: Option<String>,
    /// Diagnostic error message when `available` is `false`.
    pub error: Option<String>,
}

/// Arbitrary `key=value` option pair passed to `libmpv` prior to `mpv_initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
#[cfg_attr(feature = "nsh", prop(exact))]
pub struct KeyValueOption {
    /// Option name (e.g. `"cache"` or `"demuxer-max-bytes"`).
    pub key: String,
    /// Option value string (e.g. `"yes"` or `"32MiB"`).
    pub value: String,
}

/// Configuration options accepted when constructing an `MpvPlayer`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
#[cfg_attr(feature = "nsh", prop(exact))]
pub struct MpvCreateOptions {
    /// Explicit shared library path overriding `MPV_LIBRARY_PATH` and OS defaults.
    pub library_path: Option<String>,
    /// Video output driver (`vo`, e.g. `"null"`, `"gpu"`, `"gpu-next"`).
    pub vo: Option<String>,
    /// Audio output driver (`ao`, e.g. `"null"`, `"pulse"`, `"coreaudio"`).
    pub ao: Option<String>,
    /// Hardware decoding mode (`hwdec`, e.g. `"auto-safe"`, `"no"`).
    pub hardware_decoding: Option<String>,
    /// Enable mpv terminal status line output (`terminal`, default `false`).
    pub terminal: Option<bool>,
    /// Keep player alive in idle state when no file is loaded (`idle`, default `true`).
    pub idle: Option<bool>,
    /// Pause on the final frame instead of closing when reaching EOF (`keep-open`, default `true`).
    pub keep_open: Option<bool>,
    /// Additional raw `mpv_set_option_string` pairs applied before initialization.
    pub extra_options: Option<Vec<KeyValueOption>>,
}

/// Snapshot of current playback state queried from `libmpv`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct PlayerState {
    /// Current playback timestamp in seconds, if a media stream is loaded.
    pub position_sec: Option<f64>,
    /// Total media duration in seconds, if known.
    pub duration_sec: Option<f64>,
    /// Whether playback is currently paused.
    pub paused: bool,
    /// Current playback speed multiplier (`1.0` = normal speed).
    pub speed: f64,
    /// Current software/mixer volume (`0.0..=100.0+`).
    pub volume: f64,
    /// Whether audio output is muted.
    pub muted: bool,
    /// Whether the active media item has reached end-of-file.
    pub eof: bool,
    /// Resolved media title reported by `libmpv`, if available.
    pub media_title: Option<String>,
}

/// Description of an audio, video, or subtitle track exposed by `libmpv`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct TrackInfo {
    /// Track numeric ID within its track type (used with `selectAudioTrack` / `selectSubtitleTrack`).
    pub id: i64,
    /// Track category (`"video"`, `"audio"`, or `"sub"`).
    pub track_type: String,
    /// Human-readable track title, if present in container metadata.
    pub title: Option<String>,
    /// ISO language code (e.g. `"eng"`, `"jpn"`, `"zho"`), if present.
    pub lang: Option<String>,
    /// Codec identifier (e.g. `"h264"`, `"opus"`, `"ass"`), if reported.
    pub codec: Option<String>,
    /// Whether this track is currently selected for playback.
    pub selected: bool,
    /// Whether the container marks this track as default.
    pub default_track: bool,
    /// Whether the container marks this track as forced.
    pub forced: bool,
    /// Whether this track was loaded from an external sidecar file.
    pub external: bool,
}

/// Description of a chapter marker exposed by `libmpv`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct ChapterInfo {
    /// Zero-based chapter index (passed to `seekChapter`).
    pub index: u32,
    /// Chapter title, if present.
    pub title: Option<String>,
    /// Chapter start time in seconds.
    pub time_sec: f64,
}

/// Key-value pair representing an auxiliary or custom media tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct TagPair {
    /// Tag identifier or frame key.
    pub key: String,
    /// Tag string value.
    pub value: String,
}

/// Summary metadata for an embedded cover art or picture attachment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct PictureInfo {
    /// Zero-based index of this picture across the file's tag pictures.
    pub index: u32,
    /// MIME media type (e.g. `"image/png"`, `"image/jpeg"`).
    pub mime_type: String,
    /// Picture role (e.g. `"CoverFront"`, `"CoverBack"`, `"Other"`).
    pub picture_type: String,
    /// Optional picture description string.
    pub description: Option<String>,
    /// Raw encoded image payload size in bytes.
    pub byte_length: u64,
}

/// Pure-Rust audio/container metadata inspected via `lofty`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct MediaMetadata {
    /// Detected container or codec format name (e.g. `"MP3"`, `"FLAC"`, `"WAV"`, `"MP4"`).
    pub format: String,
    /// Stream duration in milliseconds.
    pub duration_ms: u64,
    /// Audio stream bitrate in kbps, if available.
    pub audio_bitrate_kbps: Option<u32>,
    /// Overall container bitrate in kbps, if available.
    pub overall_bitrate_kbps: Option<u32>,
    /// Audio sample rate in Hz, if available.
    pub sample_rate_hz: Option<u32>,
    /// Channel count, if available.
    pub channels: Option<u16>,
    /// Bits per sample (bit depth), if available.
    pub bit_depth: Option<u16>,
    /// Track title tag, if present.
    pub title: Option<String>,
    /// Primary artist tag, if present.
    pub artist: Option<String>,
    /// Album title tag, if present.
    pub album: Option<String>,
    /// Album artist tag, if present.
    pub album_artist: Option<String>,
    /// Recording/release year, if present.
    pub year: Option<u32>,
    /// Track number, if present.
    pub track_number: Option<u32>,
    /// Total tracks on disc, if present.
    pub track_total: Option<u32>,
    /// Disc number, if present.
    pub disc_number: Option<u32>,
    /// Genre tag, if present.
    pub genre: Option<String>,
    /// Comment tag, if present.
    pub comment: Option<String>,
    /// Metadata for all embedded cover art pictures.
    pub pictures: Vec<PictureInfo>,
    /// Additional non-standard or auxiliary text tags preserved from the container.
    pub custom_tags: Vec<TagPair>,
}

/// Extracted embedded cover art image encoded as base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct CoverArtData {
    /// MIME media type (e.g. `"image/png"`, `"image/jpeg"`).
    pub mime_type: String,
    /// Standard base64-encoded image bytes.
    pub base64: String,
    /// Raw image payload length in bytes before base64 encoding.
    pub byte_length: u64,
}

/// Result returned after saving embedded cover art to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct SavedCoverArt {
    /// Resolved output file path written on disk.
    pub output_path: String,
    /// MIME media type of the written cover image.
    pub mime_type: String,
    /// Total raw bytes written to disk.
    pub byte_length: u64,
}

/// Single parsed subtitle cue with timing and both raw and stripped text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct SubtitleCue {
    /// One-based sequential cue index.
    pub index: u32,
    /// Cue start timestamp in milliseconds.
    pub start_ms: u64,
    /// Cue end timestamp in milliseconds.
    pub end_ms: u64,
    /// Raw cue text preserving source inline markup or ASS override tags.
    pub text: String,
    /// Normalized plain text with inline markup and ASS override blocks stripped.
    pub plain_text: String,
    /// Style name (populated for ASS/SSA dialogues), if present.
    pub style: Option<String>,
    /// Speaker/actor name (populated for ASS `Name` column or WebVTT `<v>` voice span), if present.
    pub actor: Option<String>,
}

/// Complete parsed subtitle document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct SubtitleDocument {
    /// Detected or explicitly requested subtitle format.
    pub format: SubtitleFormat,
    /// Total number of parsed cues.
    pub cue_count: u32,
    /// Maximum cue end timestamp in milliseconds (`0` when empty).
    pub duration_ms: u64,
    /// Ordered list of subtitle cues.
    pub cues: Vec<SubtitleCue>,
}

/// Single transcript search match returned by `searchSubtitles`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct SubtitleSearchMatch {
    /// Matching subtitle cue.
    pub cue: SubtitleCue,
    /// Start character offset of the first match within `cue.plain_text`.
    pub match_start: u32,
    /// Exclusive end character offset of the first match within `cue.plain_text`.
    pub match_end: u32,
}

/// Output of `shiftSubtitles` containing both the updated document and formatted text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "nsh", derive(JsObject))]
pub struct ShiftedSubtitles {
    /// Shifted and scaled subtitle document.
    pub document: SubtitleDocument,
    /// Serialized subtitle text in the document's format.
    pub content: String,
}
