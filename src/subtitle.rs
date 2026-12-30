//! Pure-Rust SRT, WebVTT, and ASS/SSA subtitle parser, converter, time-shifter, and search engine.

#![forbid(unsafe_code)]

use std::fmt::Write as _;

use crate::error::{MpvError, Result};
use crate::types::{ShiftedSubtitles, SubtitleCue, SubtitleDocument, SubtitleFormat, SubtitleSearchMatch};

/// Detects the subtitle syntax format (`srt`, `vtt`, or `ass`) from raw text content.
pub fn detect_subtitle_format(content: &str) -> Result<SubtitleFormat> {
    let normalized = strip_bom(content).replace("\r\n", "\n").replace('\r', "\n");
    let first_non_empty = normalized.lines().map(str::trim).find(|line| !line.is_empty());
    let Some(first) = first_non_empty else {
        return Err(MpvError::Subtitle("subtitle content is empty".to_owned()));
    };

    if is_vtt_header_line(first) {
        return Ok(SubtitleFormat::Vtt);
    }

    if let Some(first_non_comment) = normalized
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with(';'))
        && is_ass_section_header(first_non_comment)
    {
        return Ok(SubtitleFormat::Ass);
    }

    if normalized
        .lines()
        .any(|line| line.contains("-->") && parse_arrow_timing(line).is_ok())
    {
        return Ok(SubtitleFormat::Srt);
    }

    if normalized.lines().any(|line| {
        let trimmed = line.trim();
        is_ass_section_header(trimmed) || strip_prefix_ignore_ascii_case(trimmed, "Dialogue:").is_some()
    }) {
        return Ok(SubtitleFormat::Ass);
    }

    Err(MpvError::Subtitle(
        "unable to detect subtitle format (expected SRT, WebVTT, or ASS/SSA)".to_owned(),
    ))
}

/// Parses raw SRT, WebVTT, or ASS/SSA subtitle text into a normalized [`SubtitleDocument`].
pub fn parse_subtitles(content: &str, format: Option<SubtitleFormat>) -> Result<SubtitleDocument> {
    let detected = match format {
        Some(fmt) => fmt,
        None => detect_subtitle_format(content)?,
    };

    let cues = match detected {
        SubtitleFormat::Srt => parse_srt(content)?,
        SubtitleFormat::Vtt => parse_vtt(content)?,
        SubtitleFormat::Ass => parse_ass(content)?,
    };

    let cue_count = u32::try_from(cues.len()).unwrap_or(u32::MAX);
    let duration_ms = cues.iter().map(|c| c.end_ms).max().unwrap_or(0);

    Ok(SubtitleDocument {
        format: detected,
        cue_count,
        duration_ms,
        cues,
    })
}

/// Formats a parsed [`SubtitleDocument`] into SRT, WebVTT, or ASS text.
pub fn format_subtitles(doc: &SubtitleDocument, target_format: SubtitleFormat) -> String {
    match target_format {
        SubtitleFormat::Srt => format_srt(&doc.cues),
        SubtitleFormat::Vtt => format_vtt(&doc.cues),
        SubtitleFormat::Ass => format_ass(&doc.cues),
    }
}

/// Parses subtitle content and converts it to `target_format` (`srt`, `vtt`, or `ass`).
pub fn convert_subtitles(
    content: &str,
    target_format: SubtitleFormat,
    source_format: Option<SubtitleFormat>,
) -> Result<String> {
    let doc = parse_subtitles(content, source_format)?;
    Ok(format_subtitles(&doc, target_format))
}

/// Shifts subtitle timestamps by `offset_ms` and scales them by `scale_factor` (e.g. `23.976 / 25.0`).
///
/// Negative resulting timestamps are clamped to `0`, and each cue's `end_ms` is guaranteed to be
/// at least `start_ms`. Source headers, styles, ASS override tags, and WebVTT cue settings are
/// preserved in the returned serialized content.
pub fn shift_subtitles(
    content: &str,
    offset_ms: i64,
    scale_factor: Option<f64>,
    format: Option<SubtitleFormat>,
) -> Result<ShiftedSubtitles> {
    let scale = scale_factor.unwrap_or(1.0);
    if !scale.is_finite() || scale <= 0.0 {
        return Err(MpvError::InvalidArgument(
            "scale_factor must be a finite number greater than 0".to_owned(),
        ));
    }

    let mut doc = parse_subtitles(content, format)?;
    for cue in &mut doc.cues {
        let new_start = apply_shift(cue.start_ms, offset_ms, scale)?;
        let new_end = apply_shift(cue.end_ms, offset_ms, scale)?.max(new_start);
        cue.start_ms = new_start;
        cue.end_ms = new_end;
    }
    doc.duration_ms = doc.cues.iter().map(|c| c.end_ms).max().unwrap_or(0);
    let formatted = rewrite_shifted_content(content, doc.format, &doc.cues, offset_ms, scale)?;

    Ok(ShiftedSubtitles {
        document: doc,
        content: formatted,
    })
}

/// Returns all subtitle cues active at `position_ms` (`start_ms <= position_ms < end_ms`).
pub fn active_cues_at(
    content: &str,
    position_ms: u64,
    format: Option<SubtitleFormat>,
) -> Result<Vec<SubtitleCue>> {
    let doc = parse_subtitles(content, format)?;
    Ok(doc.active_cues_at(position_ms))
}

/// Performs case-insensitive substring search across cue plain text.
pub fn search_subtitles(
    content: &str,
    query: &str,
    format: Option<SubtitleFormat>,
) -> Result<Vec<SubtitleSearchMatch>> {
    let doc = parse_subtitles(content, format)?;
    Ok(doc.search(query))
}

impl SubtitleDocument {
    /// Returns all cues active at `position_ms` (`start_ms <= position_ms < end_ms`, plus zero-length hits).
    pub fn active_cues_at(&self, position_ms: u64) -> Vec<SubtitleCue> {
        self.cues
            .iter()
            .filter(|cue| {
                (cue.start_ms <= position_ms && position_ms < cue.end_ms)
                    || (cue.start_ms == cue.end_ms && cue.start_ms == position_ms)
            })
            .cloned()
            .collect()
    }

    /// Searches cues case-insensitively over `plain_text`, returning character match spans in
    /// `plain_text` character indices.
    pub fn search(&self, query: &str) -> Vec<SubtitleSearchMatch> {
        let needle = query.trim();
        if needle.is_empty() {
            return Vec::new();
        }
        let needle_folded = fold_search_string(needle);

        let mut matches = Vec::new();
        for cue in &self.cues {
            if let Some((char_start, char_end)) =
                find_case_insensitive_char_span(&cue.plain_text, &needle_folded)
            {
                matches.push(SubtitleSearchMatch {
                    cue: cue.clone(),
                    match_start: u32::try_from(char_start).unwrap_or(u32::MAX),
                    match_end: u32::try_from(char_end).unwrap_or(u32::MAX),
                });
            }
        }
        matches
    }
}

fn push_folded_char(out: &mut String, ch: char, mut on_emit: impl FnMut(usize)) {
    if ch == 'ς' {
        on_emit(out.len());
        out.push('σ');
        return;
    }
    for lc in ch.to_lowercase() {
        on_emit(out.len());
        out.push(if lc == 'ς' { 'σ' } else { lc });
    }
}

fn fold_search_string(input: &str) -> String {
    let mut folded = String::with_capacity(input.len());
    for ch in input.chars() {
        push_folded_char(&mut folded, ch, |_| {});
    }
    folded
}

fn find_case_insensitive_char_span(haystack: &str, needle_folded: &str) -> Option<(usize, usize)> {
    let mut hay_folded = String::with_capacity(haystack.len());
    let mut folded_byte_to_orig_char: Vec<(usize, usize)> = Vec::new();
    for (orig_char_idx, ch) in haystack.chars().enumerate() {
        push_folded_char(&mut hay_folded, ch, |byte_pos| {
            folded_byte_to_orig_char.push((byte_pos, orig_char_idx));
        });
    }

    let start_byte = hay_folded.find(needle_folded)?;
    let end_byte = start_byte + needle_folded.len();

    let start_pos = folded_byte_to_orig_char
        .binary_search_by_key(&start_byte, |&(b, _)| b)
        .ok()?;
    let orig_start = folded_byte_to_orig_char[start_pos].1;

    let end_pos = folded_byte_to_orig_char.partition_point(|&(b, _)| b < end_byte);
    let orig_end = if end_pos > start_pos {
        folded_byte_to_orig_char[end_pos - 1].1 + 1
    } else {
        orig_start
    };

    Some((orig_start, orig_end))
}

fn apply_shift(ms: u64, offset_ms: i64, scale: f64) -> Result<u64> {
    if (scale - 1.0).abs() == 0.0 {
        let shifted = i128::from(ms) + i128::from(offset_ms);
        if shifted <= 0 {
            return Ok(0);
        }
        return u64::try_from(shifted)
            .map_err(|_| MpvError::Subtitle("shifted subtitle timestamp overflows u64".to_owned()));
    }

    let scaled = (ms as f64) * scale + (offset_ms as f64);
    if scaled.is_nan() || scaled == f64::INFINITY || scaled >= u64::MAX as f64 {
        return Err(MpvError::Subtitle(
            "shifted subtitle timestamp overflows supported range".to_owned(),
        ));
    }
    if scaled <= 0.0 {
        return Ok(0);
    }
    let rounded = scaled.round();
    if !rounded.is_finite() || rounded >= u64::MAX as f64 {
        return Err(MpvError::Subtitle(
            "shifted subtitle timestamp overflows supported range".to_owned(),
        ));
    }
    Ok(rounded as u64)
}

fn strip_bom(input: &str) -> &str {
    input.strip_prefix('\u{feff}').unwrap_or(input)
}

fn is_vtt_header_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed == "WEBVTT" || trimmed.starts_with("WEBVTT ") || trimmed.starts_with("WEBVTT\t")
}

fn is_vtt_metadata_block(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == "STYLE"
        || trimmed == "REGION"
        || trimmed == "NOTE"
        || trimmed.starts_with("NOTE ")
        || trimmed.starts_with("NOTE\t")
}

fn is_ass_section_header(trimmed: &str) -> bool {
    trimmed.eq_ignore_ascii_case("[script info]")
        || trimmed.eq_ignore_ascii_case("[v4+ styles]")
        || trimmed.eq_ignore_ascii_case("[v4 styles]")
        || trimmed.eq_ignore_ascii_case("[events]")
}

fn parse_srt(content: &str) -> Result<Vec<SubtitleCue>> {
    let normalized = strip_bom(content).replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut i = 0;

    while i < lines.len() {
        while i < lines.len() && lines[i].trim().is_empty() {
            i += 1;
        }
        if i >= lines.len() {
            break;
        }

        // Optional numeric cue sequence line.
        let timing_line = if lines[i].contains("-->") {
            let line = lines[i];
            i += 1;
            line
        } else if i + 1 < lines.len() && lines[i + 1].contains("-->") {
            i += 1;
            let line = lines[i];
            i += 1;
            line
        } else {
            return Err(MpvError::Subtitle(format!(
                "invalid SRT block near line {}: expected timestamp arrow `-->`",
                i + 1
            )));
        };

        let (start_ms, end_ms) = parse_arrow_timing(timing_line)?;

        let mut text_lines = Vec::new();
        while i < lines.len() && !lines[i].trim().is_empty() {
            text_lines.push(lines[i]);
            i += 1;
        }

        let raw_text = text_lines.join("\n");
        let plain_text = strip_inline_markup(&raw_text);
        let index = u32::try_from(cues.len() + 1).unwrap_or(u32::MAX);

        cues.push(SubtitleCue {
            index,
            start_ms,
            end_ms,
            text: raw_text,
            plain_text,
            style: None,
            actor: None,
        });
    }

    Ok(cues)
}

fn parse_vtt(content: &str) -> Result<Vec<SubtitleCue>> {
    let normalized = strip_bom(content).replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut i = 0;

    while i < lines.len() && lines[i].trim().is_empty() {
        i += 1;
    }
    if i >= lines.len() || !is_vtt_header_line(lines[i]) {
        return Err(MpvError::Subtitle("missing `WEBVTT` header".to_owned()));
    }
    i += 1;
    // Skip any header metadata lines until first blank line.
    while i < lines.len() && !lines[i].trim().is_empty() {
        i += 1;
    }

    let mut cues = Vec::new();
    while i < lines.len() {
        while i < lines.len() && lines[i].trim().is_empty() {
            i += 1;
        }
        if i >= lines.len() {
            break;
        }

        if is_vtt_metadata_block(lines[i]) {
            while i < lines.len() && !lines[i].trim().is_empty() {
                i += 1;
            }
            continue;
        }

        let timing_line = if lines[i].contains("-->") {
            let line = lines[i];
            i += 1;
            line
        } else if i + 1 < lines.len() && lines[i + 1].contains("-->") {
            i += 1;
            let line = lines[i];
            i += 1;
            line
        } else {
            return Err(MpvError::Subtitle(format!(
                "invalid WebVTT block near line {}: expected timestamp arrow `-->`",
                i + 1
            )));
        };

        let (start_ms, end_ms) = parse_arrow_timing(timing_line)?;

        let mut text_lines = Vec::new();
        while i < lines.len() && !lines[i].trim().is_empty() {
            text_lines.push(lines[i]);
            i += 1;
        }

        let raw_text = text_lines.join("\n");
        let actor = extract_vtt_voice(&raw_text);
        let plain_text = strip_inline_markup(&raw_text);
        let index = u32::try_from(cues.len() + 1).unwrap_or(u32::MAX);

        cues.push(SubtitleCue {
            index,
            start_ms,
            end_ms,
            text: raw_text,
            plain_text,
            style: None,
            actor,
        });
    }

    Ok(cues)
}

fn default_ass_format_cols() -> Vec<String> {
    vec![
        "layer".to_owned(),
        "start".to_owned(),
        "end".to_owned(),
        "style".to_owned(),
        "name".to_owned(),
        "marginl".to_owned(),
        "marginr".to_owned(),
        "marginv".to_owned(),
        "effect".to_owned(),
        "text".to_owned(),
    ]
}

fn parse_ass(content: &str) -> Result<Vec<SubtitleCue>> {
    let normalized = strip_bom(content).replace("\r\n", "\n").replace('\r', "\n");

    let mut in_events = false;
    let mut format_cols = default_ass_format_cols();
    let mut has_ass_section = false;
    let mut cues = Vec::new();

    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if is_ass_section_header(trimmed) {
                has_ass_section = true;
            }
            in_events = trimmed.eq_ignore_ascii_case("[events]");
            continue;
        }
        if in_events && let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, "Format:") {
            let cols: Vec<String> = rest.split(',').map(|c| c.trim().to_ascii_lowercase()).collect();
            if !cols.is_empty() {
                format_cols = cols;
            }
            continue;
        }
        if let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, "Dialogue:") {
            let field_count = format_cols.len();
            if field_count == 0 {
                continue;
            }
            let parts: Vec<&str> = rest.trim_start().splitn(field_count, ',').collect();
            if parts.len() < field_count {
                return Err(MpvError::Subtitle(format!(
                    "malformed ASS Dialogue line: expected {field_count} fields, got {}",
                    parts.len()
                )));
            }

            let mut start_str = None;
            let mut end_str = None;
            let mut style = None;
            let mut actor = None;
            let mut raw_text = "";

            for (col, val) in format_cols.iter().zip(parts.iter()) {
                match col.as_str() {
                    "start" => start_str = Some(val.trim()),
                    "end" => end_str = Some(val.trim()),
                    "style" => {
                        let s = val.trim();
                        if !s.is_empty() {
                            style = Some(s.to_owned());
                        }
                    },
                    "name" | "actor" => {
                        let a = val.trim();
                        if !a.is_empty() {
                            actor = Some(a.to_owned());
                        }
                    },
                    "text" => raw_text = *val,
                    _ => {},
                }
            }

            let start_ms = parse_ass_timestamp(
                start_str.ok_or_else(|| MpvError::Subtitle("ASS Dialogue missing Start field".to_owned()))?,
            )?;
            let end_ms = parse_ass_timestamp(
                end_str.ok_or_else(|| MpvError::Subtitle("ASS Dialogue missing End field".to_owned()))?,
            )?;
            let plain_text = strip_ass_tags(raw_text);
            let index = u32::try_from(cues.len() + 1).unwrap_or(u32::MAX);

            cues.push(SubtitleCue {
                index,
                start_ms,
                end_ms,
                text: raw_text.to_owned(),
                plain_text,
                style,
                actor,
            });
        }
    }

    if cues.is_empty() && !has_ass_section {
        return Err(MpvError::Subtitle(
            "no valid ASS/SSA sections or Dialogue lines found".to_owned(),
        ));
    }

    Ok(cues)
}

fn rewrite_shifted_content(
    content: &str,
    format: SubtitleFormat,
    cues: &[SubtitleCue],
    offset_ms: i64,
    scale: f64,
) -> Result<String> {
    match format {
        SubtitleFormat::Srt => rewrite_shifted_arrow_format(content, cues, ',', false, offset_ms, scale),
        SubtitleFormat::Vtt => rewrite_shifted_arrow_format(content, cues, '.', true, offset_ms, scale),
        SubtitleFormat::Ass => Ok(rewrite_shifted_ass(content, cues)),
    }
}

fn rewrite_shifted_arrow_format(
    content: &str,
    cues: &[SubtitleCue],
    frac_sep: char,
    is_vtt: bool,
    offset_ms: i64,
    scale: f64,
) -> Result<String> {
    let normalized = strip_bom(content).replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;
    let mut cue_idx = 0;

    if is_vtt {
        while i < lines.len() && lines[i].trim().is_empty() {
            out_lines.push(lines[i].to_owned());
            i += 1;
        }
        if i < lines.len() {
            out_lines.push(lines[i].to_owned());
            i += 1;
        }
        while i < lines.len() && !lines[i].trim().is_empty() {
            out_lines.push(lines[i].to_owned());
            i += 1;
        }
    }

    while i < lines.len() {
        while i < lines.len() && lines[i].trim().is_empty() {
            out_lines.push(lines[i].to_owned());
            i += 1;
        }
        if i >= lines.len() {
            break;
        }

        if is_vtt && is_vtt_metadata_block(lines[i]) {
            while i < lines.len() && !lines[i].trim().is_empty() {
                out_lines.push(lines[i].to_owned());
                i += 1;
            }
            continue;
        }

        let timing_line = if lines[i].contains("-->") {
            let line = lines[i];
            i += 1;
            line
        } else if i + 1 < lines.len() && lines[i + 1].contains("-->") {
            out_lines.push(lines[i].to_owned());
            i += 1;
            let line = lines[i];
            i += 1;
            line
        } else {
            out_lines.push(lines[i].to_owned());
            i += 1;
            continue;
        };

        let active_cue = cues.get(cue_idx);
        if let Some(cue) = active_cue {
            out_lines.push(rewrite_arrow_timing_line(timing_line, cue.start_ms, cue.end_ms, frac_sep));
            cue_idx += 1;
        } else {
            out_lines.push(timing_line.to_owned());
        }

        let mut prev_inline_ts = active_cue.map_or(0, |c| c.start_ms);
        while i < lines.len() && !lines[i].trim().is_empty() {
            if is_vtt && let Some(cue) = active_cue {
                out_lines.push(shift_vtt_inline_timestamps(
                    lines[i],
                    &mut prev_inline_ts,
                    cue.end_ms,
                    offset_ms,
                    scale,
                )?);
            } else {
                out_lines.push(lines[i].to_owned());
            }
            i += 1;
        }
    }

    Ok(out_lines.join("\n"))
}

fn shift_vtt_inline_timestamps(
    line: &str,
    prev_ts: &mut u64,
    cue_end_ms: u64,
    offset_ms: i64,
    scale: f64,
) -> Result<String> {
    if !line.contains('<') {
        return Ok(line.to_owned());
    }
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('>') else {
            out.push_str(&rest[open..]);
            return Ok(out);
        };
        let inner = &after_open[..close];
        if inner.bytes().next().is_some_and(|b| b.is_ascii_digit())
            && inner.contains(':')
            && let Ok(raw_ms) = parse_srt_vtt_timestamp(inner)
        {
            let shifted_ms = apply_shift(raw_ms, offset_ms, scale)?;
            if shifted_ms > *prev_ts && shifted_ms < cue_end_ms {
                let _ = write!(out, "<{}>", format_ms_hms(shifted_ms, '.'));
                *prev_ts = shifted_ms;
            }
        } else {
            out.push('<');
            out.push_str(inner);
            out.push('>');
        }
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn rewrite_arrow_timing_line(line: &str, start_ms: u64, end_ms: u64, frac_sep: char) -> String {
    let Some((_, right)) = line.split_once("-->") else {
        return line.to_owned();
    };
    let right_trimmed = right.trim_start();
    let end_token_len = right_trimmed
        .find(char::is_whitespace)
        .unwrap_or(right_trimmed.len());
    let trailing_settings = &right_trimmed[end_token_len..];
    format!(
        "{} --> {}{trailing_settings}",
        format_ms_hms(start_ms, frac_sep),
        format_ms_hms(end_ms, frac_sep),
    )
}

fn rewrite_shifted_ass(content: &str, cues: &[SubtitleCue]) -> String {
    let normalized = strip_bom(content).replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len());
    let mut in_events = false;
    let mut format_cols = default_ass_format_cols();
    let mut cue_idx = 0;

    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with(';') {
            out_lines.push(line.to_owned());
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_events = trimmed.eq_ignore_ascii_case("[events]");
            out_lines.push(line.to_owned());
            continue;
        }
        if in_events && let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, "Format:") {
            let cols: Vec<String> = rest.split(',').map(|c| c.trim().to_ascii_lowercase()).collect();
            if !cols.is_empty() {
                format_cols = cols;
            }
            out_lines.push(line.to_owned());
            continue;
        }
        if let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, "Dialogue:")
            && let Some(cue) = cues.get(cue_idx)
        {
            let leading_ws_len = line.len() - line.trim_start().len();
            let prefix_len = leading_ws_len + "Dialogue:".len();
            let rest_ws_len = rest.len() - rest.trim_start().len();
            let header = &line[..prefix_len];
            let sep_ws = &rest[..rest_ws_len];
            let field_count = format_cols.len();
            let mut parts: Vec<String> = rest
                .trim_start()
                .splitn(field_count, ',')
                .map(str::to_owned)
                .collect();

            for (col, slot) in format_cols.iter().zip(parts.iter_mut()) {
                match col.as_str() {
                    "start" => *slot = format_ms_ass(cue.start_ms),
                    "end" => *slot = format_ms_ass(cue.end_ms),
                    _ => {},
                }
            }
            out_lines.push(format!("{header}{sep_ws}{}", parts.join(",")));
            cue_idx += 1;
            continue;
        }
        out_lines.push(line.to_owned());
    }

    out_lines.join("\n")
}

fn strip_prefix_ignore_ascii_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    let head = input.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &input[prefix.len()..])
}

fn parse_arrow_timing(line: &str) -> Result<(u64, u64)> {
    let (left, right) = line
        .split_once("-->")
        .ok_or_else(|| MpvError::Subtitle(format!("missing `-->` separator in `{line}`")))?;
    let start_token = left.trim();
    let end_token = right.split_whitespace().next().unwrap_or("");
    let start_ms = parse_srt_vtt_timestamp(start_token)?;
    let end_ms = parse_srt_vtt_timestamp(end_token)?;
    Ok((start_ms, end_ms))
}

fn parse_srt_vtt_timestamp(raw: &str) -> Result<u64> {
    let trimmed = raw.trim();
    let (hms, frac) = match trimmed.split_once([',', '.']) {
        Some((l, r)) => (l, Some(r)),
        None => (trimmed, None),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    let (hours, minutes, seconds) = match parts.as_slice() {
        [h, m, s] => (parse_u64(h, raw)?, parse_u64(m, raw)?, parse_u64(s, raw)?),
        [m, s] => (0, parse_u64(m, raw)?, parse_u64(s, raw)?),
        _ => {
            return Err(MpvError::Subtitle(format!("invalid subtitle timestamp `{raw}`")));
        },
    };
    let millis = match frac {
        Some(f) => parse_fraction_millis(f, raw)?,
        None => 0,
    };
    compose_timestamp_ms(hours, minutes, seconds, millis, raw)
}

fn parse_ass_timestamp(raw: &str) -> Result<u64> {
    let trimmed = raw.trim();
    let (hms, frac) = match trimmed.split_once('.') {
        Some((l, r)) => (l, Some(r)),
        None => (trimmed, None),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    let [h, m, s] = parts.as_slice() else {
        return Err(MpvError::Subtitle(format!("invalid ASS timestamp `{raw}`")));
    };
    let hours = parse_u64(h, raw)?;
    let minutes = parse_u64(m, raw)?;
    let seconds = parse_u64(s, raw)?;
    let millis = match frac {
        Some(f) => parse_fraction_millis(f, raw)?,
        None => 0,
    };
    compose_timestamp_ms(hours, minutes, seconds, millis, raw)
}

fn compose_timestamp_ms(hours: u64, minutes: u64, seconds: u64, millis: u64, raw: &str) -> Result<u64> {
    let h_ms = hours
        .checked_mul(3_600_000)
        .ok_or_else(|| MpvError::Subtitle(format!("subtitle timestamp overflow in `{raw}`")))?;
    let m_ms = minutes
        .checked_mul(60_000)
        .ok_or_else(|| MpvError::Subtitle(format!("subtitle timestamp overflow in `{raw}`")))?;
    let s_ms = seconds
        .checked_mul(1_000)
        .ok_or_else(|| MpvError::Subtitle(format!("subtitle timestamp overflow in `{raw}`")))?;

    h_ms.checked_add(m_ms)
        .and_then(|v| v.checked_add(s_ms))
        .and_then(|v| v.checked_add(millis))
        .ok_or_else(|| MpvError::Subtitle(format!("subtitle timestamp overflow in `{raw}`")))
}

fn parse_u64(part: &str, full: &str) -> Result<u64> {
    let trimmed = part.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(MpvError::Subtitle(format!("invalid numeric component in timestamp `{full}`")));
    }
    trimmed
        .parse::<u64>()
        .map_err(|_| MpvError::Subtitle(format!("invalid numeric component in timestamp `{full}`")))
}

fn parse_fraction_millis(frac: &str, full: &str) -> Result<u64> {
    if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(MpvError::Subtitle(format!(
            "invalid fractional component in timestamp `{full}`"
        )));
    }
    match frac.len() {
        1 => Ok(parse_u64(frac, full)? * 100),
        2 => Ok(parse_u64(frac, full)? * 10),
        3 => parse_u64(frac, full),
        _ => parse_u64(&frac[..3], full),
    }
}

fn extract_vtt_voice(raw: &str) -> Option<String> {
    let start = raw.find("<v ")?;
    let rest = &raw[start + 3..];
    let end = rest.find('>')?;
    let voice = rest[..end].trim();
    if voice.is_empty() {
        None
    } else {
        Some(voice.to_owned())
    }
}

fn strip_inline_markup(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => {
                for next in chars.by_ref() {
                    if next == '>' {
                        break;
                    }
                }
            },
            '{' if chars.peek() == Some(&'\\') => {
                for next in chars.by_ref() {
                    if next == '}' {
                        break;
                    }
                }
            },
            other => out.push(other),
        }
    }
    decode_basic_entities(&out)
}

fn strip_ass_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                for next in chars.by_ref() {
                    if next == '}' {
                        break;
                    }
                }
            },
            '\\' => match chars.peek().copied() {
                Some('N' | 'n') => {
                    let _ = chars.next();
                    out.push('\n');
                },
                Some('h') => {
                    let _ = chars.next();
                    out.push(' ');
                },
                _ => out.push('\\'),
            },
            other => out.push(other),
        }
    }
    out
}

fn decode_basic_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp_idx) = rest.find('&') {
        out.push_str(&rest[..amp_idx]);
        let tail = &rest[amp_idx..];
        if let Some(after) = tail.strip_prefix("&amp;") {
            out.push('&');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&lt;") {
            out.push('<');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&gt;") {
            out.push('>');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&nbsp;") {
            out.push(' ');
            rest = after;
        } else if let Some(after) = tail.strip_prefix("&quot;") {
            out.push('"');
            rest = after;
        } else {
            out.push('&');
            rest = &tail[1..];
        }
    }
    out.push_str(rest);
    out
}

fn escape_markup_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn encode_cue_block_text(plain_text: &str) -> String {
    let normalized = plain_text.replace("\r\n", "\n").replace('\r', "\n");
    let escaped = escape_markup_text(&normalized);
    if !escaped.contains('\n') {
        return escaped;
    }
    escaped
        .split('\n')
        .map(|line| if line.trim().is_empty() { "&nbsp;" } else { line })
        .collect::<Vec<_>>()
        .join("\n")
}

fn sanitize_vtt_actor(actor: &str) -> String {
    actor
        .chars()
        .map(|ch| match ch {
            '<' | '>' | '\r' | '\n' => ' ',
            other => other,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn sanitize_ass_field(field: &str) -> String {
    field
        .chars()
        .map(|ch| match ch {
            ',' => ';',
            '\r' | '\n' => ' ',
            other => other,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

fn format_srt(cues: &[SubtitleCue]) -> String {
    let mut out = String::new();
    for (idx, cue) in cues.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let _ = writeln!(out, "{}", idx + 1);
        let _ = writeln!(
            out,
            "{} --> {}",
            format_ms_hms(cue.start_ms, ','),
            format_ms_hms(cue.end_ms, ',')
        );
        out.push_str(&encode_cue_block_text(&cue.plain_text));
        out.push('\n');
    }
    out
}

fn format_vtt(cues: &[SubtitleCue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for (idx, cue) in cues.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let _ = writeln!(
            out,
            "{} --> {}",
            format_ms_hms(cue.start_ms, '.'),
            format_ms_hms(cue.end_ms, '.')
        );
        let escaped_text = encode_cue_block_text(&cue.plain_text);
        if let Some(actor) = cue.actor.as_deref() {
            let safe_actor = sanitize_vtt_actor(actor);
            if safe_actor.is_empty() {
                out.push_str(&escaped_text);
                out.push('\n');
            } else {
                let _ = writeln!(out, "<v {safe_actor}>{escaped_text}</v>");
            }
        } else {
            out.push_str(&escaped_text);
            out.push('\n');
        }
    }
    out
}

fn format_ass(cues: &[SubtitleCue]) -> String {
    let mut out = String::from(
        "[Script Info]\nScriptType: v4.00+\nWrapStyle: 0\nScaledBorderAndShadow: yes\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H64000000,0,0,0,0,100,100,0,0,1,2,1,2,10,10,10,1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
    );
    for cue in cues {
        let style = sanitize_ass_field(cue.style.as_deref().unwrap_or("Default"));
        let style = if style.is_empty() { "Default" } else { &style };
        let actor = sanitize_ass_field(cue.actor.as_deref().unwrap_or(""));
        let ass_text = cue
            .plain_text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\n', "\\N");
        let _ = writeln!(
            out,
            "Dialogue: 0,{},{},{},{},0,0,0,,{}",
            format_ms_ass(cue.start_ms),
            format_ms_ass(cue.end_ms),
            style,
            actor,
            ass_text
        );
    }
    out
}

fn format_ms_hms(ms: u64, frac_sep: char) -> String {
    let hours = ms / 3_600_000;
    let minutes = (ms % 3_600_000) / 60_000;
    let seconds = (ms % 60_000) / 1_000;
    let millis = ms % 1_000;
    format!("{hours:02}:{minutes:02}:{seconds:02}{frac_sep}{millis:03}")
}

fn format_ms_ass(ms: u64) -> String {
    let total_cs = (ms / 10).saturating_add(u64::from(ms % 10 >= 5));
    let hours = total_cs / 360_000;
    let minutes = (total_cs % 360_000) / 6_000;
    let seconds = (total_cs % 6_000) / 100;
    let centis = total_cs % 100;
    format!("{hours}:{minutes:02}:{seconds:02}.{centis:02}")
}
