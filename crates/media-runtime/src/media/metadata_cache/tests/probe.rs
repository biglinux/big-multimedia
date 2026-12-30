use super::super::probe::parse_ffprobe;
use crate::media::playlist::VideoMeta;

fn parse(json: &str) -> VideoMeta {
    parse_ffprobe(&serde_json::from_str(json).unwrap())
}

#[test]
fn parse_ffprobe_basic_video() {
    let json = r#"{
        "format": { "duration": "123.456" },
        "streams": [
            { "codec_type": "video", "codec_name": "h264", "width": 1920, "height": 1080 },
            { "codec_type": "audio" }
        ]
    }"#;
    let meta = parse(json);
    assert!((meta.duration_secs.unwrap() - 123.456).abs() < 0.001);
    assert_eq!(meta.resolution.as_deref(), Some("1920×1080"));
    assert_eq!(meta.codec.as_deref(), Some("H.264"));
    assert_eq!(meta.audio_tracks, 1);
    assert_eq!(meta.subtitle_tracks, 0);
}

#[test]
fn parse_ffprobe_multiple_streams() {
    let json = r#"{
        "format": { "duration": "60.0" },
        "streams": [
            { "codec_type": "video", "codec_name": "hevc", "width": 3840, "height": 2160 },
            { "codec_type": "audio" },
            { "codec_type": "audio" },
            { "codec_type": "subtitle" },
            { "codec_type": "subtitle" },
            { "codec_type": "subtitle" }
        ]
    }"#;
    let meta = parse(json);
    assert_eq!(meta.codec.as_deref(), Some("H.265"));
    assert_eq!(meta.resolution.as_deref(), Some("3840×2160"));
    assert_eq!(meta.audio_tracks, 2);
    assert_eq!(meta.subtitle_tracks, 3);
}

#[test]
fn parse_ffprobe_no_streams() {
    let json = r#"{ "format": { "duration": "10.0" } }"#;
    let meta = parse(json);
    assert!(meta.duration_secs.is_some());
    assert!(meta.resolution.is_none());
    assert!(meta.codec.is_none());
}

#[test]
fn parse_ffprobe_no_duration() {
    let json = r#"{
        "format": {},
        "streams": [{ "codec_type": "video", "codec_name": "av1", "width": 1280, "height": 720 }]
    }"#;
    let meta = parse(json);
    assert!(meta.duration_secs.is_none());
    assert_eq!(meta.codec.as_deref(), Some("AV1"));
}

#[test]
fn parse_ffprobe_zero_dimensions_skipped() {
    let json = r#"{
        "format": {},
        "streams": [{ "codec_type": "video", "codec_name": "h264", "width": 0, "height": 0 }]
    }"#;
    let meta = parse(json);
    assert!(meta.resolution.is_none());
}

#[test]
fn parse_ffprobe_first_video_stream_wins() {
    let json = r#"{
        "format": {},
        "streams": [
            { "codec_type": "video", "codec_name": "h264", "width": 1920, "height": 1080 },
            { "codec_type": "video", "codec_name": "vp9", "width": 1280, "height": 720 }
        ]
    }"#;
    let meta = parse(json);
    assert_eq!(meta.resolution.as_deref(), Some("1920×1080"));
    assert_eq!(meta.codec.as_deref(), Some("H.264"));
}
