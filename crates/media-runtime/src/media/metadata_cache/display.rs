use big_media_components::time::duration_hms as format_duration_hms;

use crate::media::playlist::VideoMeta;

#[must_use]
pub fn meta_summary(meta: &VideoMeta) -> String {
    let mut parts = Vec::new();
    if let Some(dur) = meta.duration_secs
        && dur > 0.0
    {
        parts.push(format_duration_hms(dur));
    }
    if let Some(resolution_text) = &meta.resolution {
        parts.push(resolution_text.clone());
    }
    if let Some(codec) = &meta.codec {
        parts.push(codec.clone());
    }
    if meta.audio_tracks > 0 {
        let count = u64::from(meta.audio_tracks);
        parts.push(
            big_media_data::i18n::ni18n("{} audio track", "{} audio tracks", count)
                .replace("{}", &count.to_string()),
        );
    }
    if meta.subtitle_tracks > 0 {
        let count = u64::from(meta.subtitle_tracks);
        parts.push(
            big_media_data::i18n::ni18n("{} subtitle", "{} subtitles", count)
                .replace("{}", &count.to_string()),
        );
    }
    parts.join(" · ")
}
