mod uri_and_seek_tests {
    use crate::video::ui::video_shell::playback::{is_remote_uri, seek_fraction};

    #[test]
    fn seek_fraction_none_without_known_duration() {
        assert_eq!(seek_fraction(5.0, 0.0), None);
        assert_eq!(seek_fraction(5.0, -1.0), None);
    }

    #[test]
    fn seek_fraction_maps_and_clamps() {
        assert_eq!(seek_fraction(0.0, 100.0), Some(0.0));
        assert_eq!(seek_fraction(50.0, 100.0), Some(0.5));
        assert_eq!(seek_fraction(100.0, 100.0), Some(1.0));
        // Position past the end clamps to 1.0; before start clamps to 0.0.
        assert_eq!(seek_fraction(150.0, 100.0), Some(1.0));
        assert_eq!(seek_fraction(-10.0, 100.0), Some(0.0));
    }

    #[test]
    fn remote_uri_detects_streaming_and_disc_schemes() {
        for uri in [
            "http://h/v.mp4",
            "https://h/v.mp4",
            "rtsp://h/s",
            "rtmp://h/s",
            "dvd://1",
            "bd://2",
            "  https://trimmed ",
        ] {
            assert!(is_remote_uri(uri), "{uri} should be remote");
        }
    }

    /// Recent files take only what `is_remote_uri` refuses, so a stream with a
    /// password in its URL never reaches them.
    #[test]
    fn streams_with_credentials_are_remote() {
        for uri in [
            "http://panel.example:8080/live/ana/s3cret/1.ts",
            "https://lists.example/get.php?username=ana&password=s3cret",
            "rtsp://ana:s3cret@camera.local/stream",
            "udp://@239.0.0.1:1234",
            "HTTP://PANEL/live/ana/s3cret/2.m3u8",
        ] {
            assert!(is_remote_uri(uri), "{uri} should be remote");
        }
    }

    #[test]
    fn remote_uri_rejects_local_paths() {
        for path in ["/home/u/v.mkv", "file:///v.mp4", "video.mp4", "ftp://h/x"] {
            assert!(!is_remote_uri(path), "{path} should be local");
        }
    }
}

mod resolve_open_files_tests {
    use crate::video::ui::video_shell::playback::resolve_open_files;
    #[cfg(not(miri))]
    use std::fs;
    #[cfg(not(miri))]
    use std::path::Path;

    #[cfg(not(miri))]
    fn touch(dir: &Path, name: &str) -> String {
        let path = dir.join(name);
        fs::write(&path, b"x").unwrap();
        path.to_string_lossy().into_owned()
    }

    fn resolve_by_name(paths: Vec<String>) -> Option<(Vec<String>, usize, Option<String>)> {
        resolve_open_files(paths, &("name".to_string(), false))
            .map(|list| (list.entries, list.start, list.folder))
    }

    #[test]
    fn empty_input_resolves_to_nothing() {
        assert_eq!(resolve_by_name(vec![]), None);
    }

    #[test]
    fn remote_uri_passes_through() {
        // Not a playlist, not local → the bare entry, no browse context.
        assert_eq!(
            resolve_by_name(vec!["rtsp://host/stream".to_string()]),
            Some((vec!["rtsp://host/stream".to_string()], 0, None))
        );
    }

    #[test]
    fn hls_stream_plays_directly() {
        for url in [
            "http://host/live/u/p/560.m3u8",
            "HTTPS://host/list.m3u",
            "udp://@239.0.0.1:1234",
        ] {
            assert_eq!(
                resolve_by_name(vec![url.to_string()]),
                Some((vec![url.to_string()], 0, None)),
                "{url}"
            );
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn opened_folder_plays_its_videos() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b.mkv", "a.mp4", "notes.txt"] {
            std::fs::write(dir.path().join(name), b"").unwrap();
        }
        let folder = dir.path().to_str().unwrap().to_string();
        let inside = |name: &str| format!("{folder}/{name}");
        assert_eq!(
            resolve_by_name(vec![folder.clone()]),
            Some((
                vec![inside("a.mp4"), inside("b.mkv")],
                0,
                Some(folder.clone())
            ))
        );
        assert_eq!(
            resolve_by_name(vec!["/x/first.mkv".into(), folder.clone()]),
            Some((
                vec!["/x/first.mkv".into(), inside("a.mp4"), inside("b.mkv")],
                0,
                None
            ))
        );
        let empty = dir.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        let sort = (String::new(), false);
        let nothing = resolve_open_files(vec![empty.to_str().unwrap().into()], &sort).unwrap();
        assert!(nothing.refusal().is_some());

        // Seasons and disc folders: mpv reads them itself.
        std::fs::create_dir(empty.join("Season 1")).unwrap();
        let empty = empty.to_str().unwrap().to_owned();
        for paths in [vec![empty.clone()], vec![empty.clone(), inside("a.mp4")]] {
            let list = resolve_open_files(paths, &sort).unwrap();
            assert_eq!(list.entries[0], empty);
        }
    }

    #[cfg(not(miri))]
    #[test]
    fn opened_file_plays_on_with_its_kind() {
        let dir = tempfile::tempdir().unwrap();
        let [film, song, other] =
            ["film.mkv", "film.mp3", "other.mkv"].map(|name| touch(dir.path(), name));
        let entries = |path: &String| resolve_by_name(vec![path.clone()]).unwrap().0;
        assert_eq!(entries(&other), [film, other.clone()]);
        assert_eq!(entries(&song), std::slice::from_ref(&song));
    }

    #[test]
    fn missing_file_is_named() {
        let sort = (String::new(), false);
        for name in ["gone.mkv", "gone.m3u"] {
            let gone = resolve_open_files(vec![format!("/x/{name}")], &sort).unwrap();
            assert!(gone.refusal().unwrap().contains(name));
        }
    }

    #[test]
    fn multiple_inputs_keep_media_order() {
        let out = resolve_by_name(vec![
            "/x/B.mp4".to_string(),
            "/x/a.mkv".to_string(),
            "/x/notes.txt".to_string(),
        ]);
        assert_eq!(
            out,
            Some((
                vec!["/x/B.mp4".to_string(), "/x/a.mkv".to_string()],
                0,
                None
            ))
        );
    }

    /// A stream has no media extension, and a list stands for what it names.
    #[cfg(not(miri))]
    #[test]
    fn streams_and_lists_among_several_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let first = touch(dir.path(), "a.mkv");
        let listed = touch(dir.path(), "b.mkv");
        let list = dir.path().join("list.m3u");
        fs::write(&list, format!("#EXTM3U\n{listed}\n")).unwrap();
        let stream = "http://host/live".to_string();
        let out = resolve_by_name(vec![
            first.clone(),
            stream.clone(),
            list.to_string_lossy().into_owned(),
            dir.path().join("gone.m3u").to_string_lossy().into_owned(),
        ]);
        assert_eq!(out, Some((vec![first, stream, listed], 0, None)));
    }

    #[test]
    fn multiple_non_media_inputs_resolve_to_nothing() {
        assert_eq!(
            resolve_by_name(vec!["/x/a.txt".to_string(), "/x/b.doc".to_string()]),
            None
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn local_file_queues_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "a.mp4");
        let opened = touch(dir.path(), "b.mp4");
        touch(dir.path(), "c.mp4");
        let (folder, pos, context) = resolve_by_name(vec![opened.clone()]).unwrap();
        assert_eq!(folder.len(), 3, "all siblings scanned: {folder:?}");
        // Position must index the opened file specifically (sorted a,b,c → 1).
        assert_eq!(pos, 1);
        assert_eq!(folder[pos], opened);
        assert_eq!(
            context.as_deref(),
            Some(dir.path().to_string_lossy().as_ref())
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn unlisted_file_plays_alone() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "a.mp4");
        // "Open With" offers every type the desktop entry claims; one whose
        // extension the scan lacks must not start the folder's first video.
        let opened = touch(dir.path(), "b.unknownvideo");
        let (entries, pos, context) = resolve_by_name(vec![opened.clone()]).unwrap();
        assert_eq!((entries, pos, context), (vec![opened], 0, None));
    }

    #[cfg(not(miri))]
    #[test]
    fn single_playlist_returns_its_entries_without_context() {
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "a.mp4");
        let b = touch(dir.path(), "b.mp4");
        let playlist = dir.path().join("list.m3u8");
        fs::write(&playlist, format!("#EXTM3U\n{a}\n{b}\n")).unwrap();
        let (entries, pos, context) =
            resolve_by_name(vec![playlist.to_string_lossy().into_owned()]).unwrap();
        assert_eq!(entries.len(), 2, "both playlist entries kept: {entries:?}");
        assert_eq!(pos, 0);
        assert_eq!(context, None);
    }

    #[cfg(not(miri))]
    #[test]
    fn single_empty_playlist_resolves_to_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let playlist = dir.path().join("empty.m3u8");
        fs::write(&playlist, "#EXTM3U\n").unwrap();
        assert_eq!(
            resolve_by_name(vec![playlist.to_string_lossy().into_owned()]),
            None
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn playlist_entries_load_as_its_list() {
        use big_media_engines::url::ListOrigin;
        use big_media_runtime::player::mpv_backend::TargetSource;
        let dir = tempfile::tempdir().unwrap();
        let a = touch(dir.path(), "a.mp4");
        let playlist = dir.path().join("list.m3u");
        fs::write(&playlist, format!("{a}\nav://lavfi:sine\n")).unwrap();
        let list = resolve_open_files(
            vec![playlist.to_string_lossy().into_owned()],
            &("name".to_string(), false),
        )
        .unwrap();
        assert_eq!(
            (list.entries, list.skipped, list.source),
            (vec![a], 1, TargetSource::List(ListOrigin::LocalFile))
        );
    }

    #[cfg(not(miri))]
    #[test]
    fn long_playlist_reports_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let playlist = dir.path().join("long.pls");
        let mut lines = String::new();
        for index in 1..=100_001 {
            lines.push_str(&format!("File{index}=http://a/{index}\n"));
        }
        fs::write(&playlist, lines).unwrap();
        let list = resolve_open_files(
            vec![playlist.to_string_lossy().into_owned()],
            &("name".to_string(), false),
        )
        .unwrap();
        assert_eq!((list.entries.len(), list.truncated), (100_000, true));
    }
}

mod dispatch_logic_tests {
    use crate::video::ui::video_shell::playback::{
        is_same_playlist, playlist_index_of, seek_target_secs,
    };

    #[test]
    fn seek_target_none_until_duration_known() {
        assert_eq!(seek_target_secs(0.5, 0.0), None);
        assert_eq!(seek_target_secs(0.5, -1.0), None);
    }

    #[test]
    fn seek_target_scales_fraction_by_duration() {
        assert_eq!(seek_target_secs(0.0, 200.0), Some(0.0));
        assert_eq!(seek_target_secs(0.25, 200.0), Some(50.0));
        assert_eq!(seek_target_secs(1.0, 200.0), Some(200.0));
    }

    #[test]
    fn same_playlist_compares_full_lists() {
        let a = vec!["x".to_string(), "y".to_string()];
        assert!(is_same_playlist(&a, &a.clone()));
        assert!(!is_same_playlist(&a, &["x".to_string()]));
        assert!(!is_same_playlist(&a, &["y".to_string(), "x".to_string()]));
    }

    #[test]
    fn playlist_index_locates_only_exact_matches() {
        let paths = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(playlist_index_of(&paths, "a"), Some(0));
        assert_eq!(playlist_index_of(&paths, "c"), Some(2));
        assert_eq!(playlist_index_of(&paths, "z"), None);
        assert_eq!(playlist_index_of(&[], "a"), None);
    }
}

/// A channel whose login cannot be read must not be opened by its stored
/// address, which names no account.
#[test]
fn refused_list_says_why() {
    use super::OpenedList;
    use crate::video::ui::iptv::fetcher::FetchError;
    let channels = OpenedList {
        entries: vec!["http://srv/live/{credentials}/1.ts".into()],
        ..OpenedList::default()
    };
    assert_eq!(channels.refusal(), None);
    let locked = OpenedList {
        channel_error: Some(FetchError::Keyring),
        ..channels
    };
    assert!(locked.refusal().is_some());
    assert_eq!(
        OpenedList::default().refusal().as_deref(),
        Some("Nothing to play was found in what you opened")
    );
}

#[test]
fn only_files_reach_recent_and_the_preview() {
    use super::file_on_disk;
    assert_eq!(file_on_disk("/v/a.mkv".into()).as_deref(), Some("/v/a.mkv"));
    assert_eq!(file_on_disk("http://srv/live/ana/s3cret/1.ts".into()), None);
}

#[test]
fn opened_list_keeps_each_file_once() {
    use super::each_once;
    let listed = |entries: &[&str]| entries.iter().map(ToString::to_string).collect::<Vec<_>>();
    let twice = listed(&["/a.mkv", "/b.mkv", "/a.mkv", "/c.mkv"]);
    let once = listed(&["/a.mkv", "/b.mkv", "/c.mkv"]);
    assert_eq!(each_once(twice.clone(), 2), (once.clone(), 0));
    assert_eq!(each_once(twice, 3), (once, 2));
    assert_eq!(each_once(Vec::new(), 0), (Vec::new(), 0));
}

#[test]
fn trash_notice_says_what_failed() {
    use super::trashed_notice;
    assert_eq!(trashed_notice(1, 1), "1 file moved to trash");
    assert_eq!(trashed_notice(3, 3), "3 files moved to trash");
    assert_eq!(trashed_notice(1, 3), "Could not move 2 of 3 files to trash");
}
