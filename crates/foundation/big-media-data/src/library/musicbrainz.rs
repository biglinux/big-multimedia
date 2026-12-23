//! MusicBrainz metadata lookup: fetch genre, year, and track number for recordings.
//! Free API, no key needed; it allows one request per second per client, and
//! lookups here run only on an explicit user action.

use big_media_engines::url::encode_query_value as url_encode;
use big_os_kit::http_client::http_get_with_retry;

const MB_API: &str = "https://musicbrainz.org/ws/2";
/// MusicBrainz throttles clients that do not name themselves, a version and a
/// contact, so its requests and the Cover Art lookup send this.
pub(crate) const MB_USER_AGENT: &str = concat!(
    "BigLinuxMultimedia/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/biglinux/big-multimedia )"
);
const MIN_MATCH_SCORE: i64 = 80;

#[derive(Debug, Default)]
pub struct MbMetadata {
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub track_number: Option<i32>,
}

/// What MusicBrainz holds for the song, or `None` without a confident match.
/// Blocking; call from a background thread.
///
/// # Errors
///
/// MusicBrainz could not be reached, was busy or answered something else.
pub fn lookup_metadata(artist: &str, title: &str) -> crate::Result<Option<MbMetadata>> {
    let query = format!(
        "artist:\"{}\" AND recording:\"{}\"",
        artist.replace('"', ""),
        title.replace('"', ""),
    );
    let url = format!(
        "{}/recording?query={}&fmt=json&limit=1",
        MB_API,
        url_encode(&query),
    );

    let body = http_get_with_retry(
        &url,
        &[
            ("Accept", "application/json"),
            ("User-Agent", MB_USER_AGENT),
        ],
    )
    .ok_or_else(|| crate::Error::internal("MusicBrainz did not answer"))?;
    parse_recording_json(&body)
}

fn parse_recording_json(body: &str) -> crate::Result<Option<MbMetadata>> {
    let json: serde_json::Value = serde_json::from_str(body)?;
    let recordings = json
        .get("recordings")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| crate::Error::internal("MusicBrainz answered without recordings"))?;
    Ok(recordings.first().and_then(confident_match))
}

fn confident_match(recording: &serde_json::Value) -> Option<MbMetadata> {
    // Reject low-confidence matches: MB otherwise returns the best of a bad bunch.
    let score = recording
        .get("score")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    if score < MIN_MATCH_SCORE {
        return None;
    }

    let mut meta = MbMetadata::default();
    if let Some(genre) = extract_best_tag(recording) {
        meta.genre = Some(genre);
    }
    if let Some(release) = recording
        .get("releases")
        .and_then(|r| r.as_array())
        .and_then(|arr| arr.first())
    {
        meta.year = year_of(release, "date");
        meta.track_number = extract_first_track_number(release);
    }
    // The first release listed may be a recent reissue.
    if let Some(year) = year_of(recording, "first-release-date") {
        meta.year = Some(year);
    }
    Some(meta)
}

/// Highest-vote tag wins: MB tags are crowd-sourced, count reflects consensus.
fn extract_best_tag(recording: &serde_json::Value) -> Option<String> {
    let tags = recording.get("tags")?.as_array()?;
    let best = tags.iter().max_by_key(|t| {
        t.get("count")
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0)
    })?;
    let name = best.get("name")?.as_str()?;
    Some(capitalize(name))
}

/// The year of a date written as `1975`, `1975-10` or `1975-10-31`.
fn year_of(json: &serde_json::Value, date_key: &str) -> Option<i32> {
    json.get(date_key)?
        .as_str()?
        .split('-')
        .next()?
        .parse()
        .ok()
}

fn extract_first_track_number(release: &serde_json::Value) -> Option<i32> {
    release.get("media")?.as_array()?.iter().find_map(|medium| {
        medium
            .get("track")?
            .as_array()?
            .first()?
            .get("number")?
            .as_str()?
            .parse::<i32>()
            .ok()
    })
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().to_string() + chars.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capitalize_lowercase() {
        assert_eq!(capitalize("rock"), "Rock");
    }

    #[test]
    fn capitalize_already_upper() {
        assert_eq!(capitalize("Rock"), "Rock");
    }

    #[test]
    fn capitalize_empty() {
        assert_eq!(capitalize(""), "");
    }

    #[test]
    fn capitalize_single_char() {
        assert_eq!(capitalize("x"), "X");
    }

    #[test]
    fn capitalize_unicode() {
        assert_eq!(capitalize("ñoño"), "Ñoño");
    }

    fn make_recording_json(score: i64, extras: &str) -> String {
        format!(r#"{{"recordings":[{{"score":{score},"title":"Test"{extras}}}]}}"#)
    }

    #[test]
    fn parse_recording_low_score_rejected() {
        let json = make_recording_json(50, "");
        assert!(parse_recording_json(&json).unwrap().is_none());
    }

    #[test]
    fn parse_recording_exact_threshold() {
        let json = make_recording_json(80, "");
        assert!(parse_recording_json(&json).unwrap().is_some());
    }

    #[test]
    fn parse_recording_extracts_genre() {
        let json = make_recording_json(
            95,
            r#","tags":[{"name":"rock","count":5},{"name":"pop","count":2}]"#,
        );
        let meta = parse_recording_json(&json).unwrap().unwrap();
        assert_eq!(meta.genre, Some("Rock".to_string()));
    }

    #[test]
    fn parse_recording_extracts_year() {
        let json = make_recording_json(
            90,
            r#","releases":[{"date":"1975-11-21","title":"Test Album","id":"rel-1"}]"#,
        );
        let meta = parse_recording_json(&json).unwrap().unwrap();
        assert_eq!(meta.year, Some(1975));
    }

    /// The shape the recording search answers in JSON, cut to one release: the
    /// list is `track` there and `track-list` only in XML.
    #[test]
    fn first_year_and_track_are_read() {
        let json = r#"{
  "created": "2026-01-01T00:00:00.000Z", "count": 1, "offset": 0,
  "recordings": [{
    "id": "b1a9c0e9-d987-4042-ae91-78d6a3267d69", "score": 100,
    "title": "Bohemian Rhapsody", "length": 354000, "video": null,
    "first-release-date": "1975-10-31",
    "releases": [{
      "id": "6defd963-fe91-4550-b18e-82c685603c2b", "status": "Official",
      "title": "A Night at the Opera", "date": "2026-01-16", "country": "XE",
      "track-count": 12,
      "media": [{
        "position": 1, "format": "CD", "track-count": 12, "track-offset": 10,
        "track": [{
          "id": "2b3d5d4b-0f3f-3e1c-9d0b-0c4d1c2ab7f1", "number": "11",
          "title": "Bohemian Rhapsody", "length": 354000
        }]
      }]
    }]
  }]
}"#;
        let meta = parse_recording_json(json).unwrap().unwrap();
        assert_eq!((meta.year, meta.track_number), (Some(1975), Some(11)));
    }

    #[test]
    fn parse_recording_empty_recordings() {
        let json = r#"{"recordings":[]}"#;
        assert!(parse_recording_json(json).unwrap().is_none());
    }

    #[test]
    fn parse_recording_invalid_json() {
        assert!(parse_recording_json("not json").is_err());
    }

    #[test]
    fn parse_recording_no_recordings_key() {
        let json = r#"{"error":"The MusicBrainz web server is currently busy."}"#;
        assert!(parse_recording_json(json).is_err());
    }

    #[test]
    fn parse_recording_partial_date() {
        let json =
            make_recording_json(90, r#","releases":[{"id":"r1","title":"A","date":"2020"}]"#);
        let meta = parse_recording_json(&json).unwrap().unwrap();
        assert_eq!(meta.year, Some(2020));
    }
}
