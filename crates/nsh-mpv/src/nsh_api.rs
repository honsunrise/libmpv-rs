//! Native Shell (`nshm`) bindings exposing `Mpv` and `MpvPlayer` to TSX, enforced by NSH's
//! `Access` capability sandbox.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use libmpv_rs::{
    ChapterInfo, CoverArtData, KeyValueOption, LibmpvProbeResult, MediaMetadata, MpvCreateOptions, MpvError,
    PlayerState, SavedCoverArt, ScreenshotMode, SeekMode, ShiftedSubtitles, SubtitleCue, SubtitleDocument,
    SubtitleFormat, SubtitleSearchMatch, TrackInfo,
};
use nsh_core::access::FileRefusal;
use nsh_core::element::{JsError, System, class, module};
use url::Url;

/// Safe non-I/O `libmpv` properties writable via `setPropertyString` in restricted NSH mode.
const ALLOWED_RESTRICTED_PROPERTIES: &[&str] = &[
    "ab-loop-a",
    "ab-loop-b",
    "aid",
    "audio-delay",
    "brightness",
    "chapter",
    "contrast",
    "deinterlace",
    "gamma",
    "hue",
    "hwdec",
    "loop-file",
    "loop-playlist",
    "mute",
    "pause",
    "saturation",
    "sid",
    "speed",
    "sub-delay",
    "sub-pos",
    "sub-scale",
    "sub-visibility",
    "vid",
    "video-aspect-override",
    "video-rotate",
    "video-zoom",
    "volume",
];

/// Safe non-I/O, non-script, non-config `libmpv` pre-init options permitted in restricted NSH mode.
const ALLOWED_RESTRICTED_EXTRA_OPTIONS: &[&str] = &[
    "audio-delay",
    "cache",
    "cache-secs",
    "cscale",
    "deinterlace",
    "demuxer-max-back-bytes",
    "demuxer-max-bytes",
    "dscale",
    "gpu-api",
    "gpu-context",
    "interpolation",
    "loop-file",
    "loop-playlist",
    "mute",
    "scale",
    "speed",
    "sub-delay",
    "sub-scale",
    "tscale",
    "video-sync",
    "volume",
    "volume-max",
];

fn is_safe_driver_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b',' | b'+'))
}

fn sanitize_restricted_create_options(
    sys: &System,
    mut options: MpvCreateOptions,
) -> Result<MpvCreateOptions, MpvError> {
    if sys.access.is_unrestricted() {
        return Ok(options);
    }

    if let Some(lib_path) = options.library_path.as_deref() {
        return Err(MpvError::AccessDenied {
            message: "nsh-mpv custom libraryPath is disabled in restricted sandbox mode".to_owned(),
            capability: "application".to_owned(),
            target: lib_path.to_owned(),
        });
    }

    if let Some(vo) = options.vo.as_deref() {
        let lower = vo.trim().to_ascii_lowercase();
        if !is_safe_driver_token(&lower) || lower.split(',').any(|part| matches!(part, "image" | "lavc" | ""))
        {
            return Err(MpvError::AccessDenied {
                message: format!("nsh-mpv video output driver `{vo}` is not permitted in restricted mode"),
                capability: "application".to_owned(),
                target: format!("vo={vo}"),
            });
        }
    }

    if let Some(ao) = options.ao.as_deref() {
        let lower = ao.trim().to_ascii_lowercase();
        if !is_safe_driver_token(&lower) || lower.split(',').any(|part| matches!(part, "pcm" | "lavc" | "")) {
            return Err(MpvError::AccessDenied {
                message: format!("nsh-mpv audio output driver `{ao}` is not permitted in restricted mode"),
                capability: "application".to_owned(),
                target: format!("ao={ao}"),
            });
        }
    }

    if let Some(hwdec) = options.hardware_decoding.as_deref()
        && !is_safe_driver_token(hwdec.trim())
    {
        return Err(MpvError::InvalidArgument(format!("invalid hardwareDecoding option `{hwdec}`")));
    }

    let mut sanitized_extra = Vec::new();
    if let Some(extra) = options.extra_options.take() {
        for pair in extra {
            let key = pair.key.trim();
            if !ALLOWED_RESTRICTED_EXTRA_OPTIONS.contains(&key) {
                return Err(MpvError::AccessDenied {
                    message: format!(
                        "nsh-mpv extra option `{key}` is not permitted in restricted sandbox mode"
                    ),
                    capability: "application".to_owned(),
                    target: key.to_owned(),
                });
            }
            sanitized_extra.push(KeyValueOption {
                key: key.to_owned(),
                value: pair.value,
            });
        }
    }

    // Enforce sandbox-hardening defaults so external configs, scripts, yt-dlp, and unsafe playlists stay disabled.
    for (k, v) in [
        ("config", "no"),
        ("load-scripts", "no"),
        ("ytdl", "no"),
        ("load-unsafe-playlists", "no"),
    ] {
        sanitized_extra.push(KeyValueOption {
            key: k.to_owned(),
            value: v.to_owned(),
        });
    }
    options.extra_options = Some(sanitized_extra);
    Ok(options)
}

fn authorized_utf8_path(path: &Path) -> Result<&str, MpvError> {
    path.to_str().ok_or_else(|| {
        MpvError::InvalidArgument("resolved media filesystem path contains non-UTF-8 bytes".to_owned())
    })
}

/// Authorizes `setPropertyString` writes against NSH's restricted property allowlist.
pub fn authorize_property_write(sys: &System, name: &str) -> Result<(), MpvError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(MpvError::InvalidArgument("property name must not be empty".to_owned()));
    }
    if sys.access.is_unrestricted() || ALLOWED_RESTRICTED_PROPERTIES.contains(&trimmed) {
        return Ok(());
    }
    Err(MpvError::AccessDenied {
        message: format!(
            "nsh-mpv MpvPlayer.setPropertyString(`{trimmed}`) is not permitted in restricted sandbox mode"
        ),
        capability: "application".to_owned(),
        target: trimmed.to_owned(),
    })
}

/// Authorizes raw `libmpv` command execution (restricted to unrestricted NSH sessions).
pub fn authorize_raw_command(sys: &System, args: &[String]) -> Result<(), MpvError> {
    if sys.access.is_unrestricted() {
        return Ok(());
    }
    let target = args.first().cloned().unwrap_or_else(|| "command".to_owned());
    Err(MpvError::AccessDenied {
        message: "nsh-mpv MpvPlayer.command() is disabled in restricted sandbox mode; use typed player methods instead".to_owned(),
        capability: "application".to_owned(),
        target,
    })
}

/// Authorizes runtime `libmpv` probing and native player creation against `capabilities.application`.
pub fn authorize_application_access(sys: &System, operation: &str) -> Result<(), MpvError> {
    if sys.access.is_unrestricted() || sys.access.allows_application() {
        return Ok(());
    }
    Err(MpvError::AccessDenied {
        message: format!(
            "nsh-mpv.{operation}() requires `\"application\": true` in capabilities in nsh.json"
        ),
        capability: "application".to_owned(),
        target: operation.to_owned(),
    })
}

/// Authorizes and resolves a local filesystem path against `capabilities.fs.read` or
/// `capabilities.fs.write` using `Access::authorize_file_with_paths` with symlink canonicalization.
pub fn authorize_fs_path(sys: &System, path: &str, write: bool) -> Result<PathBuf, MpvError> {
    if path.is_empty() || path.contains('\0') {
        return Err(MpvError::InvalidArgument("invalid media filesystem path".to_owned()));
    }
    if !nsh_core::access::native_files(sys.os) {
        return Err(MpvError::Unsupported(
            "local filesystem media access is unavailable on this platform".to_owned(),
        ));
    }

    let data_dir = sys.data_dir.clone().unwrap_or_default();
    let capability = if write { "fs.write" } else { "fs.read" };

    sys.access
        .authorize_file_with_paths(Path::new(path), &data_dir, &sys.paths, write)
        .map_err(|refusal| match refusal {
            FileRefusal::NotGranted(msg) => MpvError::AccessDenied {
                message: format!("nsh-mpv {capability} access to `{path}` denied: {msg}"),
                capability: capability.to_owned(),
                target: path.to_owned(),
            },
            FileRefusal::Invalid(msg) => MpvError::AccessDenied {
                message: format!("nsh-mpv rejected path `{path}`: {msg}"),
                capability: capability.to_owned(),
                target: path.to_owned(),
            },
            other => MpvError::AccessDenied {
                message: format!("nsh-mpv {capability} access to `{path}` denied: {other}"),
                capability: capability.to_owned(),
                target: path.to_owned(),
            },
        })
}

/// Authorizes a network media URL against `capabilities.network`.
///
/// Permits `http`, `https`, `rtsp`, `rtmp`, `mms`, `tcp`, and `udp` URLs while rejecting local
/// schemes such as `file://` so filesystem sandboxing cannot be bypassed via `loadUrl`.
pub fn authorize_media_url(sys: &System, url: &str) -> Result<(), MpvError> {
    let parsed = Url::parse(url)
        .map_err(|err| MpvError::InvalidArgument(format!("invalid media URL `{url}`: {err}")))?;
    let default_port = match parsed.scheme() {
        "http" => Some(80),
        "https" => Some(443),
        "rtsp" => Some(554),
        "rtmp" => Some(1935),
        "mms" => Some(1755),
        "tcp" | "udp" => None,
        other => {
            return Err(MpvError::InvalidArgument(format!(
                "unsupported media URL scheme `{other}` (use loadFile for local paths)"
            )));
        },
    };

    let host = parsed
        .host_str()
        .ok_or_else(|| MpvError::InvalidArgument("media URL is missing a host".to_owned()))?
        .trim_matches(['[', ']']);
    let port = parsed
        .port()
        .or(default_port)
        .ok_or_else(|| MpvError::InvalidArgument("media URL is missing a port".to_owned()))?;

    let http_allowed = matches!(parsed.scheme(), "http" | "https") && sys.access.allows_http("GET", url);
    if sys.access.is_unrestricted() || http_allowed || sys.access.allows_socket(host, port) {
        return Ok(());
    }

    Err(MpvError::AccessDenied {
        message: format!(
            "nsh-mpv network access to `{url}` is not granted: allow `{host}` in capabilities.network.hosts or `{host}:{port}` in capabilities.network.sockets"
        ),
        capability: "network".to_owned(),
        target: url.to_owned(),
    })
}

/// Top-level media inspection, subtitle engine, and `libmpv` probe namespace exported from `"nsh-mpv"`.
#[module]
#[derive(Default)]
#[non_exhaustive]
pub struct Mpv;

#[module]
impl Mpv {
    /// Probes runtime availability of `libmpv` (`capabilities.application`).
    pub fn probe_libmpv(custom_path: Option<String>, sys: System) -> Result<LibmpvProbeResult, JsError> {
        authorize_application_access(&sys, "probeLibmpv")?;
        if let Some(path) = custom_path.as_deref()
            && !sys.access.is_unrestricted()
        {
            return Err(MpvError::AccessDenied {
                message: "nsh-mpv.probeLibmpv() custom libraryPath is disabled in restricted sandbox mode"
                    .to_owned(),
                capability: "application".to_owned(),
                target: path.to_owned(),
            }
            .into());
        }
        Ok(libmpv_rs::probe_libmpv(custom_path.as_deref()))
    }

    /// Inspects container metadata, audio properties, tags, and picture summaries using `lofty`
    /// (`capabilities.fs.read`).
    pub fn inspect_media_metadata(path: String, sys: System) -> Result<MediaMetadata, JsError> {
        let resolved = authorize_fs_path(&sys, &path, false)?;
        libmpv_rs::inspect_media_metadata(&resolved).map_err(Into::into)
    }

    /// Extracts an embedded cover art picture as base64 (`capabilities.fs.read`).
    pub fn extract_cover_art(
        path: String,
        picture_index: Option<u32>,
        sys: System,
    ) -> Result<CoverArtData, JsError> {
        let resolved = authorize_fs_path(&sys, &path, false)?;
        libmpv_rs::extract_cover_art(&resolved, picture_index).map_err(Into::into)
    }

    /// Extracts an embedded cover art picture from `path` and writes it to `outputPath`
    /// (`capabilities.fs.read` for input and `capabilities.fs.write` for output).
    pub fn save_cover_art(
        path: String,
        output_path: String,
        picture_index: Option<u32>,
        sys: System,
    ) -> Result<SavedCoverArt, JsError> {
        let resolved_in = authorize_fs_path(&sys, &path, false)?;
        let resolved_out = authorize_fs_path(&sys, &output_path, true)?;
        libmpv_rs::save_cover_art(&resolved_in, &resolved_out, picture_index).map_err(Into::into)
    }

    /// Parses SRT, WebVTT, or ASS/SSA subtitle text natively (requires no OS capabilities).
    pub fn parse_subtitles(
        content: String,
        format: Option<SubtitleFormat>,
    ) -> Result<SubtitleDocument, JsError> {
        libmpv_rs::parse_subtitles(&content, format).map_err(Into::into)
    }

    /// Converts subtitle content to `targetFormat` (`"srt"`, `"vtt"`, or `"ass"`) natively
    /// (requires no OS capabilities).
    pub fn convert_subtitles(
        content: String,
        target_format: SubtitleFormat,
        source_format: Option<SubtitleFormat>,
    ) -> Result<String, JsError> {
        libmpv_rs::convert_subtitles(&content, target_format, source_format).map_err(Into::into)
    }

    /// Shifts subtitle timestamps by `offsetMs` and optional `scaleFactor` natively
    /// (requires no OS capabilities).
    pub fn shift_subtitles(
        content: String,
        offset_ms: i64,
        scale_factor: Option<f64>,
        format: Option<SubtitleFormat>,
    ) -> Result<ShiftedSubtitles, JsError> {
        libmpv_rs::shift_subtitles(&content, offset_ms, scale_factor, format).map_err(Into::into)
    }

    /// Returns all cues active at `positionMs` natively (requires no OS capabilities).
    pub fn active_cues_at(
        content: String,
        position_ms: u64,
        format: Option<SubtitleFormat>,
    ) -> Result<Vec<SubtitleCue>, JsError> {
        libmpv_rs::active_cues_at(&content, position_ms, format).map_err(Into::into)
    }

    /// Searches subtitle cues case-insensitively over plain text natively
    /// (requires no OS capabilities).
    pub fn search_subtitles(
        content: String,
        query: String,
        format: Option<SubtitleFormat>,
    ) -> Result<Vec<SubtitleSearchMatch>, JsError> {
        libmpv_rs::search_subtitles(&content, &query, format).map_err(Into::into)
    }
}

/// Dynamic `libmpv` playback controller handle exposed to Native Shell TSX applications.
#[class]
pub struct MpvPlayer {
    inner: libmpv_rs::MpvPlayer,
}

#[class]
impl MpvPlayer {
    /// Constructs a new `MpvPlayer` instance (`capabilities.application`).
    pub fn new(options: Option<MpvCreateOptions>, sys: System) -> Result<Self, JsError> {
        Self::create(options, sys)
    }

    /// Creates and initializes a new `MpvPlayer` instance (`capabilities.application`).
    pub fn create(options: Option<MpvCreateOptions>, sys: System) -> Result<Self, JsError> {
        authorize_application_access(&sys, "MpvPlayer.create")?;
        let checked = sanitize_restricted_create_options(&sys, options.unwrap_or_default())?;
        let inner = libmpv_rs::MpvPlayer::create(checked)?;
        Ok(Self { inner })
    }

    /// Whether the underlying `libmpv` handle is still alive.
    #[getter]
    pub fn is_alive(&self) -> bool {
        self.inner.is_alive()
    }

    /// Resolved shared library path or soname loaded by this player.
    #[getter]
    pub fn library_path(&self) -> String {
        self.inner.library_path().to_owned()
    }

    /// Client API version reported by `libmpv` (e.g. `"2.3"`).
    #[getter]
    pub fn client_api_version(&self) -> String {
        self.inner.client_api_version().to_owned()
    }

    /// Releases the underlying `libmpv` handle immediately via `mpv_terminate_destroy`.
    pub fn destroy(&self) {
        self.inner.destroy();
    }

    /// Loads a local media file (`capabilities.fs.read`).
    pub fn load_file(&self, path: String, sys: System) -> Result<(), JsError> {
        let resolved = authorize_fs_path(&sys, &path, false)?;
        let resolved_str = authorized_utf8_path(&resolved)?;
        self.inner.load_file(resolved_str).map_err(Into::into)
    }

    /// Loads a streaming network URL (`capabilities.network`).
    pub fn load_url(&self, url: String, sys: System) -> Result<(), JsError> {
        authorize_media_url(&sys, &url)?;
        self.inner.load_url(&url).map_err(Into::into)
    }

    /// Resumes playback.
    pub fn play(&self) -> Result<(), JsError> {
        self.inner.play().map_err(Into::into)
    }

    /// Pauses playback.
    pub fn pause(&self) -> Result<(), JsError> {
        self.inner.pause().map_err(Into::into)
    }

    /// Toggles pause state.
    pub fn toggle_pause(&self) -> Result<(), JsError> {
        self.inner.toggle_pause().map_err(Into::into)
    }

    /// Stops playback and clears the current playlist item.
    pub fn stop(&self) -> Result<(), JsError> {
        self.inner.stop().map_err(Into::into)
    }

    /// Seeks playback to `seconds` according to `mode` (`"absolute"`, `"relative"`, or `"percent"`).
    pub fn seek(&self, seconds: f64, mode: Option<SeekMode>) -> Result<(), JsError> {
        self.inner
            .seek(seconds, mode.unwrap_or_default())
            .map_err(Into::into)
    }

    /// Advances playback by one video frame.
    pub fn frame_step(&self) -> Result<(), JsError> {
        self.inner.frame_step().map_err(Into::into)
    }

    /// Steps playback backward by one video frame.
    pub fn frame_back_step(&self) -> Result<(), JsError> {
        self.inner.frame_back_step().map_err(Into::into)
    }

    /// Sets playback speed multiplier (`> 0.0`).
    pub fn set_speed(&self, speed: f64) -> Result<(), JsError> {
        self.inner.set_speed(speed).map_err(Into::into)
    }

    /// Sets audio volume level (`>= 0.0`).
    pub fn set_volume(&self, volume: f64) -> Result<(), JsError> {
        self.inner.set_volume(volume).map_err(Into::into)
    }

    /// Sets audio mute state.
    pub fn set_mute(&self, muted: bool) -> Result<(), JsError> {
        self.inner.set_mute(muted).map_err(Into::into)
    }

    /// Sets `loop-file` mode (`"no"`, `"inf"`, `"yes"`, `"force"`, or a positive integer string).
    pub fn set_loop(&self, mode: String) -> Result<(), JsError> {
        self.inner.set_loop(&mode).map_err(Into::into)
    }

    /// Queries the combined [`PlayerState`] snapshot.
    pub fn get_state(&self) -> Result<PlayerState, JsError> {
        self.inner.get_state().map_err(Into::into)
    }

    /// Reads an arbitrary `libmpv` property as a string, or `null` if unavailable.
    pub fn get_property_string(&self, name: String) -> Result<Option<String>, JsError> {
        self.inner.get_property_string(&name).map_err(Into::into)
    }

    /// Sets a `libmpv` string property (restricted to safe playback properties in sandboxed NSH apps).
    pub fn set_property_string(&self, name: String, value: String, sys: System) -> Result<(), JsError> {
        authorize_property_write(&sys, &name)?;
        self.inner
            .set_property_string(name.trim(), &value)
            .map_err(Into::into)
    }

    /// Executes an arbitrary `libmpv` command vector (unrestricted NSH mode only).
    pub fn command(&self, args: Vec<String>, sys: System) -> Result<(), JsError> {
        authorize_raw_command(&sys, &args)?;
        self.inner.command(&args).map_err(Into::into)
    }

    /// Lists all active video, audio, and subtitle tracks.
    pub fn list_tracks(&self) -> Result<Vec<TrackInfo>, JsError> {
        self.inner.list_tracks().map_err(Into::into)
    }

    /// Selects an audio track by ID (or disables audio when `null` or `<= 0`).
    pub fn select_audio_track(&self, id: Option<i64>) -> Result<(), JsError> {
        self.inner.select_audio_track(id).map_err(Into::into)
    }

    /// Selects a subtitle track by ID (or hides subtitles when `null` or `<= 0`).
    pub fn select_subtitle_track(&self, id: Option<i64>) -> Result<(), JsError> {
        self.inner.select_subtitle_track(id).map_err(Into::into)
    }

    /// Loads and selects an external subtitle file (`capabilities.fs.read`).
    pub fn add_subtitle_file(&self, path: String, sys: System) -> Result<(), JsError> {
        let resolved = authorize_fs_path(&sys, &path, false)?;
        let resolved_str = authorized_utf8_path(&resolved)?;
        self.inner.add_subtitle_file(resolved_str).map_err(Into::into)
    }

    /// Lists all chapters in the active media item.
    pub fn list_chapters(&self) -> Result<Vec<ChapterInfo>, JsError> {
        self.inner.list_chapters().map_err(Into::into)
    }

    /// Seeks playback to the zero-based chapter `index`.
    pub fn seek_chapter(&self, index: u32) -> Result<(), JsError> {
        self.inner.seek_chapter(index).map_err(Into::into)
    }

    /// Configures user GLSL post-processing shader files (`capabilities.fs.read` for each shader path).
    pub fn set_glsl_shaders(&self, paths: Vec<String>, sys: System) -> Result<(), JsError> {
        let mut resolved = Vec::with_capacity(paths.len());
        for path in &paths {
            let checked = authorize_fs_path(&sys, path, false)?;
            resolved.push(authorized_utf8_path(&checked)?.to_owned());
        }
        self.inner.set_glsl_shaders(&resolved).map_err(Into::into)
    }

    /// Clears all configured user GLSL shaders.
    pub fn clear_glsl_shaders(&self) -> Result<(), JsError> {
        self.inner.clear_glsl_shaders().map_err(Into::into)
    }

    /// Captures a frame screenshot to `path` (`capabilities.fs.write`).
    pub fn take_screenshot(
        &self,
        path: String,
        mode: Option<ScreenshotMode>,
        sys: System,
    ) -> Result<(), JsError> {
        let resolved = authorize_fs_path(&sys, &path, true)?;
        let resolved_str = authorized_utf8_path(&resolved)?;
        self.inner
            .take_screenshot(resolved_str, mode.unwrap_or_default())
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_authorized_paths_instead_of_lossy_rewriting() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let bad = Path::new(OsStr::from_bytes(b"/tmp/dir\xff/shot.png"));
        let err = authorized_utf8_path(bad).expect_err("non-UTF-8 path must be rejected");
        assert_eq!(err.code(), "EINVAL");
        assert_eq!(authorized_utf8_path(Path::new("/tmp/ok.png")).unwrap(), "/tmp/ok.png");
    }
}
