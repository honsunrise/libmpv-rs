//! Headless NSH E2E test verifying the example application under `examples/media-studio/`.

#![cfg(all(
    feature = "nsh",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]

use std::path::{Path, PathBuf};

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::{Accessor, ItemKey, TagExt};
use lofty::tag::{Tag, TagType};
use nsh_testing::{TestRun, TestStatus, compiler, run_file};

fn example_src_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples").join(name)
}

fn copy_example_sources(example_name: &str, dest_dir: &Path) {
    let src_dir = example_src_dir(example_name);
    std::fs::create_dir_all(dest_dir).expect("create staged example dir");
    for entry in std::fs::read_dir(&src_dir)
        .unwrap_or_else(|err| panic!("read example dir '{}': {err}", src_dir.display()))
    {
        let entry = entry.expect("read dir entry");
        let path = entry.path();
        if path.is_file() {
            let dst = dest_dir.join(entry.file_name());
            std::fs::copy(&path, &dst)
                .unwrap_or_else(|err| panic!("copy '{}' -> '{}': {err}", path.display(), dst.display()));
        }
    }
}

/// Stages a real tagged MP3 fixture with embedded PNG cover art into the example directory so
/// `examples/media-studio/App.tsx` exercises live `lofty` metadata and cover art inspection.
fn stage_real_audio_fixture(dest_dir: &Path) {
    let mp3_path = dest_dir.join("sample.mp3");
    let png = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00,
        0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, 0x00,
        0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01,
        0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60,
        0x82,
    ];

    let mut mp3_bytes = Vec::with_capacity(417 * 16);
    for _ in 0..16 {
        let mut frame = vec![0u8; 417];
        frame[0] = 0xFF;
        frame[1] = 0xFB;
        frame[2] = 0x90;
        frame[3] = 0x00;
        mp3_bytes.extend_from_slice(&frame);
    }
    std::fs::write(&mp3_path, &mp3_bytes).expect("write staged mp3");

    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title("Aurora Over Tokyo".to_owned());
    tag.set_artist("LibMpv Studio".to_owned());
    tag.set_album("Headless Media Suite".to_owned());
    tag.insert_text(ItemKey::RecordingDate, "2026".to_owned());
    tag.set_track(1);
    tag.set_track_total(8);
    tag.set_genre("Ambient".to_owned());
    tag.push_picture(
        Picture::unchecked(png)
            .pic_type(PictureType::CoverFront)
            .mime_type(MimeType::Png)
            .description("Studio Cover")
            .build(),
    );
    tag.save_to_path(&mp3_path, WriteOptions::default())
        .expect("write ID3v2 tag to staged mp3");
}

fn run_staged_example(staged_dir: &Path, work_dir: PathBuf) {
    let ui_sets = vec![nsh_mpv::registry()];
    let run = TestRun {
        ui_sets: ui_sets.clone(),
        compile: compiler(ui_sets),
        work_dir,
        filters: Vec::new(),
        only_tests: None,
        bail: None,
        retry: 0,
        trace: None,
        host: None,
        target: None,
        page_host: None,
    };
    let results = run_file(&run, &staged_dir.join("App.test.tsx"), &mut |_| {})
        .unwrap_or_else(|err| panic!("run example test in '{}': {err:?}", staged_dir.display()));
    assert!(!results.is_empty(), "expected at least one test in '{}'", staged_dir.display());
    let failures: Vec<_> = results
        .iter()
        .filter(|r| r.status != TestStatus::Passed || r.failure.is_some())
        .collect();
    assert!(
        failures.is_empty(),
        "example '{}' test(s) failed:\n{failures:#?}",
        staged_dir.display()
    );
}

#[test]
fn example_media_studio_runs_headless_end_to_end() {
    let tmp = tempfile::tempdir().expect("create tempdir");
    let app_dir = tmp.path().join("media-studio");
    let work_dir = tmp.path().join("work");
    copy_example_sources("media-studio", &app_dir);
    stage_real_audio_fixture(&app_dir);

    run_staged_example(&app_dir, work_dir);
}
