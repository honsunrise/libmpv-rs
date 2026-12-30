//! Safe, high-level `libmpv` playback controller built on [`crate::mpv_ffi`].

#![forbid(unsafe_code)]

use std::sync::Mutex;

use serde_json::Value;

use crate::error::{MpvError, Result};
use crate::mpv_ffi::RawMpvClient;
use crate::types::{ChapterInfo, MpvCreateOptions, PlayerState, ScreenshotMode, SeekMode, TrackInfo};

/// Safe handle wrapping a dynamically loaded `libmpv` player instance.
///
/// Dropping [`MpvPlayer`] or calling [`MpvPlayer::destroy`] releases the native handle cleanly
/// via `mpv_terminate_destroy`.
pub struct MpvPlayer {
    client: Mutex<Option<RawMpvClient>>,
    library_path: String,
    client_api_version: String,
}

impl MpvPlayer {
    /// Creates and initializes a new `libmpv` player instance with the supplied options.
    pub fn create(options: MpvCreateOptions) -> Result<Self> {
        let mut pre_init = Vec::new();
        let terminal = options.terminal.unwrap_or(false);
        pre_init.push(("terminal".to_owned(), yes_no(terminal).to_owned()));
        let idle = options.idle.unwrap_or(true);
        pre_init.push(("idle".to_owned(), yes_no(idle).to_owned()));
        let keep_open = options.keep_open.unwrap_or(true);
        pre_init.push(("keep-open".to_owned(), yes_no(keep_open).to_owned()));

        if let Some(vo) = options.vo.as_deref() {
            pre_init.push(("vo".to_owned(), vo.to_owned()));
        }
        if let Some(ao) = options.ao.as_deref() {
            pre_init.push(("ao".to_owned(), ao.to_owned()));
        }
        if let Some(hwdec) = options.hardware_decoding.as_deref() {
            pre_init.push(("hwdec".to_owned(), hwdec.to_owned()));
        }
        if let Some(extra) = options.extra_options {
            for pair in extra {
                pre_init.push((pair.key, pair.value));
            }
        }

        let raw = RawMpvClient::create(options.library_path.as_deref(), &pre_init)?;
        let library_path = raw.library_path().to_owned();
        let client_api_version = raw.client_api_version().to_owned();
        Ok(Self {
            client: Mutex::new(Some(raw)),
            library_path,
            client_api_version,
        })
    }

    /// Returns whether the underlying `libmpv` handle is still alive.
    pub fn is_alive(&self) -> bool {
        self.client.lock().expect("mpv player mutex poisoned").is_some()
    }

    /// Returns the resolved `libmpv` library path or soname used by this player.
    pub fn library_path(&self) -> &str {
        &self.library_path
    }

    /// Returns the `libmpv` client API version reported at initialization (e.g. `"2.3"`).
    pub fn client_api_version(&self) -> &str {
        &self.client_api_version
    }

    /// Destroys the underlying `libmpv` handle immediately (`mpv_terminate_destroy`, idempotent).
    pub fn destroy(&self) {
        let mut guard = self.client.lock().expect("mpv player mutex poisoned");
        let _ = guard.take();
    }

    fn with_client<T>(&self, f: impl FnOnce(&RawMpvClient) -> Result<T>) -> Result<T> {
        let guard = self.client.lock().expect("mpv player mutex poisoned");
        let client = guard.as_ref().ok_or(MpvError::PlayerDestroyed)?;
        f(client)
    }

    /// Loads a local media file path, replacing the current playlist entry.
    pub fn load_file(&self, path: &str) -> Result<()> {
        if path.trim().is_empty() {
            return Err(MpvError::InvalidArgument("media file path must not be empty".to_owned()));
        }
        self.with_client(|c| c.command(&["loadfile", path, "replace"]))
    }

    /// Loads a network media URL, replacing the current playlist entry.
    pub fn load_url(&self, url: &str) -> Result<()> {
        if url.trim().is_empty() {
            return Err(MpvError::InvalidArgument("media URL must not be empty".to_owned()));
        }
        self.with_client(|c| c.command(&["loadfile", url, "replace"]))
    }

    /// Resumes playback (`pause = no`).
    pub fn play(&self) -> Result<()> {
        self.with_client(|c| c.set_property_flag("pause", false))
    }

    /// Pauses playback (`pause = yes`).
    pub fn pause(&self) -> Result<()> {
        self.with_client(|c| c.set_property_flag("pause", true))
    }

    /// Toggles pause state (`cycle pause`).
    pub fn toggle_pause(&self) -> Result<()> {
        self.with_client(|c| c.command(&["cycle", "pause"]))
    }

    /// Stops playback and clears the current playlist entry (`stop`).
    pub fn stop(&self) -> Result<()> {
        self.with_client(|c| c.command(&["stop"]))
    }

    /// Seeks playback to `value` interpreted according to `mode` (`absolute`, `relative`, or `percent`).
    pub fn seek(&self, value: f64, mode: SeekMode) -> Result<()> {
        if !value.is_finite() {
            return Err(MpvError::InvalidArgument("seek target must be a finite number".to_owned()));
        }
        let target = value.to_string();
        self.with_client(|c| c.command(&["seek", &target, mode.as_mpv_flag()]))
    }

    /// Advances playback by one video frame (`frame-step`).
    pub fn frame_step(&self) -> Result<()> {
        self.with_client(|c| c.command(&["frame-step"]))
    }

    /// Steps playback backward by one video frame (`frame-back-step`).
    pub fn frame_back_step(&self) -> Result<()> {
        self.with_client(|c| c.command(&["frame-back-step"]))
    }

    /// Sets playback speed multiplier (must be finite and greater than `0.0`).
    pub fn set_speed(&self, speed: f64) -> Result<()> {
        if !speed.is_finite() || speed <= 0.0 {
            return Err(MpvError::InvalidArgument(
                "playback speed must be a finite number greater than 0".to_owned(),
            ));
        }
        let formatted = speed.to_string();
        self.with_client(|c| c.set_property_string("speed", &formatted))
    }

    /// Sets audio volume level (must be finite and non-negative).
    pub fn set_volume(&self, volume: f64) -> Result<()> {
        if !volume.is_finite() || volume < 0.0 {
            return Err(MpvError::InvalidArgument(
                "volume must be a finite non-negative number".to_owned(),
            ));
        }
        let formatted = volume.to_string();
        self.with_client(|c| c.set_property_string("volume", &formatted))
    }

    /// Sets audio mute state.
    pub fn set_mute(&self, muted: bool) -> Result<()> {
        self.with_client(|c| c.set_property_flag("mute", muted))
    }

    /// Sets `loop-file` mode (`"no"`, `"inf"`, `"yes"`, `"force"`, or a positive loop count string).
    pub fn set_loop(&self, mode: &str) -> Result<()> {
        let trimmed = mode.trim();
        let valid_keyword = matches!(trimmed, "no" | "inf" | "yes" | "force");
        let valid_count = trimmed.parse::<u32>().is_ok_and(|n| n > 0);
        if !valid_keyword && !valid_count {
            return Err(MpvError::InvalidArgument(format!(
                "invalid loop mode `{mode}` (expected `no`, `inf`, `yes`, `force`, or a positive integer)"
            )));
        }
        self.with_client(|c| c.set_property_string("loop-file", trimmed))
    }

    /// Queries a combined [`PlayerState`] snapshot from `libmpv`.
    pub fn get_state(&self) -> Result<PlayerState> {
        self.with_client(|c| {
            let position_sec = c.get_property_double("time-pos")?;
            let duration_sec = c.get_property_double("duration")?;
            let paused = c.get_property_flag("pause")?.unwrap_or(false);
            let speed = c.get_property_double("speed")?.unwrap_or(1.0);
            let volume = c.get_property_double("volume")?.unwrap_or(100.0);
            let muted = c.get_property_flag("mute")?.unwrap_or(false);
            let eof = c.get_property_flag("eof-reached")?.unwrap_or(false);
            let media_title = c.get_property_string("media-title")?;

            Ok(PlayerState {
                position_sec,
                duration_sec,
                paused,
                speed,
                volume,
                muted,
                eof,
                media_title,
            })
        })
    }

    /// Reads an arbitrary `libmpv` property as a UTF-8 string, or `None` if unavailable.
    pub fn get_property_string(&self, name: &str) -> Result<Option<String>> {
        if name.trim().is_empty() {
            return Err(MpvError::InvalidArgument("property name must not be empty".to_owned()));
        }
        self.with_client(|c| c.get_property_string(name))
    }

    /// Sets an arbitrary `libmpv` property using a string value.
    pub fn set_property_string(&self, name: &str, value: &str) -> Result<()> {
        if name.trim().is_empty() {
            return Err(MpvError::InvalidArgument("property name must not be empty".to_owned()));
        }
        self.with_client(|c| c.set_property_string(name, value))
    }

    /// Executes an arbitrary `libmpv` command argument vector.
    pub fn command(&self, args: &[String]) -> Result<()> {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.with_client(|c| c.command(&refs))
    }

    /// Lists all video, audio, and subtitle tracks currently exposed by `libmpv`.
    pub fn list_tracks(&self) -> Result<Vec<TrackInfo>> {
        let raw = self.with_client(|c| c.get_property_node("track-list"))?;
        match raw {
            Some(val) => Ok(parse_track_list_value(&val)),
            None => Ok(Vec::new()),
        }
    }

    /// Selects an audio track by ID, or disables audio (`aid = no`) when `id` is `None` or `<= 0`.
    pub fn select_audio_track(&self, id: Option<i64>) -> Result<()> {
        let value = match id {
            Some(n) if n > 0 => n.to_string(),
            _ => "no".to_owned(),
        };
        self.with_client(|c| c.set_property_string("aid", &value))
    }

    /// Selects a subtitle track by ID, or hides subtitles (`sid = no`) when `id` is `None` or `<= 0`.
    pub fn select_subtitle_track(&self, id: Option<i64>) -> Result<()> {
        let value = match id {
            Some(n) if n > 0 => n.to_string(),
            _ => "no".to_owned(),
        };
        self.with_client(|c| c.set_property_string("sid", &value))
    }

    /// Loads and selects an external subtitle file (`sub-add <path> select`).
    pub fn add_subtitle_file(&self, path: &str) -> Result<()> {
        if path.trim().is_empty() {
            return Err(MpvError::InvalidArgument("subtitle file path must not be empty".to_owned()));
        }
        self.with_client(|c| c.command(&["sub-add", path, "select"]))
    }

    /// Lists all chapters currently exposed by `libmpv`.
    pub fn list_chapters(&self) -> Result<Vec<ChapterInfo>> {
        let raw = self.with_client(|c| c.get_property_node("chapter-list"))?;
        match raw {
            Some(val) => Ok(parse_chapter_list_value(&val)),
            None => Ok(Vec::new()),
        }
    }

    /// Jumps playback to the chapter at zero-based `index`.
    pub fn seek_chapter(&self, index: u32) -> Result<()> {
        let idx = index.to_string();
        self.with_client(|c| c.set_property_string("chapter", &idx))
    }

    /// Configures user GLSL post-processing shaders (`glsl-shaders`).
    pub fn set_glsl_shaders(&self, paths: &[String]) -> Result<()> {
        validate_shader_paths(paths)?;
        let joined = paths.join(SHADER_PATH_SEPARATOR);
        self.with_client(|c| c.set_property_string("glsl-shaders", &joined))
    }

    /// Clears all active user GLSL shaders (`glsl-shaders = ""`).
    pub fn clear_glsl_shaders(&self) -> Result<()> {
        self.with_client(|c| c.set_property_string("glsl-shaders", ""))
    }

    /// Captures a screenshot of the current frame to `path` (`screenshot-to-file`).
    pub fn take_screenshot(&self, path: &str, mode: ScreenshotMode) -> Result<()> {
        if path.trim().is_empty() {
            return Err(MpvError::InvalidArgument("screenshot path must not be empty".to_owned()));
        }
        self.with_client(|c| c.command(&["screenshot-to-file", path, mode.as_mpv_flag()]))
    }
}

#[cfg(windows)]
const SHADER_PATH_SEPARATOR: &str = ";";
#[cfg(not(windows))]
const SHADER_PATH_SEPARATOR: &str = ":";

/// Validates that shader paths are non-empty and cannot be split by `libmpv`'s path-list separator.
pub(crate) fn validate_shader_paths(paths: &[String]) -> Result<()> {
    for path in paths {
        if path.trim().is_empty() {
            return Err(MpvError::InvalidArgument("GLSL shader path must not be empty".to_owned()));
        }
        if path.contains(SHADER_PATH_SEPARATOR) {
            return Err(MpvError::InvalidArgument(format!(
                "GLSL shader path must not contain list separator `{SHADER_PATH_SEPARATOR}`: `{path}`"
            )));
        }
    }
    Ok(())
}

fn yes_no(flag: bool) -> &'static str {
    if flag { "yes" } else { "no" }
}

/// Parses `libmpv`'s `track-list` `MPV_FORMAT_NODE` value into typed [`TrackInfo`] entries.
pub(crate) fn parse_track_list_value(parsed: &Value) -> Vec<TrackInfo> {
    let Some(items) = parsed.as_array() else {
        return Vec::new();
    };

    let mut tracks = Vec::with_capacity(items.len());
    for item in items {
        let id = item.get("id").and_then(Value::as_i64).unwrap_or(0);
        let track_type = item
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let title = item.get("title").and_then(Value::as_str).map(str::to_owned);
        let lang = item.get("lang").and_then(Value::as_str).map(str::to_owned);
        let codec = item.get("codec").and_then(Value::as_str).map(str::to_owned);
        let selected = item.get("selected").and_then(Value::as_bool).unwrap_or(false);
        let default_track = item.get("default").and_then(Value::as_bool).unwrap_or(false);
        let forced = item.get("forced").and_then(Value::as_bool).unwrap_or(false);
        let external = item.get("external").and_then(Value::as_bool).unwrap_or(false);

        tracks.push(TrackInfo {
            id,
            track_type,
            title,
            lang,
            codec,
            selected,
            default_track,
            forced,
            external,
        });
    }
    tracks
}

/// Parses `libmpv`'s `chapter-list` `MPV_FORMAT_NODE` value into typed [`ChapterInfo`] entries.
pub(crate) fn parse_chapter_list_value(parsed: &Value) -> Vec<ChapterInfo> {
    let Some(items) = parsed.as_array() else {
        return Vec::new();
    };

    let mut chapters = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let title = item.get("title").and_then(Value::as_str).map(str::to_owned);
        let time_sec = item.get("time").and_then(Value::as_f64).unwrap_or(0.0);
        chapters.push(ChapterInfo {
            index: u32::try_from(idx).unwrap_or(u32::MAX),
            title,
            time_sec,
        });
    }
    chapters
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn validates_shader_paths_against_list_separator_injection() {
        assert!(validate_shader_paths(&["/shaders/a.glsl".to_owned(), "/shaders/b.glsl".to_owned()]).is_ok());
        assert!(validate_shader_paths(&["".to_owned()]).is_err());

        let injected = format!("/granted/a.glsl{SHADER_PATH_SEPARATOR}/etc/passwd");
        let err = validate_shader_paths(&[injected]).expect_err("must reject embedded separator");
        assert_eq!(err.code(), "EINVAL");
    }

    #[test]
    fn parses_track_and_chapter_node_values() {
        let tracks = parse_track_list_value(&json!([
            {
                "id": 1,
                "type": "video",
                "codec": "h264",
                "selected": true,
                "default": true,
                "forced": false,
                "external": false
            },
            {
                "id": 2,
                "type": "sub",
                "title": "English",
                "lang": "eng",
                "codec": "ass",
                "selected": true,
                "external": true
            }
        ]));
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].track_type, "video");
        assert!(tracks[0].selected);
        assert_eq!(tracks[1].lang.as_deref(), Some("eng"));
        assert!(tracks[1].external);

        let chapters = parse_chapter_list_value(&json!([
            { "title": "Opening", "time": 0.0 },
            { "title": "Act 1", "time": 90.5 }
        ]));
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[1].index, 1);
        assert_eq!(chapters[1].title.as_deref(), Some("Act 1"));
        assert!((chapters[1].time_sec - 90.5).abs() < 1e-9);
    }
}
