use std::collections::HashMap;

use super::super::cache::{MAX_CACHE_ENTRIES, cached, meta_cache_json, parse_meta_cache, remember};
use super::super::probe::parse_ffprobe;
use crate::media::playlist::VideoMeta;

/// Oracle: cache files with absent fields for unknown values and with nulls,
/// both written by released versions, plus an entry of the wrong type and
/// one of a file ffprobe failed on.
#[test]
fn cache_file_entries_read_alone() {
    let cache = parse_meta_cache(
        br#"{
            "/v/a.mkv": {"mtime": 7, "duration": 61.5, "resolution": "1920x1080",
                         "codec": "H.264", "audio_tracks": 2},
            "/v/b.mkv": {"mtime": 9, "duration": null, "resolution": null, "codec": null,
                         "audio_tracks": 0, "subtitle_tracks": 1},
            "/v/c.mkv": {"mtime": "yesterday"},
            "/v/unread.mkv": {"mtime": 9, "duration": 12.0}
        }"#,
    );
    assert_eq!(cache.len(), 2);
    let a = &cache["/v/a.mkv"];
    assert_eq!(a.mtime, 7);
    assert_eq!(a.meta.duration_secs, Some(61.5));
    assert_eq!(a.meta.resolution.as_deref(), Some("1920x1080"));
    assert_eq!(a.meta.codec.as_deref(), Some("H.264"));
    assert_eq!((a.meta.audio_tracks, a.meta.subtitle_tracks), (2, 0));
    let b = &cache["/v/b.mkv"];
    assert_eq!((b.mtime, b.meta.duration_secs), (9, None));
    assert_eq!(b.meta.subtitle_tracks, 1);
    assert!(parse_meta_cache(b"[]").is_empty());
}

/// A song and a file ffprobe cannot read are remembered like a video, until
/// the file changes.
#[test]
fn unchanged_file_is_remembered() {
    let mut cache = HashMap::new();
    for (name, streams) in [
        (
            "film.mkv",
            r#"[{"codec_type": "video", "codec_name": "h264"}]"#,
        ),
        ("song.mp3", r#"[{"codec_type": "audio"}]"#),
        ("unread.mkv", "[]"),
    ] {
        let report = serde_json::from_str(&format!(r#"{{"streams": {streams}}}"#)).unwrap();
        assert!(cached(&mut cache, name, 1).is_none(), "{name}");
        remember(&mut cache, name, 1, parse_ffprobe(&report));
        assert!(cached(&mut cache, name, 1).is_some(), "{name}");
        assert!(cached(&mut cache, name, 2).is_none(), "{name}");
    }
}

/// Guards: persisted format: last uses survive a restart, and a file ffprobe
/// could not read does not, so a later start tries it again.
#[test]
fn full_cache_drops_least_used() {
    let film = |used: usize| serde_json::json!({"mtime": 1, "used": used, "codec": "H.264"});
    let films: HashMap<_, _> = (0..MAX_CACHE_ENTRIES)
        .map(|index| (index.to_string(), film(index + 1)))
        .collect();
    let mut cache = parse_meta_cache(&serde_json::to_vec(&films).unwrap());
    assert!(cached(&mut cache, "0", 1).is_some());
    let mut cache = parse_meta_cache(&meta_cache_json(&cache).unwrap());
    remember(&mut cache, "unread", 1, VideoMeta::default());
    assert!(cache.contains_key("unread"));
    let kept = |name: &str| cache.contains_key(name);
    assert!(kept("0") && !kept("1") && kept(&(MAX_CACHE_ENTRIES - 1).to_string()));

    let saved = parse_meta_cache(&meta_cache_json(&cache).unwrap());
    assert_eq!(saved.len(), cache.len() - 1);
    assert!(!saved.contains_key("unread"));
}
