//! Pure-Rust audio container metadata and embedded cover art inspector backed by [`lofty`].

#![forbid(unsafe_code)]

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::picture::{MimeType, Picture};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag};

use crate::error::{MpvError, Result};
use crate::types::{CoverArtData, MediaMetadata, PictureInfo, SavedCoverArt, TagPair};

/// Inspects container properties, tags, and embedded picture metadata from a local media file.
///
/// Works 100% natively in pure Rust with zero `libmpv` dependency.
pub fn inspect_media_metadata(path: &Path) -> Result<MediaMetadata> {
    let tagged = read_tagged_file(path)?;
    let props = tagged.properties();
    let format = format_file_type(tagged.file_type());
    let duration_ms = u64::try_from(props.duration().as_millis()).unwrap_or(u64::MAX);

    let primary = tagged.primary_tag().or_else(|| tagged.first_tag());

    let (
        title,
        artist,
        album,
        album_artist,
        year,
        track_number,
        track_total,
        disc_number,
        genre,
        comment,
        custom_tags,
    ) = match primary {
        Some(tag) => extract_tag_fields(tag),
        None => (None, None, None, None, None, None, None, None, None, None, Vec::new()),
    };

    let pictures = collect_pictures(&tagged)
        .into_iter()
        .enumerate()
        .map(|(idx, pic)| PictureInfo {
            index: u32::try_from(idx).unwrap_or(u32::MAX),
            mime_type: picture_mime_type(pic),
            picture_type: format!("{:?}", pic.pic_type()),
            description: pic.description().map(str::to_owned),
            byte_length: u64::try_from(pic.data().len()).unwrap_or(u64::MAX),
        })
        .collect();

    Ok(MediaMetadata {
        format,
        duration_ms,
        audio_bitrate_kbps: props.audio_bitrate(),
        overall_bitrate_kbps: props.overall_bitrate(),
        sample_rate_hz: props.sample_rate(),
        channels: props.channels().map(u16::from),
        bit_depth: props.bit_depth().map(u16::from),
        title,
        artist,
        album,
        album_artist,
        year,
        track_number,
        track_total,
        disc_number,
        genre,
        comment,
        pictures,
        custom_tags,
    })
}

/// Extracts an embedded cover art picture from `path` as base64-encoded bytes.
pub fn extract_cover_art(path: &Path, picture_index: Option<u32>) -> Result<CoverArtData> {
    let (mime_type, bytes) = read_picture_bytes(path, picture_index)?;
    let byte_length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let base64 = BASE64_STANDARD.encode(&bytes);
    Ok(CoverArtData {
        mime_type,
        base64,
        byte_length,
    })
}

/// Extracts an embedded cover art picture from `path` and writes it to `output_path`.
pub fn save_cover_art(path: &Path, output_path: &Path, picture_index: Option<u32>) -> Result<SavedCoverArt> {
    let (mime_type, bytes) = read_picture_bytes(path, picture_index)?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(output_path, &bytes)?;
    Ok(SavedCoverArt {
        output_path: output_path.to_string_lossy().into_owned(),
        mime_type,
        byte_length: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
    })
}

fn read_tagged_file(path: &Path) -> Result<TaggedFile> {
    if !path.exists() {
        return Err(MpvError::NotFound(format!("media file not found: {}", path.display())));
    }
    let probe = Probe::open(path)?.guess_file_type()?;
    Ok(probe.read()?)
}

fn read_picture_bytes(path: &Path, picture_index: Option<u32>) -> Result<(String, Vec<u8>)> {
    let tagged = read_tagged_file(path)?;
    let pictures = collect_pictures(&tagged);
    let index = usize::try_from(picture_index.unwrap_or(0)).unwrap_or(usize::MAX);
    let pic = pictures.get(index).ok_or_else(|| {
        MpvError::NotFound(format!(
            "cover art picture index {index} not found in {} (available: {})",
            path.display(),
            pictures.len()
        ))
    })?;
    Ok((picture_mime_type(pic), pic.data().to_vec()))
}

fn collect_pictures(tagged: &TaggedFile) -> Vec<&Picture> {
    let mut out = Vec::new();
    let primary = tagged.primary_tag();
    if let Some(primary_tag) = primary {
        out.extend(primary_tag.pictures().iter());
    }
    for tag in tagged.tags() {
        if primary.is_some_and(|p| std::ptr::eq(p, tag)) {
            continue;
        }
        out.extend(tag.pictures().iter());
    }
    out
}

fn picture_mime_type(pic: &Picture) -> String {
    pic.mime_type()
        .map(MimeType::as_str)
        .unwrap_or("application/octet-stream")
        .to_owned()
}

type ExtractedTagTuple = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<u32>,
    Option<u32>,
    Option<u32>,
    Option<u32>,
    Option<String>,
    Option<String>,
    Vec<TagPair>,
);

fn extract_tag_fields(tag: &Tag) -> ExtractedTagTuple {
    let title = tag.title().map(|v| v.into_owned());
    let artist = tag.artist().map(|v| v.into_owned());
    let album = tag.album().map(|v| v.into_owned());
    let album_artist = tag.get_string(ItemKey::AlbumArtist).map(str::to_owned);
    let year = tag.date().map(|d| u32::from(d.year));
    let track_number = tag.track();
    let track_total = tag.track_total();
    let disc_number = tag.disk();
    let genre = tag.genre().map(|v| v.into_owned());
    let comment = tag.comment().map(|v| v.into_owned());

    let mut custom_tags = Vec::new();
    for item in tag.items() {
        let key = item.key();
        if is_standard_top_level_key(key) {
            continue;
        }
        let value = match item.value() {
            ItemValue::Text(text) | ItemValue::Locator(text) => text.clone(),
            ItemValue::Binary(_) => continue,
        };
        custom_tags.push(TagPair {
            key: format!("{key:?}"),
            value,
        });
    }

    (
        title,
        artist,
        album,
        album_artist,
        year,
        track_number,
        track_total,
        disc_number,
        genre,
        comment,
        custom_tags,
    )
}

fn is_standard_top_level_key(key: ItemKey) -> bool {
    matches!(
        key,
        ItemKey::TrackTitle
            | ItemKey::TrackArtist
            | ItemKey::AlbumTitle
            | ItemKey::AlbumArtist
            | ItemKey::Year
            | ItemKey::RecordingDate
            | ItemKey::TrackNumber
            | ItemKey::TrackTotal
            | ItemKey::DiscNumber
            | ItemKey::Genre
            | ItemKey::Comment
    )
}

fn format_file_type(ft: FileType) -> String {
    match ft {
        FileType::Aac => "AAC".to_owned(),
        FileType::Aiff => "AIFF".to_owned(),
        FileType::Ape => "APE".to_owned(),
        FileType::Flac => "FLAC".to_owned(),
        FileType::Mpeg => "MP3".to_owned(),
        FileType::Mp4 => "MP4".to_owned(),
        FileType::Mpc => "MPC".to_owned(),
        FileType::Opus => "OGG/Opus".to_owned(),
        FileType::Vorbis => "OGG/Vorbis".to_owned(),
        FileType::Speex => "OGG/Speex".to_owned(),
        FileType::Wav => "WAV".to_owned(),
        FileType::WavPack => "WavPack".to_owned(),
        other => format!("{other:?}"),
    }
}
