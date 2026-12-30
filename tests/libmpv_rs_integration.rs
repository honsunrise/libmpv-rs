//! Zero-mock integration tests for `libmpv-rs` covering:
//! 1. Pure-Rust `lofty` audio metadata & embedded PNG cover art extraction/saving on real WAV & MP3 files.
//! 2. Pure-Rust SRT, WebVTT, and ASS/SSA parsing, cross-format conversion, shifting/FPS scaling,
//!    timeline lookup, and case-insensitive Unicode transcript search.
//! 3. Dynamic `libmpv` runtime probing and live `MpvPlayer` lifecycle (when `libmpv` is installed).

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use libmpv_rs::{
    MpvCreateOptions, MpvError, MpvPlayer, SubtitleFormat, active_cues_at, convert_subtitles,
    detect_subtitle_format, extract_cover_art, inspect_media_metadata, parse_subtitles, probe_libmpv,
    save_cover_art, search_subtitles, shift_subtitles,
};
use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::{Accessor, ItemKey, TagExt};
use lofty::tag::{ItemValue, Tag, TagItem, TagType};

/// Minimal valid 1x1 red PNG image (69 bytes).
fn sample_png_bytes() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00,
        0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, 0x00,
        0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01,
        0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60,
        0x82,
    ]
}

/// Builds a valid 44.1 kHz, 16-bit stereo PCM WAV file with the requested duration in milliseconds.
fn write_pcm_wav(path: &Path, duration_ms: u32) {
    let sample_rate: u32 = 44_100;
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate: u32 = sample_rate * u32::from(block_align);
    let num_frames: u32 = (sample_rate * duration_ms) / 1_000;
    let data_len: u32 = num_frames * u32::from(block_align);
    let riff_size: u32 = 36 + data_len;

    let mut buf = Vec::with_capacity((riff_size + 8) as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&channels.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits_per_sample.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());

    for frame in 0..num_frames {
        let phase = (frame as f32) * 440.0 * std::f32::consts::TAU / (sample_rate as f32);
        let sample = (phase.sin() * 8_000.0) as i16;
        buf.extend_from_slice(&sample.to_le_bytes());
        buf.extend_from_slice(&sample.to_le_bytes());
    }

    std::fs::write(path, buf).expect("write wav fixture");
}

/// Writes a valid MPEG-1 Layer III (44.1 kHz, 128 kbps, stereo) stream and attaches a real ID3v2
/// tag with embedded PNG cover art using `lofty`'s tag writer.
fn write_tagged_mp3(path: &Path, cover_png: &[u8]) {
    // MPEG-1 Layer III frame header:
    // 0xFF 0xFB (sync + MPEG1 + Layer III + no CRC)
    // 0x90 (128 kbps + 44100 Hz + no padding)
    // 0x00 (stereo)
    // Frame size = floor(144 * 128000 / 44100) = 417 bytes.
    const FRAME_SIZE: usize = 417;
    const FRAME_COUNT: usize = 20; // ~522ms

    let mut mp3_bytes = Vec::with_capacity(FRAME_SIZE * FRAME_COUNT);
    for _ in 0..FRAME_COUNT {
        let mut frame = vec![0u8; FRAME_SIZE];
        frame[0] = 0xFF;
        frame[1] = 0xFB;
        frame[2] = 0x90;
        frame[3] = 0x00;
        mp3_bytes.extend_from_slice(&frame);
    }
    std::fs::write(path, &mp3_bytes).expect("write raw mp3 frames");

    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title("Midnight Signal".to_owned());
    tag.set_artist("Native Shell Ensemble".to_owned());
    tag.set_album("Pure Rust Sessions".to_owned());
    tag.insert_text(ItemKey::AlbumArtist, "Native Shell Studio".to_owned());
    tag.insert_text(ItemKey::RecordingDate, "2026".to_owned());
    tag.set_track(3);
    tag.set_track_total(12);
    tag.set_disk(1);
    tag.set_genre("Electronic".to_owned());
    tag.set_comment("Mastered for integration testing".to_owned());
    tag.insert(TagItem::new(
        ItemKey::EncoderSoftware,
        ItemValue::Text("libmpv-rs-fixture".to_owned()),
    ));

    let pic = Picture::unchecked(cover_png.to_vec())
        .pic_type(PictureType::CoverFront)
        .mime_type(MimeType::Png)
        .description("Front Sleeve")
        .build();
    tag.push_picture(pic);

    tag.save_to_path(path, WriteOptions::default())
        .expect("write ID3v2 tag to mp3");
}

#[test]
fn inspects_real_wav_and_tagged_mp3_with_byte_exact_cover_art() {
    let tmp = tempfile::tempdir().expect("tempdir");

    // 1. Real PCM WAV fixture
    let wav_path = tmp.path().join("tone.wav");
    write_pcm_wav(&wav_path, 500);
    let wav_meta = inspect_media_metadata(&wav_path).expect("inspect wav");
    assert_eq!(wav_meta.format, "WAV");
    assert_eq!(wav_meta.sample_rate_hz, Some(44_100));
    assert_eq!(wav_meta.channels, Some(2));
    assert_eq!(wav_meta.bit_depth, Some(16));
    assert!(
        (480..=520).contains(&wav_meta.duration_ms),
        "expected ~500ms WAV duration, got {}ms",
        wav_meta.duration_ms
    );

    // 2. Real MPEG MP3 + ID3v2 + embedded PNG cover art fixture
    let png_bytes = sample_png_bytes();
    let mp3_path = tmp.path().join("midnight.mp3");
    write_tagged_mp3(&mp3_path, &png_bytes);

    let meta = inspect_media_metadata(&mp3_path).expect("inspect mp3");
    assert_eq!(meta.format, "MP3");
    assert_eq!(meta.sample_rate_hz, Some(44_100));
    assert_eq!(meta.channels, Some(2));
    assert_eq!(meta.audio_bitrate_kbps, Some(128));
    assert!(
        meta.duration_ms >= 400,
        "expected >=400ms MP3 duration, got {}",
        meta.duration_ms
    );
    assert_eq!(meta.title.as_deref(), Some("Midnight Signal"));
    assert_eq!(meta.artist.as_deref(), Some("Native Shell Ensemble"));
    assert_eq!(meta.album.as_deref(), Some("Pure Rust Sessions"));
    assert_eq!(meta.album_artist.as_deref(), Some("Native Shell Studio"));
    assert_eq!(meta.year, Some(2026));
    assert_eq!(meta.track_number, Some(3));
    assert_eq!(meta.track_total, Some(12));
    assert_eq!(meta.disc_number, Some(1));
    assert_eq!(meta.genre.as_deref(), Some("Electronic"));
    assert_eq!(meta.comment.as_deref(), Some("Mastered for integration testing"));
    assert!(
        meta.custom_tags.iter().any(|t| t.value == "libmpv-rs-fixture"),
        "expected custom encoder tag in {:?}",
        meta.custom_tags
    );

    assert_eq!(meta.pictures.len(), 1);
    assert_eq!(meta.pictures[0].mime_type, "image/png");
    assert_eq!(meta.pictures[0].picture_type, "CoverFront");
    assert_eq!(meta.pictures[0].description.as_deref(), Some("Front Sleeve"));
    assert_eq!(meta.pictures[0].byte_length, png_bytes.len() as u64);

    // Byte-exact base64 extraction
    let cover = extract_cover_art(&mp3_path, Some(0)).expect("extract cover art");
    assert_eq!(cover.mime_type, "image/png");
    assert_eq!(cover.byte_length, png_bytes.len() as u64);
    let decoded = BASE64_STANDARD
        .decode(&cover.base64)
        .expect("decode base64 cover art");
    assert_eq!(decoded, png_bytes);

    // Out-of-range picture index returns NotFound
    let oob = extract_cover_art(&mp3_path, Some(5)).expect_err("out-of-range index must error");
    assert_eq!(oob.code(), "ENOENT");

    // Byte-exact cover art save to disk
    let cover_out = tmp.path().join("extracted/front.png");
    let saved = save_cover_art(&mp3_path, &cover_out, None).expect("save cover art");
    assert_eq!(saved.mime_type, "image/png");
    assert_eq!(saved.byte_length, png_bytes.len() as u64);
    assert_eq!(std::fs::read(&cover_out).expect("read saved png"), png_bytes);
}

#[test]
fn parses_converts_shifts_and_searches_srt_vtt_and_ass_subtitles() {
    let ass_script = "\u{feff}[Script Info]\n\
Title: Demo Episode\n\
ScriptType: v4.00+\n\n\
[V4+ Styles]\n\
Format: Name, Fontname, Fontsize\n\
Style: Default,Arial,20\n\n\
[Events]\n\
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: 0,0:00:01.00,0:00:04.50,Default,Alice,0,0,0,,{\\an8\\b1}Hello\\N{\\i1}World!\\hReady?\n\
Dialogue: 0,0:00:03.00,0:00:07.00,Sign,Narrator,0,0,0,,Chapter 1: 字幕同步引擎\n\
Dialogue: 0,0:00:10.00,0:00:12.50,Default,Bob,0,0,0,,Frame-accurate sync at 23.976fps.\n";

    assert_eq!(detect_subtitle_format(ass_script).unwrap(), SubtitleFormat::Ass);
    let ass_doc = parse_subtitles(ass_script, None).expect("parse ASS");
    assert_eq!(ass_doc.format, SubtitleFormat::Ass);
    assert_eq!(ass_doc.cue_count, 3);
    assert_eq!(ass_doc.duration_ms, 12_500);
    assert_eq!(ass_doc.cues[0].start_ms, 1_000);
    assert_eq!(ass_doc.cues[0].end_ms, 4_500);
    assert_eq!(ass_doc.cues[0].style.as_deref(), Some("Default"));
    assert_eq!(ass_doc.cues[0].actor.as_deref(), Some("Alice"));
    assert!(ass_doc.cues[0].text.contains("{\\an8\\b1}"));
    assert_eq!(ass_doc.cues[0].plain_text, "Hello\nWorld! Ready?");

    // Cross-format conversion round-trip: ASS -> VTT -> SRT -> ASS
    let vtt_text = convert_subtitles(ass_script, SubtitleFormat::Vtt, None).expect("ASS -> VTT");
    assert!(vtt_text.starts_with("WEBVTT"));
    assert!(vtt_text.contains("<v Alice>Hello\nWorld! Ready?</v>"));
    let vtt_doc = parse_subtitles(&vtt_text, None).expect("parse generated VTT");
    assert_eq!(vtt_doc.format, SubtitleFormat::Vtt);
    assert_eq!(vtt_doc.cue_count, 3);
    assert_eq!(vtt_doc.cues[0].actor.as_deref(), Some("Alice"));
    assert_eq!(vtt_doc.cues[0].plain_text, "Hello\nWorld! Ready?");

    let srt_text = convert_subtitles(&vtt_text, SubtitleFormat::Srt, None).expect("VTT -> SRT");
    assert!(srt_text.contains("00:00:01,000 --> 00:00:04,500"));
    let srt_doc = parse_subtitles(&srt_text, None).expect("parse generated SRT");
    assert_eq!(srt_doc.format, SubtitleFormat::Srt);
    assert_eq!(srt_doc.cue_count, 3);
    assert_eq!(srt_doc.cues[1].plain_text, "Chapter 1: 字幕同步引擎");

    let back_to_ass = convert_subtitles(&srt_text, SubtitleFormat::Ass, None).expect("SRT -> ASS");
    let roundtrip_ass = parse_subtitles(&back_to_ass, None).expect("parse roundtrip ASS");
    assert_eq!(roundtrip_ass.cue_count, 3);
    assert_eq!(roundtrip_ass.cues[2].start_ms, 10_000);
    assert_eq!(roundtrip_ass.cues[2].end_ms, 12_500);

    // WebVTT with NOTE block, short MM:SS.mmm timestamps, and cue settings
    let vtt_short = "WEBVTT - Intro\n\nNOTE ignore this comment\n\n00:02.500 --> 00:05.250 align:middle\n<i>Short</i> &amp; sweet\n";
    let parsed_short = parse_subtitles(vtt_short, None).expect("parse short VTT");
    assert_eq!(parsed_short.cue_count, 1);
    assert_eq!(parsed_short.cues[0].start_ms, 2_500);
    assert_eq!(parsed_short.cues[0].end_ms, 5_250);
    assert_eq!(parsed_short.cues[0].plain_text, "Short & sweet");

    // Shift + FPS stretch (23.976fps -> 25fps scale = 23.976 / 25.0)
    let fps_scale = 23.976_f64 / 25.0_f64;
    let shifted = shift_subtitles(&srt_text, 500, Some(fps_scale), None).expect("shift & scale");
    assert_eq!(shifted.document.cues[2].start_ms, 10_090); // 10000 * 0.95904 + 500 = 10090.4
    assert!(shifted.content.contains("00:00:10,090 -->"));

    // Negative offset clamps cleanly to 0 without underflow
    let clamped = shift_subtitles(&srt_text, -5_000, None, None).expect("negative clamp");
    assert_eq!(clamped.document.cues[0].start_ms, 0);
    assert_eq!(clamped.document.cues[0].end_ms, 0);
    assert_eq!(clamped.document.cues[2].start_ms, 5_000);

    // Overlapping timeline lookup at t=3500ms returns cues 1 and 2
    let active = active_cues_at(ass_script, 3_500, None).expect("active cues");
    assert_eq!(active.len(), 2);
    assert_eq!(active[0].index, 1);
    assert_eq!(active[1].index, 2);

    // Boundary exclusivity: at t=4500ms cue 1 has ended, cue 2 remains active
    let active_boundary = active_cues_at(ass_script, 4_500, None).expect("boundary cues");
    assert_eq!(active_boundary.len(), 1);
    assert_eq!(active_boundary[0].index, 2);

    // Case-insensitive & Unicode search
    let en_hits = search_subtitles(ass_script, "FRAME-ACCURATE", None).expect("search en");
    assert_eq!(en_hits.len(), 1);
    assert_eq!(en_hits[0].cue.index, 3);
    assert_eq!(en_hits[0].match_start, 0);
    assert_eq!(en_hits[0].match_end, 14);

    let zh_hits = search_subtitles(ass_script, "字幕同步", None).expect("search zh");
    assert_eq!(zh_hits.len(), 1);
    assert_eq!(zh_hits[0].cue.index, 2);
}

#[test]
fn subtitle_edge_cases_utf8_overflow_preservation_entities_and_unicode_search() {
    // 1. Non-ASCII ASS header (byte 9 falls inside multi-byte UTF-8 char) must not panic
    let utf8_ass = "[Script Info]\n\
Title: 中文标题测试\n\
ScriptType: v4.00+\n\n\
[V4+ Styles]\n\
Format: Name, Fontname, Fontsize\n\
Style: Sign,Noto Sans,24\n\n\
[Events]\n\
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: 0,0:00:01.00,0:00:03.50,Sign,Alice,0,0,0,,{\\an8\\b1}Hello, world!\n";
    let parsed_utf8 = parse_subtitles(utf8_ass, None).expect("parse non-ASCII ASS header");
    assert_eq!(parsed_utf8.cue_count, 1);
    assert_eq!(parsed_utf8.cues[0].plain_text, "Hello, world!");

    // 2. shift_subtitles preserves ASS headers, styles, and override tags
    let shifted_ass = shift_subtitles(utf8_ass, 500, None, None).expect("shift ASS in-place");
    assert!(shifted_ass.content.contains("Title: 中文标题测试"));
    assert!(shifted_ass.content.contains("Style: Sign,Noto Sans,24"));
    assert!(shifted_ass.content.contains("{\\an8\\b1}Hello, world!"));
    assert!(shifted_ass.content.contains("0:00:01.50,0:00:04.00"));

    // 3. shift_subtitles preserves WebVTT NOTE blocks, cue IDs, and cue settings
    let vtt_with_meta = "WEBVTT - Demo\n\n\
NOTE\n\
00:00:00.000 --> 00:00:01.000\n\
Commented cue\n\n\
NOTEworthy\n\
00:00:01.000 --> 00:00:03.000 align:middle line:80%\n\
<i>Keep</i> tags\n\n\
STYLE-1\n\
00:00:04.000 --> 00:00:06.000\n\
Second cue\n";
    let parsed_vtt = parse_subtitles(vtt_with_meta, None).expect("parse VTT with NOTEworthy/STYLE-1 IDs");
    assert_eq!(parsed_vtt.cue_count, 2);
    assert_eq!(parsed_vtt.cues[0].plain_text, "Keep tags");
    assert_eq!(parsed_vtt.cues[1].plain_text, "Second cue");

    let shifted_vtt = shift_subtitles(vtt_with_meta, 250, None, None).expect("shift VTT in-place");
    assert!(
        shifted_vtt
            .content
            .contains("NOTE\n00:00:00.000 --> 00:00:01.000")
    );
    assert!(
        shifted_vtt
            .content
            .contains("NOTEworthy\n00:00:01.250 --> 00:00:03.250 align:middle line:80%")
    );
    assert!(shifted_vtt.content.contains("<i>Keep</i> tags"));

    // 4. SRT cue text containing [Events] or Dialogue: must still detect as SRT
    let srt_with_ass_words = "1\n00:00:01,000 --> 00:00:03,000\n[Events]\nDialogue: hello\n";
    assert_eq!(
        detect_subtitle_format(srt_with_ass_words).expect("detect SRT"),
        SubtitleFormat::Srt
    );
    let parsed_srt_words = parse_subtitles(srt_with_ass_words, None).expect("parse SRT");
    assert_eq!(parsed_srt_words.cue_count, 1);

    // 5. Timestamp overflow and shift overflow return Subtitle error (never panic or reset to 0)
    let overflow_srt = "1\n9999999999999:00:00,000 --> 9999999999999:00:01,000\nBoom\n";
    assert!(parse_subtitles(overflow_srt, Some(SubtitleFormat::Srt)).is_err());
    let overflow_ass = "Dialogue: 0,9999999999999:00:00.00,9999999999999:00:01.00,Default,,0,0,0,,Boom\n";
    assert!(parse_subtitles(overflow_ass, Some(SubtitleFormat::Ass)).is_err());
    assert!(shift_subtitles(utf8_ass, 0, Some(f64::MAX), None).is_err());
    assert!(shift_subtitles(utf8_ass, 0, Some(1e20), None).is_err());

    // 6. Long fractional digits truncate cleanly; invalid fraction errors
    let long_frac = "1\n00:00:01,123456789012345678901 --> 00:00:02,500\nHi\n";
    let parsed_long_frac = parse_subtitles(long_frac, None).expect("parse long fraction");
    assert_eq!(parsed_long_frac.cues[0].start_ms, 1_123);
    let bad_frac = "1\n00:00:01,abc --> 00:00:02,000\nHi\n";
    assert!(parse_subtitles(bad_frac, Some(SubtitleFormat::Srt)).is_err());

    // 7. Single-pass entity decoding & WebVTT escaping round-trip
    let entity_srt = "1\n00:00:01,000 --> 00:00:03,000\n&amp;lt; and &lt;b&gt;literal&lt;/b&gt;\n";
    let entity_doc = parse_subtitles(entity_srt, None).expect("parse entity SRT");
    assert_eq!(entity_doc.cues[0].plain_text, "&lt; and <b>literal</b>");
    let vtt_escaped = convert_subtitles(entity_srt, SubtitleFormat::Vtt, None).expect("convert to VTT");
    assert!(vtt_escaped.contains("&amp;lt; and &lt;b&gt;literal&lt;/b&gt;"));
    let vtt_roundtrip = parse_subtitles(&vtt_escaped, None).expect("round-trip VTT");
    assert_eq!(vtt_roundtrip.cues[0].plain_text, "&lt; and <b>literal</b>");

    // 8. Comma in WebVTT voice actor must not corrupt ASS Dialogue columns
    let comma_actor_vtt = "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\n<v Doe, Jane>Hello, there!</v>\n";
    let ass_from_comma = convert_subtitles(comma_actor_vtt, SubtitleFormat::Ass, None).expect("VTT -> ASS");
    let parsed_ass_comma = parse_subtitles(&ass_from_comma, None).expect("re-parse ASS");
    assert_eq!(parsed_ass_comma.cue_count, 1);
    assert_eq!(parsed_ass_comma.cues[0].plain_text, "Hello, there!");

    // 9. Unicode case-folding search maps back to original plain_text character offsets
    //    AND handles Greek final sigma consistently (`ΟΣ` matches `ΟΣ`, `ος`, `οσ`).
    let dotted_srt = "1\n00:00:01,000 --> 00:00:02,000\nİx\n\n2\n00:00:03,000 --> 00:00:04,000\nΟΣ\n";
    let hits = search_subtitles(dotted_srt, "x", None).expect("search after Turkish dotted I");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].match_start, 1);
    assert_eq!(hits[0].match_end, 2);

    let greek_upper = search_subtitles(dotted_srt, "ΟΣ", None).expect("search Greek OS uppercase");
    assert_eq!(greek_upper.len(), 1);
    assert_eq!(greek_upper[0].cue.index, 2);
    assert_eq!(greek_upper[0].match_start, 0);
    assert_eq!(greek_upper[0].match_end, 2);
    assert_eq!(
        search_subtitles(dotted_srt, "ος", None)
            .expect("search Greek final sigma")
            .len(),
        1
    );

    // 10. WebVTT inline cue timestamps shift alongside the cue and drop out-of-bounds timestamps
    let vtt_inline = "WEBVTT\n\n00:01.000 --> 00:03.000\nHello <00:02.000>world\n";
    let shifted_inline = shift_subtitles(vtt_inline, 3_000, None, None).expect("shift VTT inline ts");
    assert!(shifted_inline.content.contains("00:00:04.000 --> 00:00:06.000"));
    assert!(shifted_inline.content.contains("Hello <00:00:05.000>world"));

    let clamped_inline = shift_subtitles(vtt_inline, -2_500, None, None).expect("clamp VTT inline ts");
    assert!(clamped_inline.content.contains("00:00:00.000 --> 00:00:00.500"));
    assert!(clamped_inline.content.contains("Hello world"));
    assert!(!clamped_inline.content.contains("<00:"));

    // 11. ASS double newline (\N\N) converts to valid SRT and WebVTT without breaking cue blocks
    let ass_blank_line = "Dialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,Hello\\N\\NWorld\n";
    let srt_from_blank = convert_subtitles(ass_blank_line, SubtitleFormat::Srt, None).expect("ASS -> SRT");
    let reparsed_srt_blank = parse_subtitles(&srt_from_blank, None).expect("re-parse SRT with blank line");
    assert_eq!(reparsed_srt_blank.cue_count, 1);
    assert!(reparsed_srt_blank.cues[0].plain_text.contains("Hello"));
    assert!(reparsed_srt_blank.cues[0].plain_text.contains("World"));

    let vtt_from_blank = convert_subtitles(ass_blank_line, SubtitleFormat::Vtt, None).expect("ASS -> VTT");
    let reparsed_vtt_blank = parse_subtitles(&vtt_from_blank, None).expect("re-parse VTT with blank line");
    assert_eq!(reparsed_vtt_blank.cue_count, 1);
    assert!(reparsed_vtt_blank.cues[0].plain_text.contains("World"));

    // 12. VTT -> SRT preserves literal escaped markup (`&lt;b&gt;`) across round-trip
    let vtt_literal_tag = "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\n&lt;b&gt;\n";
    let srt_literal = convert_subtitles(vtt_literal_tag, SubtitleFormat::Srt, None).expect("VTT -> SRT");
    assert!(srt_literal.contains("&lt;b&gt;"));
    let reparsed_srt_literal = parse_subtitles(&srt_literal, None).expect("re-parse literal tag SRT");
    assert_eq!(reparsed_srt_literal.cues[0].plain_text, "<b>");
}

#[test]
fn metadata_probes_content_regardless_of_extension_and_collects_secondary_tag_pictures() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let png_front = sample_png_bytes();
    let mut png_back = sample_png_bytes();
    png_back[0] = 0x89;

    // 1. Misnamed extension (.dat) still detected by file content via Probe::guess_file_type
    let misnamed = tmp.path().join("audio_blob.dat");
    write_tagged_mp3(&misnamed, &png_front);
    let meta = inspect_media_metadata(&misnamed).expect("inspect misnamed MP3 via content probe");
    assert_eq!(meta.format, "MP3");
    assert_eq!(meta.title.as_deref(), Some("Midnight Signal"));
    assert_eq!(meta.pictures.len(), 1);

    // 2. Multi-tag FLAC file (primary VorbisComments picture + prepended secondary ID3v2 APIC)
    //    exposes both pictures in deterministic primary-first order.
    let flac_path = tmp.path().join("multi_tag.flac");
    let mut flac_bytes = Vec::with_capacity(42);
    flac_bytes.extend_from_slice(b"fLaC");
    flac_bytes.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]); // last=1, STREAMINFO, len=34
    flac_bytes.extend_from_slice(&[0x10, 0x00, 0x10, 0x00]); // min/max block size 4096
    flac_bytes.extend_from_slice(&[0x00; 6]); // min/max frame size
    flac_bytes.extend_from_slice(&[0x0A, 0xC4, 0x42, 0xF0, 0x00, 0x00, 0xAC, 0x44]); // 44.1kHz, 2ch, 16bit, 1s
    flac_bytes.extend_from_slice(&[0x00; 16]); // MD5
    std::fs::write(&flac_path, &flac_bytes).expect("write minimal flac");

    let mut vorbis = Tag::new(TagType::VorbisComments);
    vorbis.set_title("Dual Tag FLAC".to_owned());
    vorbis.push_picture(
        Picture::unchecked(png_front.clone())
            .pic_type(PictureType::CoverFront)
            .mime_type(MimeType::Png)
            .description("Front FLAC Picture")
            .build(),
    );
    vorbis
        .save_to_path(&flac_path, WriteOptions::default())
        .expect("write VorbisComments + PICTURE block to flac");

    let mut id3_secondary = Tag::new(TagType::Id3v2);
    id3_secondary.push_picture(
        Picture::unchecked(png_back.clone())
            .pic_type(PictureType::CoverBack)
            .mime_type(MimeType::Png)
            .description("Prepended ID3v2 CoverBack")
            .build(),
    );
    let mut combined = Vec::new();
    id3_secondary
        .dump_to(&mut combined, WriteOptions::default())
        .expect("serialize secondary ID3v2 tag");
    combined.extend_from_slice(&std::fs::read(&flac_path).expect("read flac with vorbis picture"));
    std::fs::write(&flac_path, &combined).expect("write dual-tag flac");

    let multi_meta = inspect_media_metadata(&flac_path).expect("inspect dual-tag FLAC");
    assert_eq!(multi_meta.format, "FLAC");
    assert_eq!(multi_meta.pictures.len(), 2);
    assert_eq!(multi_meta.pictures[0].picture_type, "CoverFront");
    assert_eq!(multi_meta.pictures[1].picture_type, "CoverBack");

    let second = extract_cover_art(&flac_path, Some(1)).expect("extract secondary picture");
    assert_eq!(second.byte_length, png_back.len() as u64);
}

#[test]
fn probes_libmpv_and_exercises_live_player_if_installed() {
    // Missing explicit library path must produce structured ERR_LIBMPV_NOT_FOUND
    let missing_path = "/nonexistent/path/to/libmpv_does_not_exist.so.99";
    let missing_probe = probe_libmpv(Some(missing_path));
    assert!(!missing_probe.available);
    assert_eq!(missing_probe.library_path.as_deref(), Some(missing_path));
    assert!(missing_probe.error.is_some());

    let create_err = match MpvPlayer::create(MpvCreateOptions {
        library_path: Some(missing_path.to_owned()),
        ..MpvCreateOptions::default()
    }) {
        Ok(_) => panic!("missing library path must fail"),
        Err(err) => err,
    };
    assert_eq!(create_err.code(), "ERR_LIBMPV_NOT_FOUND");
    assert!(matches!(create_err, MpvError::LibraryNotFound(_)));

    // System probe: if libmpv is installed on this host, exercise live player lifecycle!
    let sys_probe = probe_libmpv(None);
    if sys_probe.available {
        assert!(sys_probe.library_path.is_some());
        assert!(sys_probe.client_api_version.is_some());

        let player = MpvPlayer::create(MpvCreateOptions {
            vo: Some("null".to_owned()),
            ao: Some("null".to_owned()),
            idle: Some(true),
            terminal: Some(false),
            ..MpvCreateOptions::default()
        })
        .expect("create live headless libmpv player");
        assert!(player.is_alive());
        assert!(!player.client_api_version().is_empty());

        player.set_volume(75.0).expect("set volume");
        player.set_speed(1.25).expect("set speed");
        player.set_mute(true).expect("set mute");
        player.set_loop("inf").expect("set loop");
        player.clear_glsl_shaders().expect("clear shaders");

        let state = player.get_state().expect("get state");
        assert!((state.volume - 75.0).abs() < 0.5);
        assert!((state.speed - 1.25).abs() < 0.01);
        assert!(state.muted);
        assert!(player.list_tracks().expect("list tracks").is_empty());
        assert!(player.list_chapters().expect("list chapters").is_empty());

        player.destroy();
        assert!(!player.is_alive());
        let after_destroy = player.get_state().expect_err("must fail after destroy");
        assert_eq!(after_destroy.code(), "ERR_PLAYER_DESTROYED");
    }
}
