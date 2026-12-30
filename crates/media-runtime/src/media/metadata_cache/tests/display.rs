use crate::media::metadata_cache::meta_summary;
use crate::media::playlist::VideoMeta;

#[test]
fn meta_summary_full() {
    let meta = VideoMeta {
        duration_secs: Some(3661.0),
        resolution: Some("1920×1080".into()),
        codec: Some("h264".into()),
        audio_tracks: 2,
        subtitle_tracks: 1,
    };
    let s = meta_summary(&meta);
    assert!(s.contains("1:01:01"));
    assert!(s.contains("1920×1080"));
    assert!(s.contains("h264"));
    assert!(s.contains("2 audio tracks"));
    assert!(s.contains("1 subtitle"));
}

#[test]
fn meta_summary_empty() {
    let meta = VideoMeta::default();
    assert_eq!(meta_summary(&meta), "");
}

#[test]
fn meta_summary_single_audio_singular() {
    let meta = VideoMeta {
        audio_tracks: 1,
        ..Default::default()
    };
    let s = meta_summary(&meta);
    assert!(s.contains("1 audio track"));
    assert!(!s.contains("audio tracks"));
}

#[test]
fn meta_summary_zero_duration_hidden() {
    let meta = VideoMeta {
        duration_secs: Some(0.0),
        ..Default::default()
    };
    assert_eq!(meta_summary(&meta), "");
}

#[test]
fn meta_summary_multi_subs() {
    let meta = VideoMeta {
        subtitle_tracks: 3,
        ..Default::default()
    };
    assert!(meta_summary(&meta).contains("3 subtitles"));
}
