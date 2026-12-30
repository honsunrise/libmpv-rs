//! Integration tests for the `nsh-mpv` Native Shell module wrapper (zero mocks).
//!
//! Verifies capability sandboxing (`capabilities.application`, `capabilities.fs.read`,
//! `capabilities.fs.write`, `capabilities.network`, traversal and symlink escape blocking),
//! pure-Rust subtitle operations without OS capabilities, real `lofty` metadata/cover inspection
//! through `Mpv`, and generated TypeScript declarations.

use nsh_mpv::{SubtitleFormat, convert_subtitles, parse_subtitles};

#[test]
fn reexported_libmpv_rs_subtitle_engine_works_standalone() {
    let srt = "1\n00:00:00,500 --> 00:00:02,000\nStandalone check\n";
    let doc = parse_subtitles(srt, None).expect("parse srt");
    assert_eq!(doc.format, SubtitleFormat::Srt);
    assert_eq!(doc.cue_count, 1);
    let vtt = convert_subtitles(srt, SubtitleFormat::Vtt, None).expect("convert to vtt");
    assert!(vtt.starts_with("WEBVTT"));
    assert!(vtt.contains("00:00:00.500 --> 00:00:02.000"));
}

#[cfg(feature = "nsh")]
mod nsh_sandbox_tests {
    use std::path::Path;
    use std::sync::Arc;

    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::prelude::{Accessor, TagExt};
    use lofty::tag::{Tag, TagType};
    use nsh_core::access::{
        Access, Capabilities, FileGrants, HostPattern, NetworkGrants, SocketGrant, TrustedPaths,
    };
    use nsh_core::element::{Quotas, System, codes, declarations};
    use nsh_mpv::{
        KeyValueOption, Mpv, MpvCreateOptions, NshMpvPlayer, SubtitleFormat, authorize_application_access,
        authorize_fs_path, authorize_media_url, authorize_property_write, authorize_raw_command,
    };

    fn make_restricted_system(
        root: &Path,
        application: bool,
        read: Vec<&str>,
        write: Vec<&str>,
        hosts: Vec<&str>,
        sockets: Vec<&str>,
    ) -> System {
        let mut declared = Capabilities::default();
        declared.application = application;
        declared.fs = FileGrants::default();
        declared.fs.read = read.into_iter().map(str::to_owned).collect();
        declared.fs.write = write.into_iter().map(str::to_owned).collect();
        declared.network = NetworkGrants::default();
        declared.network.hosts = hosts
            .into_iter()
            .map(|h| HostPattern::new(h).expect("valid host pattern"))
            .collect();
        declared.network.sockets = sockets
            .into_iter()
            .map(|s| SocketGrant::new(s).expect("valid socket grant"))
            .collect();

        let mut paths = TrustedPaths::default();
        paths.plugin_dir = Some(root.to_path_buf());
        paths.home_dir = Some(root.to_path_buf());
        paths.cache_dir = Some(root.join("cache"));

        System::new(
            Arc::new(Access {
                declared,
                granted: None,
            }),
            Some(root.join("data")),
            paths,
            Quotas::default(),
        )
    }

    fn write_sample_tagged_mp3(path: &Path) -> Vec<u8> {
        let png = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
            0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
            0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
            0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let mut mp3 = Vec::with_capacity(417 * 8);
        for _ in 0..8 {
            let mut frame = vec![0u8; 417];
            frame[0] = 0xFF;
            frame[1] = 0xFB;
            frame[2] = 0x90;
            frame[3] = 0x00;
            mp3.extend_from_slice(&frame);
        }
        std::fs::write(path, &mp3).expect("write mp3 frames");

        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title("Sandboxed Track".to_owned());
        tag.set_artist("NSH Audio".to_owned());
        tag.push_picture(
            Picture::unchecked(png.clone())
                .pic_type(PictureType::CoverFront)
                .mime_type(MimeType::Png)
                .build(),
        );
        tag.save_to_path(path, WriteOptions::default())
            .expect("save ID3v2 tag");
        png
    }

    #[test]
    fn subtitle_operations_require_no_os_capabilities() {
        let srt = "1\n00:00:01,000 --> 00:00:03,000\nZero-capability subtitles\n";
        let doc = Mpv::parse_subtitles(srt.to_owned(), None).expect("parse");
        assert_eq!(doc.cue_count, 1);

        let ass = Mpv::convert_subtitles(srt.to_owned(), SubtitleFormat::Ass, None).expect("convert");
        assert!(ass.contains("Dialogue:"));

        let shifted = Mpv::shift_subtitles(srt.to_owned(), 250, Some(1.0), None).expect("shift");
        assert_eq!(shifted.document.cues[0].start_ms, 1_250);

        let active = Mpv::active_cues_at(srt.to_owned(), 1_500, None).expect("active");
        assert_eq!(active.len(), 1);

        let hits = Mpv::search_subtitles(srt.to_owned(), "zero-capability".to_owned(), None).expect("search");
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn application_capability_guards_probe_and_player_creation() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let denied = make_restricted_system(tmp.path(), false, vec![], vec![], vec![], vec![]);

        let err = authorize_application_access(&denied, "probeLibmpv").expect_err("must deny");
        assert_eq!(err.code(), "ERR_ACCESS_DENIED");
        let probe_err = Mpv::probe_libmpv(None, denied.clone()).expect_err("probe denied");
        assert_eq!(probe_err.code(), Some(codes::ACCESS_DENIED));
        let create_err = match NshMpvPlayer::create(None, denied) {
            Ok(_) => panic!("create must be denied"),
            Err(err) => err,
        };
        assert_eq!(create_err.code(), Some(codes::ACCESS_DENIED));

        let allowed = make_restricted_system(tmp.path(), true, vec![], vec![], vec![], vec![]);

        // Restricted mode blocks custom libraryPath (prevents arbitrary dlopen native code execution)
        let custom_probe_err =
            Mpv::probe_libmpv(Some("/nonexistent/libmpv.so.99".to_owned()), allowed.clone())
                .expect_err("custom libraryPath must be denied in restricted mode");
        assert_eq!(custom_probe_err.code(), Some(codes::ACCESS_DENIED));

        // Restricted mode permits host-configured system probe (custom_path = None)
        let _sys_probe = Mpv::probe_libmpv(None, allowed.clone()).expect("system probe allowed");

        let custom_create_err = match NshMpvPlayer::create(
            Some(MpvCreateOptions {
                library_path: Some("/nonexistent/libmpv.so.99".to_owned()),
                ..MpvCreateOptions::default()
            }),
            allowed.clone(),
        ) {
            Ok(_) => panic!("custom libraryPath must be denied in restricted mode"),
            Err(err) => err,
        };
        assert_eq!(custom_create_err.code(), Some(codes::ACCESS_DENIED));

        // Restricted mode blocks dangerous extraOptions and file-writing vo/ao drivers
        let evil_opt_err = match NshMpvPlayer::create(
            Some(MpvCreateOptions {
                extra_options: Some(vec![KeyValueOption {
                    key: "script".to_owned(),
                    value: "/tmp/evil.lua".to_owned(),
                }]),
                ..MpvCreateOptions::default()
            }),
            allowed.clone(),
        ) {
            Ok(_) => panic!("dangerous extra option must be denied"),
            Err(err) => err,
        };
        assert_eq!(evil_opt_err.code(), Some(codes::ACCESS_DENIED));

        let evil_vo_err = match NshMpvPlayer::create(
            Some(MpvCreateOptions {
                vo: Some("image".to_owned()),
                ..MpvCreateOptions::default()
            }),
            allowed.clone(),
        ) {
            Ok(_) => panic!("file-writing vo=image must be denied"),
            Err(err) => err,
        };
        assert_eq!(evil_vo_err.code(), Some(codes::ACCESS_DENIED));

        let evil_ao_err = match NshMpvPlayer::create(
            Some(MpvCreateOptions {
                ao: Some("pcm".to_owned()),
                ..MpvCreateOptions::default()
            }),
            allowed.clone(),
        ) {
            Ok(_) => panic!("file-writing ao=pcm must be denied"),
            Err(err) => err,
        };
        assert_eq!(evil_ao_err.code(), Some(codes::ACCESS_DENIED));

        // Restricted mode blocks raw command() and non-allowlisted setPropertyString(), while allowing safe playback properties
        assert_eq!(
            authorize_raw_command(&allowed, &["run".to_owned(), "/bin/sh".to_owned()])
                .expect_err("raw command must be denied in restricted mode")
                .code(),
            "ERR_ACCESS_DENIED"
        );
        assert_eq!(
            authorize_property_write(&allowed, "glsl-shaders")
                .expect_err("glsl-shaders must be denied via raw setPropertyString")
                .code(),
            "ERR_ACCESS_DENIED"
        );
        assert_eq!(
            authorize_property_write(&allowed, "log-file")
                .expect_err("log-file must be denied via raw setPropertyString")
                .code(),
            "ERR_ACCESS_DENIED"
        );
        assert!(authorize_property_write(&allowed, "volume").is_ok());
        assert!(authorize_property_write(&allowed, "speed").is_ok());

        // Unrestricted host sessions may supply explicit custom libraryPath and raw commands/properties
        let unrestricted = System::new(
            Arc::new(Access::all()),
            Some(tmp.path().join("data")),
            TrustedPaths::default(),
            Quotas::default(),
        );
        assert!(authorize_raw_command(&unrestricted, &["cycle".to_owned(), "pause".to_owned()]).is_ok());
        assert!(authorize_property_write(&unrestricted, "log-file").is_ok());

        let probe = Mpv::probe_libmpv(Some("/nonexistent/libmpv.so.99".to_owned()), unrestricted.clone())
            .expect("probe allowed in unrestricted mode");
        assert!(!probe.available);

        let create_missing = match NshMpvPlayer::create(
            Some(MpvCreateOptions {
                library_path: Some("/nonexistent/libmpv.so.99".to_owned()),
                ..MpvCreateOptions::default()
            }),
            unrestricted,
        ) {
            Ok(_) => panic!("missing library path must return error"),
            Err(err) => err,
        };
        assert_eq!(create_missing.code(), Some("ERR_LIBMPV_NOT_FOUND"));
    }

    #[test]
    fn fs_capabilities_guard_metadata_cover_art_traversal_and_symlinks() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data_dir = tmp.path().join("data");
        let readonly_dir = tmp.path().join("readonly");
        let outside_dir = tmp.path().join("outside");
        std::fs::create_dir_all(&data_dir).expect("create data");
        std::fs::create_dir_all(&readonly_dir).expect("create readonly");
        std::fs::create_dir_all(&outside_dir).expect("create outside");

        let mp3_path = readonly_dir.join("track.mp3");
        let expected_png = write_sample_tagged_mp3(&mp3_path);

        let no_fs = make_restricted_system(tmp.path(), false, vec![], vec![], vec![], vec![]);
        let denied_err = Mpv::inspect_media_metadata("${homeDir}/readonly/track.mp3".to_owned(), no_fs)
            .expect_err("must deny without fs.read");
        assert_eq!(denied_err.code(), Some(codes::ACCESS_DENIED));

        let sys_ro_and_data_rw = make_restricted_system(
            tmp.path(),
            false,
            vec!["${homeDir}/readonly", "${dataDir}"],
            vec!["${dataDir}"],
            vec![],
            vec![],
        );

        let meta = Mpv::inspect_media_metadata(
            "${homeDir}/readonly/track.mp3".to_owned(),
            sys_ro_and_data_rw.clone(),
        )
        .expect("inspect granted file");
        assert_eq!(meta.title.as_deref(), Some("Sandboxed Track"));
        assert_eq!(meta.pictures.len(), 1);

        let cover = Mpv::extract_cover_art(
            "${homeDir}/readonly/track.mp3".to_owned(),
            Some(0),
            sys_ro_and_data_rw.clone(),
        )
        .expect("extract granted cover");
        assert_eq!(cover.byte_length, expected_png.len() as u64);

        // Writing cover art to read-only directory must be denied
        let write_ro_err = Mpv::save_cover_art(
            "${homeDir}/readonly/track.mp3".to_owned(),
            "${homeDir}/readonly/cover.png".to_owned(),
            None,
            sys_ro_and_data_rw.clone(),
        )
        .expect_err("write to read-only root must fail");
        assert_eq!(write_ro_err.code(), Some(codes::ACCESS_DENIED));

        // Writing cover art into granted writable ${dataDir} succeeds
        let saved = Mpv::save_cover_art(
            "${homeDir}/readonly/track.mp3".to_owned(),
            "${dataDir}/cover.png".to_owned(),
            None,
            sys_ro_and_data_rw.clone(),
        )
        .expect("save cover to dataDir");
        assert_eq!(saved.byte_length, expected_png.len() as u64);
        assert_eq!(std::fs::read(data_dir.join("cover.png")).expect("read saved"), expected_png);

        // Path traversal escape must be denied
        assert!(authorize_fs_path(&sys_ro_and_data_rw, "${dataDir}/../outside/a.mp3", false).is_err());
        assert!(authorize_fs_path(&sys_ro_and_data_rw, "../outside/a.mp3", false).is_err());

        // Symlink escape inside granted root must be denied
        #[cfg(unix)]
        {
            let outside_mp3 = outside_dir.join("secret.mp3");
            let _ = write_sample_tagged_mp3(&outside_mp3);
            let link = data_dir.join("escape-link.mp3");
            std::os::unix::fs::symlink(&outside_mp3, &link).expect("create symlink");
            assert!(
                authorize_fs_path(&sys_ro_and_data_rw, "${dataDir}/escape-link.mp3", false).is_err(),
                "symlink pointing outside granted root must be denied"
            );
        }
    }

    #[test]
    fn network_capability_guards_media_urls_and_rejects_file_scheme() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let sys = make_restricted_system(
            tmp.path(),
            false,
            vec![],
            vec![],
            vec!["streams.example.com"],
            vec!["127.0.0.1:8554"],
        );

        assert!(authorize_media_url(&sys, "https://streams.example.com/live/master.m3u8").is_ok());
        assert!(authorize_media_url(&sys, "rtsp://127.0.0.1:8554/camera").is_ok());

        let denied = authorize_media_url(&sys, "https://blocked.example.org/video.mp4")
            .expect_err("ungranted host must be denied");
        assert_eq!(denied.code(), "ERR_ACCESS_DENIED");

        let file_err = authorize_media_url(&sys, "file:///etc/passwd")
            .expect_err("file:// scheme must be rejected by loadUrl");
        assert_eq!(file_err.code(), "EINVAL");
    }

    #[test]
    fn typescript_declarations_export_mpv_api() {
        let ui_set = nsh_mpv::registry();
        let dts = declarations(&ui_set, &[]);
        for symbol in [
            "Mpv",
            "MpvPlayer",
            "probeLibmpv",
            "inspectMediaMetadata",
            "extractCoverArt",
            "saveCoverArt",
            "parseSubtitles",
            "convertSubtitles",
            "shiftSubtitles",
            "activeCuesAt",
            "searchSubtitles",
            "loadFile",
            "loadUrl",
            "frameStep",
            "frameBackStep",
            "listTracks",
            "selectAudioTrack",
            "selectSubtitleTrack",
            "addSubtitleFile",
            "listChapters",
            "seekChapter",
            "setGlslShaders",
            "clearGlslShaders",
            "takeScreenshot",
            "MediaMetadata",
            "SubtitleDocument",
            "PlayerState",
        ] {
            assert!(dts.contains(symbol), "generated declarations must export `{symbol}`:\n{dts}");
        }
    }
}
