# libmpv-rs

Dynamic `libmpv` playback engine, pure-Rust `lofty` media metadata and cover art inspector, and pure-Rust SRT/WebVTT/ASS subtitle toolkit for standalone Rust applications and [Native Shell (`nshm`)](https://github.com/honsunrise/nsh).

## Workspace Layout

| Crate | Path | Description |
| --- | --- | --- |
| `libmpv-rs` | `.` | Pure-Rust library with zero `nsh-core` dependency by default (`default = []`, optional `nsh` feature for `JsObject`/`PropEnum` derives). Isolates dynamic `libloading` `libmpv` FFI inside `src/mpv_ffi.rs` with zero compile-time C library linking. |
| `nsh-mpv` | `crates/nsh-mpv` | Native Shell (`nshm`) module wrapper (`#![forbid(unsafe_code)]`) exporting `Mpv` and `MpvPlayer` under `"nsh-mpv"` with NSH capability enforcement and the interactive `examples/media-studio` TSX showcase. |

## Capabilities

### 1. Dynamic `libmpv` Playback Bridge

- Runtime discovery via `libloading` across Linux (`libmpv.so.2`, `libmpv.so.1`, `libmpv.so`), macOS (`libmpv.2.dylib`, `libmpv.dylib`, Homebrew paths), Windows (`libmpv-2.dll`, `mpv-2.dll`, `libmpv.dll`), `MPV_LIBRARY_PATH`, or an explicit `libraryPath` option.
- Returns structured `ERR_LIBMPV_NOT_FOUND` when `libmpv` is absent on the host.
- Full `MpvPlayer` lifecycle (`create`, `destroy` / `Drop` calling `mpv_terminate_destroy`):
  - Playback: `loadFile`, `loadUrl`, `play`, `pause`, `togglePause`, `stop`, `seek` (`absolute` | `relative` | `percent`), `frameStep`, `frameBackStep`, `setSpeed`, `setVolume`, `setMute`, `setLoop`.
  - State & properties: `getState`, `getPropertyString`, `setPropertyString`, `command`.
  - Tracks, chapters, shaders & screenshots: `listTracks`, `selectAudioTrack`, `selectSubtitleTrack`, `addSubtitleFile`, `listChapters`, `seekChapter`, `setGlslShaders`, `clearGlslShaders`, `takeScreenshot`.

### 2. Pure-Rust Media Metadata & Cover Art Inspector (`lofty`)

Works natively with zero `libmpv` dependency across MP3, FLAC, OGG/Opus, OGG/Vorbis, WAV, MP4/M4A, AIFF, and other container formats supported by `lofty`:

- `inspectMediaMetadata(path)`: returns container format, duration, bitrates, sample rate, channels, bit depth, standard tags, embedded picture summaries, and custom tag pairs.
- `extractCoverArt(path, pictureIndex?)`: extracts embedded cover art as `{ mimeType, base64, byteLength }`.
- `saveCoverArt(path, outputPath, pictureIndex?)`: extracts and writes embedded cover art to disk.

### 3. Pure-Rust Subtitle Engine (SRT, WebVTT, ASS/SSA)

Works natively with zero `libmpv` dependency and zero OS capabilities required:

- `parseSubtitles(content, format?)`: auto-detects and parses SRT, WebVTT, and ASS/SSA, stripping inline markup and ASS override tags into `plainText` while preserving raw `text`, `style`, and `actor`.
- `convertSubtitles(content, targetFormat, sourceFormat?)`: converts across `"srt"`, `"vtt"`, and `"ass"`.
- `shiftSubtitles(content, offsetMs, scaleFactor?, format?)`: shifts timestamps and applies framerate scaling (such as `23.976 / 25.0`).
- `activeCuesAt(content, positionMs, format?)`: returns all cues active at a given timestamp.
- `searchSubtitles(content, query, format?)`: performs case-insensitive Unicode transcript search with character spans.

## Native Shell (`nsh.json`) Capability Matrix

| Operation | Required Capability |
| --- | --- |
| `Mpv.parseSubtitles`, `convertSubtitles`, `shiftSubtitles`, `activeCuesAt`, `searchSubtitles` | None |
| `Mpv.inspectMediaMetadata`, `Mpv.extractCoverArt` | `capabilities.fs.read` |
| `Mpv.saveCoverArt` | `capabilities.fs.read` (input) + `capabilities.fs.write` (output) |
| `Mpv.probeLibmpv`, `MpvPlayer.create` | `capabilities.application` |
| `MpvPlayer.loadFile`, `addSubtitleFile`, `setGlslShaders` | `capabilities.fs.read` |
| `MpvPlayer.takeScreenshot` | `capabilities.fs.write` |
| `MpvPlayer.loadUrl` | `capabilities.network` |

## Usage

### Standalone Rust (`libmpv-rs`)

```toml
[dependencies]
libmpv-rs = "0.1"
```

```rust
use std::path::Path;
use libmpv_rs::{SubtitleFormat, convert_subtitles, inspect_media_metadata, probe_libmpv};

let probe = probe_libmpv(None);
let meta = inspect_media_metadata(Path::new("track.mp3"))?;
let vtt = convert_subtitles("1\n00:00:01,000 --> 00:00:03,000\nHello\n", SubtitleFormat::Vtt, None)?;
```

### TSX (Native Shell via `nsh-mpv`)

```tsx
import { Mpv, MpvPlayer } from "nsh-mpv";

const probe = Mpv.probeLibmpv();
const meta = Mpv.inspectMediaMetadata("${pluginDir}/sample.mp3");
const cover = Mpv.extractCoverArt("${pluginDir}/sample.mp3", 0);
const vtt = Mpv.convertSubtitles(srtText, "vtt");
const shifted = Mpv.shiftSubtitles(srtText, 500, 23.976 / 25.0);

if (probe.available) {
  const player = MpvPlayer.create({ vo: "gpu", hardwareDecoding: "auto-safe" });
  player.loadFile("${dataDir}/clip.mkv");
  player.setSpeed(1.25);
  player.destroy();
}
```

## Development

```bash
devenv shell
taplo format --check
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p libmpv-rs --no-default-features --all-targets -- -D warnings
cargo clippy -p nsh-mpv --no-default-features --all-targets -- -D warnings
cargo test --workspace
cargo test -p libmpv-rs --no-default-features
cargo test -p nsh-mpv --no-default-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

## License

Licensed under the [Apache License, Version 2.0](LICENSE-APACHE).
