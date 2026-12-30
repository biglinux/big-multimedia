//! Asks ffprobe about a file, up to `MAX_PROBES` files at a time.

use std::sync::atomic::{AtomicBool, Ordering};

use big_media_components::ffmpeg::labels::media_codec_display_name;
use big_media_data::media_probe::probe_json;

use crate::media::playlist::VideoMeta;

use super::cache::{
    ACTIVE_PROBES, MAX_PROBES, UNSAVED, acquire_slot, cached, has_streams, meta_cache, queue_save,
    release_slot, remember,
};

/// Synchronous; call from a background thread.
fn probe_metadata(path: &str) -> Option<VideoMeta> {
    let root = probe_json(path, &AtomicBool::new(false)).ok()?;
    Some(parse_ffprobe(&root))
}

/// The metadata of `path`, from the cache while the file is unchanged. Atomic-semaphore
/// gated to cap concurrent ffprobe children. A network stream is never opened: the
/// playlist probes every card, and an IPTV panel counts each probe against the account
/// or refuses a stored channel URL.
pub fn probe_metadata_cached(path: &str) -> Option<VideoMeta> {
    if big_media_engines::url::is_stream_uri(path) {
        return None;
    }
    let mtime =
        big_os_kit::file_io::modified_secs(&big_media_engines::url::media_path(path)).unwrap_or(0);
    let cached = cached(&mut *meta_cache().lock().ok()?, path, mtime);
    if cached.as_ref().is_some_and(has_streams) {
        UNSAVED.store(true, Ordering::Release);
    }
    let meta = cached.or_else(|| {
        acquire_slot(&ACTIVE_PROBES, MAX_PROBES);
        let meta = probe_metadata(path);
        release_slot(&ACTIVE_PROBES);
        let mut meta = meta.unwrap_or_default();
        if meta.duration_secs.is_none() {
            meta.duration_secs = super::super::native_duration::fast_read_duration(path);
        }
        remember(&mut *meta_cache().lock().ok()?, path, mtime, meta.clone());
        if has_streams(&meta) {
            queue_save();
        }
        Some(meta)
    })?;
    let known = meta.duration_secs.is_some() || meta.codec.is_some() || meta.resolution.is_some();
    known.then_some(meta)
}

/// How many seconds `path` lasts: read from the file itself where its container
/// is known, which spares an ffprobe. Synchronous.
pub fn duration(path: &str) -> Option<f64> {
    let read = super::super::native_duration::fast_read_duration(path);
    let probed = || probe_metadata_cached(path)?.duration_secs;
    let told = |seconds: &f64| *seconds > 0.0;
    read.filter(told).or_else(probed).filter(told)
}

pub(super) fn parse_ffprobe(root: &serde_json::Value) -> VideoMeta {
    let mut meta = VideoMeta::default();

    if let Some(dur) = root["format"]["duration"].as_str() {
        meta.duration_secs = dur.parse().ok();
    }

    if let Some(streams) = root["streams"].as_array() {
        for stream in streams {
            match stream["codec_type"].as_str() {
                Some("video") => {
                    if meta.resolution.is_none()
                        && let (Some(w), Some(h)) =
                            (stream["width"].as_i64(), stream["height"].as_i64())
                        && w > 0
                        && h > 0
                    {
                        meta.resolution = Some(format!("{w}×{h}"));
                    }
                    if meta.codec.is_none()
                        && let Some(name) = stream["codec_name"].as_str()
                    {
                        meta.codec = Some(media_codec_display_name(name));
                    }
                }
                Some("audio") => meta.audio_tracks += 1,
                Some("subtitle") => meta.subtitle_tracks += 1,
                _ => {}
            }
        }
    }

    meta
}
