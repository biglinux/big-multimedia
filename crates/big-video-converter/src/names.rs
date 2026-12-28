//! What formats, codecs and sizes are called on screen.

use big_media_components::ffmpeg::labels::media_codec_display_name;
use big_media_components::text::short_decimal_text;
use big_media_convert::names::Target;
use big_media_convert::{
    AudioTrack, Fitting, FrameRate, PictureCodec, Quality, SoundCodec, Speed, VideoFormat,
};
use big_media_data::i18n::{i18n, language_name, ni18n};
use big_media_widgets::time::duration_hm;
use big_relm4_components::text::file_size;

use crate::choices::{Choices, Limit};

/// Names of the usual picture sizes, each with the longer and shorter side of
/// the largest picture called so.
const SIZES: [(&str, u32, u32); 6] = [
    ("SD", 1024, 576),
    ("HD", 1280, 720),
    ("Full HD", 1920, 1088),
    ("2K", 2560, 1440),
    ("4K", 4096, 2304),
    ("8K", 8192, 4608),
];

pub fn format(format: VideoFormat) -> &'static str {
    match format {
        VideoFormat::Mp4 => "MP4",
        VideoFormat::Mkv => "MKV",
        VideoFormat::Mov => "MOV",
        VideoFormat::Webm => "WebM",
    }
}

pub fn codec(codec: PictureCodec) -> &'static str {
    match codec {
        PictureCodec::H264 => "H.264",
        PictureCodec::Hevc => "H.265",
        PictureCodec::Av1 => "AV1",
        PictureCodec::Vp9 => "VP9",
        PictureCodec::ProRes => "ProRes",
    }
}

pub fn sound_codec(codec: SoundCodec) -> &'static str {
    match codec {
        SoundCodec::Aac => "AAC",
        SoundCodec::Opus => "Opus",
        SoundCodec::Ac3 => "AC3",
    }
}

/// "Stereo", "5.1", or how many there are.
pub fn channels(count: u32) -> String {
    match count {
        1 => i18n("Mono"),
        2 => i18n("Stereo"),
        6 => "5.1".to_owned(),
        8 => "7.1".to_owned(),
        _ => ni18n("{count} channel", "{count} channels", u64::from(count))
            .replace("{count}", &count.to_string()),
    }
}

/// What `sounds` are called, and what more tells one from the others.
#[must_use]
pub fn sound_names(sounds: &[AudioTrack]) -> Vec<(String, String)> {
    let named = |(number, track): (usize, &AudioTrack)| {
        let language = language_name(&track.language);
        let codec = media_codec_display_name(&track.codec);
        let kind = format!("{codec}, {}", channels(track.channels));
        match (track.title.trim(), language) {
            ("", language) => (language.unwrap_or_else(|| numbered(number)), kind),
            (title, None) => (title.to_owned(), kind),
            (title, Some(language)) => (title.to_owned(), format!("{language}, {kind}")),
        }
    };
    (1..).zip(sounds).map(named).collect()
}

/// A track that says nothing of itself, by its place among its kind.
pub fn numbered(number: usize) -> String {
    i18n("Track {number}").replace("{number}", &number.to_string())
}

pub fn quality(quality: Quality) -> String {
    match quality {
        Quality::Highest => i18n("Very High"),
        Quality::High => i18n("High"),
        Quality::Medium => i18n("Good (recommended)"),
        Quality::Low => i18n("Low"),
        Quality::Lower => i18n("Very Low"),
        Quality::Lowest => i18n("Super Low"),
    }
}

pub fn speed(speed: Speed) -> String {
    match speed {
        Speed::Fast => i18n("Balanced (recommended)"),
        Speed::Medium => i18n("Medium"),
        Speed::Slow => i18n("Slow (smaller file)"),
        Speed::Slowest => i18n("Very slow (smallest file)"),
    }
}

pub fn rate(rate: FrameRate) -> String {
    i18n("{count} fps").replace("{count}", &rate_number(rate))
}

/// "30", or "23.976" for 24000 / 1001.
pub fn rate_number(rate: FrameRate) -> String {
    short_decimal_text(rate.per_second(), 3)
}

/// How a video is made to fit in the largest file wanted.
pub fn fitting(fitting: Fitting) -> String {
    match fitting {
        Fitting::Automatic => i18n("Automatic"),
        Fitting::Detail => i18n("Keep the resolution"),
        Fitting::Files => i18n("Split into parts"),
    }
}

/// "Full HD", or the width and height of a picture larger than any with a name.
pub fn size((width, height): (u32, u32)) -> String {
    let (longer, shorter) = (width.max(height), width.min(height));
    let fits = |(_, most_long, most_short): &&(&str, u32, u32)| {
        longer <= *most_long && shorter <= *most_short
    };
    match SIZES.iter().find(fits) {
        Some((name, ..)) => (*name).to_owned(),
        None => in_pixels((width, height)),
    }
}

/// `before` and `after` by their names, or in pixels when one name serves both.
pub fn two_sizes(before: (u32, u32), after: (u32, u32)) -> (String, String) {
    let names = (size(before), size(after));
    if names.0 == names.1 {
        (in_pixels(before), in_pixels(after))
    } else {
        names
    }
}

/// "about 5 min", in steps as wide as that is unsure.
pub fn rough_time(seconds: f64) -> String {
    let minutes = seconds / 60.0;
    if minutes < 1.0 {
        return i18n("less than a minute");
    }
    let step = match minutes {
        ..10.0 => 1.0,
        ..60.0 => 5.0,
        _ => 10.0,
    };
    let minutes = (minutes / step).round() * step;
    i18n("about {time}").replace("{time}", &duration_hm(minutes * 60.0))
}

pub fn in_pixels((width, height): (u32, u32)) -> String {
    format!("{width}×{height}")
}

/// The place `target` stands for.
pub fn target(target: &Target) -> String {
    match target.key {
        "whatsapp" => i18n("Video on WhatsApp"),
        "discord" => "Discord".to_owned(),
        "email" => i18n("Email"),
        "100mb" => i18n("Upload sites"),
        "telegram" => i18n("Telegram, or a document on WhatsApp"),
        "telegram-premium" => i18n("Telegram Premium document"),
        _ => i18n("Pen drive or card (FAT32)"),
    }
}

/// "64 MB" and "4 GB", where a size told to be exact would be "4.0 GB".
pub fn whole_size(bytes: u64) -> String {
    let size = file_size(bytes);
    let round = size.split_once([',', '.']).and_then(|(whole, rest)| {
        let unit = rest.strip_prefix("0 ")?;
        Some(format!("{whole} {unit}"))
    });
    round.unwrap_or(size)
}

/// "2 subtitles, as .srt files".
pub fn subtitle_files(count: usize) -> String {
    let told = ni18n(
        "{count} subtitle, as an .srt file",
        "{count} subtitles, as .srt files",
        count as u64,
    );
    told.replace("{count}", &count.to_string())
}

/// "3 files".
pub fn files(count: usize) -> String {
    ni18n("{count} file", "{count} files", count as u64).replace("{count}", &count.to_string())
}

/// The largest file wanted, in a few words.
pub fn limit(choices: &Choices) -> String {
    let Some(bytes) = choices.most_bytes() else {
        return i18n("No limit");
    };
    match choices.limit {
        Limit::Place(place) => format!("{}, {}", target(place), whole_size(bytes)),
        Limit::None | Limit::Custom => whole_size(bytes),
    }
}

/// What a screen reader says of a picture turned by a quarter.
#[must_use]
pub fn turned_text(is_right: bool) -> String {
    if is_right {
        i18n("Turned to the right")
    } else {
        i18n("Turned to the left")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_have_the_names_of_their_boxes() {
        for (picture, name) in [
            ((720, 576), "SD"),
            ((1280, 720), "HD"),
            ((1920, 800), "Full HD"),
            ((1080, 1920), "Full HD"),
            ((1440, 1080), "Full HD"),
            ((2560, 1440), "2K"),
            ((4096, 2160), "4K"),
            ((7680, 4320), "8K"),
            ((9000, 100), "9000×100"),
        ] {
            assert_eq!(size(picture), name, "{picture:?}");
        }
    }
}
