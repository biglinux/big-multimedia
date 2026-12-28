// SPDX-License-Identifier: MIT
//! Whole videos converted with the FFmpeg installed, judged by what FFmpeg
//! finds in the files they become.

#![cfg(test)]
#![cfg(not(miri))]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice::from_ref;
use std::sync::Mutex;

use big_media_convert::{
    Brightness, Cancel, Channels, Clip, ConvertedVideo, Cover, Crop, Cut, CutUse, Cuts, Effects,
    EncodedBy, Encoder, Error, FfmpegOptions, Fill, Film, Fitting, FrameRate, Look, Loss, Music,
    NewPicture, News, Overlay, OverlayKind, Picture, PictureCodec, PictureEffect, PictureEncoding,
    Place, Preset, Quality, Removal, SizeLimit, Sound, SoundCodec, SoundEncoding, Speed, Subtitles,
    Turn, VideoEntry, VideoFormat, VideoJob, VideoOutput, VideoSource, check_table, convert_videos,
    cover_filters, estimate_videos, remove_sources,
};
use serde_json::Value;

#[path = "video/clock.rs"]
mod clock;
#[path = "video/cover.rs"]
mod cover;
#[path = "video/joined.rs"]
mod joined;
#[path = "video/kept.rs"]
mod kept;
#[path = "video/music.rs"]
mod music;
#[path = "video/overlay.rs"]
mod overlay;
mod tools;

use tools::ffmpeg;

const FORMATS: [VideoFormat; 4] = [
    VideoFormat::Mp4,
    VideoFormat::Mov,
    VideoFormat::Mkv,
    VideoFormat::Webm,
];
/// Red, green, blue and white, as muted as a picture has them.
const COLORS: [(char, [u8; 3]); 4] = [
    ('R', [0xB0, 0x30, 0x28]),
    ('G', [0x28, 0x90, 0x40]),
    ('B', [0x30, 0x40, 0xA8]),
    ('W', [0xC8, 0xC8, 0xC8]),
];
const H264: [&str; 4] = ["-c:v", "libx264", "-pix_fmt", "yuv420p"];

fn probe(path: &Path) -> Value {
    tools::probe(path, &["-show_format", "-show_streams", "-show_chapters"])
}

fn tracks(report: &Value, kind: &str) -> Vec<Value> {
    let streams = report["streams"].as_array().unwrap().iter();
    let wanted = streams.filter(|stream| stream["codec_type"] == kind);
    wanted.cloned().collect()
}

fn picture(path: &Path) -> Value {
    tracks(&probe(path), "video").remove(0)
}

/// A picture of `size` with red and green above blue and white, which lasts
/// `seconds`, made in `folder` with `options`.
fn quarters(
    folder: &Path,
    name: &str,
    size: (u32, u32),
    seconds: f64,
    options: &[&str],
) -> PathBuf {
    let path = folder.join(name);
    let (width, height) = size;
    let quarter = |(name, [red, green, blue]): (char, [u8; 3])| {
        format!(
            "color=0x{red:02X}{green:02X}{blue:02X}:s={}x{}:d={seconds}[{name}];",
            width.div_ceil(2),
            height.div_ceil(2)
        )
    };
    let graph = COLORS.map(quarter).concat()
        + "[R][G][B][W]xstack=inputs=4:layout=0_0|w0_0|0_h0|w0_h0,format=gbrp,"
        + &format!("crop={width}:{height}:0:0:exact=1");
    ffmpeg(
        &[&["-f", "lavfi", "-i", &graph][..], options].concat(),
        &path,
    );
    path
}

/// Red, green and blue in the middle of the four quarters of the first picture
/// of the file at `path`, left to right and top to bottom, and its size.
fn middles(path: &Path) -> ([[u8; 3]; 4], (usize, usize)) {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-frames:v", "1", "-c:v", "ppm"])
        .args(["-pix_fmt", "rgb24", "-f", "image2pipe", "-"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let mut parts = output.stdout.splitn(4, |&byte| byte == b'\n');
    let size = parts.nth(1).unwrap();
    let mut size = std::str::from_utf8(size).unwrap().split(' ');
    let mut side = || size.next().unwrap().parse::<usize>().unwrap();
    let (width, height) = (side(), side());
    let pixels = parts.nth(1).unwrap();
    let color = |(right, down): (usize, usize)| {
        let at = (height * (1 + 2 * down) / 4 * width + width * (1 + 2 * right) / 4) * 3;
        pixels[at..at + 3].try_into().unwrap()
    };
    let places = [(0, 0), (1, 0), (0, 1), (1, 1)];
    (places.map(color), (width, height))
}

/// The names in [`COLORS`] of what [`middles`] finds.
fn seen(path: &Path) -> (String, (usize, usize)) {
    let (middles, size) = middles(path);
    let name = |pixel: [u8; 3]| {
        let is_near = |color: &[u8; 3]| pixel.iter().zip(color).all(|(a, b)| a.abs_diff(*b) < 12);
        let known = COLORS.iter().find(|(_, color)| is_near(color));
        known.unwrap_or_else(|| panic!("{pixel:?}")).0
    };
    (middles.map(name).iter().collect(), size)
}

fn encoded(codec: PictureCodec) -> PictureEncoding {
    PictureEncoding {
        codec,
        is_large_in_hevc: false,
        is_forced: true,
        quality: Quality::High,
        speed: Speed::Fast,
        fit: None,
        rate: None,
    }
}

fn sound(codec: SoundCodec) -> Sound {
    Sound::Encoded(SoundEncoding {
        codec,
        bitrate: None,
        channels: None,
    })
}

/// A job for the video at `path`, which keeps its tracks and the source.
fn job(path: &Path, format: VideoFormat, picture: Picture) -> VideoJob {
    let output = VideoOutput {
        format,
        picture,
        // The tests judge its files, which are the same on every machine.
        encoder: Encoder::Processor,
        is_decoded_apart: false,
        sound: Sound::Kept,
        effects: Effects::NONE,
        subtitles: Subtitles::Inside,
        marked: Cuts {
            used_for: CutUse::Together,
            in_marked_order: false,
        },
        folder: None,
        name: None,
        limit: None,
        options: FfmpegOptions::default(),
        encoder_options: BTreeMap::new(),
    };
    VideoJob {
        entries: vec![VideoEntry::new(path.to_owned(), output)],
        finds_damage: false,
    }
}

fn outcome(job: &VideoJob) -> Result<ConvertedVideo, Error> {
    convert_videos(job, None, &Cancel::default(), &|_| {}).remove(0)
}

/// Whether the source at `path` leaves for `made`, as nobody was asked.
fn leaves(path: &Path, made: &ConvertedVideo) -> bool {
    let removal = Removal {
        needed: Vec::new(),
        is_confirmed: false,
        permanently: true,
    };
    let videos = [(path.to_owned(), made.clone())];
    let told = remove_sources(&videos, &removal, &|path| std::fs::remove_file(path));
    assert_eq!(told[0].is_kept, path.exists());
    !told[0].is_kept
}

fn converted(job: &VideoJob) -> ConvertedVideo {
    outcome(job).unwrap_or_else(|error| panic!("{job:?}: {error:?}"))
}

fn output(job: &VideoJob) -> PathBuf {
    converted(job).outputs.remove(0)
}

fn refusal(job: &VideoJob) -> String {
    outcome(job).unwrap_err().to_string()
}

fn names(folder: &Path) -> Vec<String> {
    let files = std::fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort_unstable();
    names
}

/// A film with a track of every kind a disc or a download brings.
fn film(folder: &Path) -> PathBuf {
    let write = |name: &str, text: &str| {
        let path = folder.join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let lines = write("lines.srt", "1\n00:00:00,100 --> 00:00:00,900\nOi\n");
    let styled = write(
        "styled.ass",
        "[Script Info]\nScriptType: v4.00+\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize\n\
         Style: Default,Big,20\n\n[Events]\n\
         Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
         Dialogue: 0,0:00:00.10,0:00:00.90,Default,,0,0,0,,Placa\n",
    );
    let chapters = write(
        "chapters.txt",
        ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/10\nSTART=0\nEND=5\ntitle=One\n\
         [CHAPTER]\nTIMEBASE=1/10\nSTART=5\nEND=10\ntitle=Two\n",
    );
    let font = write("font.ttf", "a font");
    let cover = quarters(folder, "art.png", (64, 64), 0.04, &["-frames:v", "1"]);
    let path = folder.join("film.mkv");
    ffmpeg(
        &[
            &["-f", "lavfi", "-i", "testsrc2=s=160x90:r=25:d=1"][..],
            &["-f", "lavfi", "-i", "sine=440:d=1"],
            &["-f", "lavfi", "-i", "sine=880:d=1"],
            &["-i", &lines, "-i", &styled, "-i", &chapters],
            &["-map", "0", "-map", "1", "-map", "2", "-map", "3"],
            &["-map", "4", "-map_chapters", "5"],
            &H264,
            &["-c:a:0", "aac", "-c:a:1", "libopus", "-c:s", "copy"],
            &["-metadata", "title=Film"],
            &["-metadata", "creation_time=2026-05-04T03:02:01Z"],
            &["-metadata:s:a:0", "language=por"],
            &["-metadata:s:a:1", "language=eng"],
            &["-metadata:s:s:0", "language=por"],
            &["-metadata:s:s:1", "language=por"],
            &["-attach", cover.to_str().unwrap()],
            &["-metadata:s:t:0", "mimetype=image/png"],
            &["-metadata:s:t:0", "filename=cover.png"],
            &["-attach", &font],
            &["-metadata:s:t:1", "mimetype=font/ttf"],
        ]
        .concat(),
        &path,
    );
    for name in [
        "lines.srt",
        "styled.ass",
        "chapters.txt",
        "font.ttf",
        "art.png",
    ] {
        std::fs::remove_file(folder.join(name)).unwrap();
    }
    path
}

fn codecs(report: &Value, kind: &str) -> Vec<String> {
    let tracks = tracks(report, kind);
    let name = |track: &Value| track["codec_name"].as_str().unwrap_or("").to_owned();
    tracks.iter().map(name).collect()
}

#[test]
fn a_film_keeps_every_track_in_matroska() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path());
    for picture in [Picture::Kept, Picture::Encoded(encoded(PictureCodec::Av1))] {
        let converted = converted(&job(&path, VideoFormat::Mkv, picture));
        assert_eq!(converted.losses, BTreeSet::new());
        assert!(converted.is_complete);
        let report = probe(&converted.outputs[0]);
        let picture_codec = if picture == Picture::Kept {
            "h264"
        } else {
            "av1"
        };
        assert_eq!(codecs(&report, "video"), [picture_codec, "png"]);
        assert_eq!(
            tracks(&report, "video")[1]["disposition"]["attached_pic"],
            1
        );
        assert_eq!(codecs(&report, "audio"), ["aac", "opus"]);
        assert_eq!(codecs(&report, "subtitle"), ["subrip", "ass"]);
        assert_eq!(tracks(&report, "attachment").len(), 1);
        let languages: Vec<_> = tracks(&report, "audio")
            .iter()
            .map(|track| track["tags"]["language"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(languages, ["por", "eng"]);
        assert_eq!(report["format"]["tags"]["title"], "Film");
        assert!(
            report["format"]["tags"]["creation_time"]
                .as_str()
                .unwrap()
                .starts_with("2026-05-04T03:02:01")
        );
        let chapters = report["chapters"].as_array().unwrap();
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[1]["tags"]["title"], "Two");
    }
    let films = ["film (converted)-1.mkv", "film (converted).mkv", "film.mkv"];
    assert_eq!(names(folder.path()), films);
}

#[test]
fn tracks_left_out_are_named_as_lost() {
    let folder = tempfile::tempdir().unwrap();
    let film = film(folder.path());
    let source = VideoSource::open(&film, &Cancel::default()).unwrap();
    let english = source.sounds()[1].stream;
    let styled = source.subtitles()[1].stream;
    let mut job = job(&film, VideoFormat::Mkv, Picture::Kept);
    job.entries[0].clip.left_out = BTreeSet::from([english, styled]);
    let converted = converted(&job);
    assert_eq!(
        converted.losses,
        BTreeSet::from([Loss::SoundTrack(english), Loss::Subtitles(styled)])
    );
    let report = probe(&converted.outputs[0]);
    assert_eq!(codecs(&report, "audio"), ["aac"]);
    assert_eq!(codecs(&report, "subtitle"), ["subrip"]);
}

#[test]
fn a_picture_already_as_wanted_is_not_encoded() {
    let folder = tempfile::tempdir().unwrap();
    let options = [&H264[..], &["-pix_fmt", "yuv420p"]].concat();
    let clip = quarters(folder.path(), "clip.mp4", (160, 120), 0.4, &options);
    let source = VideoSource::open(&clip, &Cancel::default()).unwrap();
    let wanted = PictureEncoding {
        is_forced: false,
        ..encoded(PictureCodec::H264)
    };
    let small = PictureEncoding {
        fit: Some((80, 60)),
        ..wanted
    };
    let hevc = PictureEncoding {
        codec: PictureCodec::Hevc,
        ..wanted
    };
    let forced = encoded(PictureCodec::H264);
    for (format, encoding, turn, size, is_same) in [
        (VideoFormat::Mp4, wanted, Turn::None, None, true),
        (VideoFormat::Mkv, wanted, Turn::None, None, false),
        (
            VideoFormat::Mp4,
            wanted,
            Turn::Left,
            Some((120, 160)),
            false,
        ),
        (VideoFormat::Mp4, small, Turn::None, Some((80, 60)), false),
        (VideoFormat::Mp4, hevc, Turn::None, Some((160, 120)), false),
        (
            VideoFormat::Mp4,
            forced,
            Turn::None,
            Some((160, 120)),
            false,
        ),
    ] {
        let mut job = job(&clip, format, Picture::Encoded(encoding));
        job.entries[0].clip.turn = turn;
        let outlook = job.entries[0].outlook(from_ref(&source)).unwrap();
        let picture = size.map(|size| NewPicture {
            codec: encoding.codec,
            size,
        });
        assert_eq!((outlook.picture, outlook.is_same), (picture, is_same));
        assert_eq!(outlook.bytes, picture.is_none().then(|| source.bytes()));
        let converted = converted(&job);
        assert_eq!(converted.encoded_by.is_some(), picture.is_some());
        assert_eq!(probe(&converted.outputs[0])["streams"][0]["codec_name"], {
            if encoding == hevc { "hevc" } else { "h264" }
        });
    }
}

#[test]
fn only_a_picture_larger_than_full_hd_leaves_h264() {
    let folder = tempfile::tempdir().unwrap();
    let large = quarters(folder.path(), "large.mkv", (1440, 2560), 0.04, &H264);
    let source = VideoSource::open(&large, &Cancel::default()).unwrap();
    for (fit, codec, size) in [
        (None, PictureCodec::Hevc, (1440, 2560)),
        (Some((1920, 1080)), PictureCodec::H264, (1080, 1920)),
    ] {
        let encoding = PictureEncoding {
            is_large_in_hevc: true,
            fit,
            ..encoded(PictureCodec::H264)
        };
        let job = job(&large, VideoFormat::Mp4, Picture::Encoded(encoding));
        let outlook = job.entries[0].outlook(from_ref(&source)).unwrap();
        assert_eq!(outlook.picture, Some(NewPicture { codec, size }));
    }
}

#[test]
fn an_original_stays_until_its_losses_are_accepted() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path());
    let mut job = job(&path, VideoFormat::Mp4, Picture::Kept);
    let first = converted(&job);
    assert_eq!(
        first.losses,
        BTreeSet::from([Loss::SubtitleStyle(4), Loss::Attachments])
    );
    assert!(!leaves(&path, &first));
    let report = probe(&first.outputs[0]);
    assert_eq!(codecs(&report, "video"), ["h264", "png"]);
    assert_eq!(codecs(&report, "subtitle"), ["mov_text", "mov_text"]);
    assert_eq!(report["chapters"].as_array().unwrap().len(), 2);

    job.entries[0].accepted = first.losses;
    assert!(leaves(&path, &converted(&job)));
}

#[test]
fn subtitles_beside_follow_the_name_of_the_video() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path());
    let mut job = job(&path, VideoFormat::Mp4, Picture::Kept);
    job.entries[0].output.subtitles = Subtitles::Beside;
    converted(&job);
    converted(&job);
    let names = names(folder.path());
    assert_eq!(
        names,
        [
            "film-1.mp4",
            "film-1.por.srt",
            "film-1.por2.srt",
            "film.mkv",
            "film.mp4",
            "film.por.srt",
            "film.por2.srt",
        ]
    );
    let text = |name: &str| std::fs::read_to_string(folder.path().join(name)).unwrap();
    assert!(text("film.por.srt").contains("Oi"));
    assert!(text("film-1.por2.srt").contains("Placa"));
}

#[test]
fn long_name_keeps_the_result() {
    let folder = tempfile::tempdir().unwrap();
    let short = film(folder.path());
    // As long as a name can be, with characters of two bytes.
    let path = folder.path().join(format!("a{}.mkv", "é".repeat(125)));
    std::fs::copy(short, &path).unwrap();
    let mut job = job(&path, VideoFormat::Mkv, Picture::Kept);
    job.entries[0].output.subtitles = Subtitles::Beside;
    for (used_for, count) in [(CutUse::Together, 1), (CutUse::Separate, 2)] {
        job.entries[0].clip.cuts = vec![cut(0.0, 0.4), cut(0.6, 1.0)];
        job.entries[0].output.marked.used_for = used_for;
        for _ in 0..2 {
            let converted = converted(&job);
            let (subtitles, videos): (Vec<_>, Vec<_>) =
                (converted.outputs.iter()).partition(|path| path.extension().unwrap() == "srt");
            assert_eq!(videos.len(), count);
            for subtitle in subtitles {
                let begins = |video: &&PathBuf| {
                    let stem = video.file_stem().unwrap().to_str().unwrap();
                    subtitle.to_str().unwrap().contains(&format!("/{stem}."))
                };
                assert!(videos.iter().any(begins), "{subtitle:?} {videos:?}");
            }
        }
    }
}

#[test]
fn additional_options_reach_what_they_are_for() {
    let folder = tempfile::tempdir().unwrap();
    let title = ["-metadata", "title=Old"];
    let with_sound = [&["-f", "lavfi", "-i", "sine=d=2"], &H264[..], &title].concat();
    let path = quarters(folder.path(), "plain.mp4", (160, 120), 2.0, &with_sound);
    let with = |text: &str, change: &dyn Fn(&mut VideoOutput)| {
        let mut job = job(
            &path,
            VideoFormat::Mp4,
            Picture::Encoded(encoded(PictureCodec::H264)),
        );
        job.entries[0].output.options = FfmpegOptions::parse(text).unwrap();
        change(&mut job.entries[0].output);
        converted(&job)
    };
    let as_is = |_: &mut VideoOutput| {};

    let part = with(
        "-ss 0.5 -t 1 -vf hflip -pix_fmt yuv444p -ac 1 -metadata title='My film'",
        &as_is,
    );
    assert!(part.is_complete && !part.replaces_source());
    let report = probe(&part.outputs[0]);
    let seconds = report["format"]["duration"].as_str().unwrap();
    assert!(
        (seconds.parse::<f64>().unwrap() - 1.0).abs() < 0.05,
        "{seconds}"
    );
    assert_eq!(report["format"]["tags"]["title"], "My film");
    let streams = report["streams"].as_array().unwrap();
    assert_eq!(streams[0]["pix_fmt"], "yuv444p");
    assert_eq!(streams[1]["channels"], 1);
    assert_eq!(seen(&part.outputs[0]).0, "GRWB");

    let whole = with("-crf 40 -b:a 48k -af loudnorm", &as_is);
    assert!(whole.is_complete && whole.replaces_source());
    assert!(whole.sizes[0] < with("-crf 10", &as_is).sizes[0]);

    let kept = with("-crf 40", &|output| output.picture = Picture::Kept);
    assert_eq!(kept.encoded_by, None);
    assert!(kept.is_complete, "an option without a use is no damage");

    let limited = with("-crf 1", &|output| {
        output.limit = Some(SizeLimit {
            bytes: 100_000,
            fitting: Fitting::Detail,
        });
    });
    assert!(limited.sizes[0] <= 100_000);
    assert!(with("-an", &as_is).losses.contains(&Loss::Sound));
    let bare = with("-map_metadata -1", &|output| output.picture = Picture::Kept);
    let tags = probe(&bare.outputs[0])["format"]["tags"].clone();
    assert!(tags["major_brand"].is_string() && tags["title"].is_null());
}

/// The options for an encoder win over those for all, and those typed win over
/// both.
#[test]
fn a_preset_reaches_the_encoder() {
    let folder = tempfile::tempdir().unwrap();
    let with_sound = [&["-f", "lavfi", "-i", "sine=d=2"], &H264[..]].concat();
    let path = quarters(folder.path(), "plain.mp4", (160, 120), 2.0, &with_sound);
    let preset = Preset::parse(
        r#"
        [preset]
        name = "Old phones"
        [video]
        pixel_format = "yuv422p"
        [audio]
        sample_rate = 22050
        [ffmpeg]
        output_options = "-g 10 -bf 0"
        [encoder.libx264]
        args = ["-profile:v", "high422", "-level:v", "5.1", "-bf", "3", "-crf", "20"]
        [encoder.libx265]
        args = ["-preset", "nonsense"]
    "#,
    )
    .unwrap();
    let mut job = job(
        &path,
        VideoFormat::Mp4,
        Picture::Encoded(encoded(PictureCodec::H264)),
    );
    let output = &mut job.entries[0].output;
    output.sound = Sound::Encoded(SoundEncoding {
        codec: SoundCodec::Aac,
        bitrate: None,
        channels: None,
    });
    output.options = FfmpegOptions::parse("-crf 40").unwrap();
    preset.add_to(output);
    let made = converted(&job);
    let report = probe(&made.outputs[0]);
    let picture = &tracks(&report, "video")[0];
    assert_eq!(picture["profile"], "High 4:2:2");
    assert_eq!(
        (&picture["level"], &picture["pix_fmt"]),
        (&51.into(), &"yuv422p".into())
    );
    assert!(picture["has_b_frames"].as_i64() > Some(0), "of the encoder");
    assert_eq!(tracks(&report, "audio")[0]["sample_rate"], "22050");
    let file = std::fs::read(&made.outputs[0]).unwrap();
    let has = |text: &str| file.windows(text.len()).any(|part| part == text.as_bytes());
    assert!(has("keyint=10 ") && has("bframes=3 "));
    assert!(has("crf=40.0"), "as typed");
}

/// Guards: recovery: the original outlives files that hold a small part of it.
#[test]
fn subtitles_come_out_alone() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path());
    let mut job = job(&path, VideoFormat::Mp4, Picture::Kept);
    job.entries[0].output.subtitles = Subtitles::Alone;
    let source = VideoSource::open(&path, &Cancel::default()).unwrap();
    let outlook = job.entries[0].outlook(from_ref(&source)).unwrap();
    assert_eq!(outlook.subtitle_files, 2);

    let made = converted(&job);
    assert_eq!(made.videos().count(), 0);
    assert_eq!(made.losses, BTreeSet::from([Loss::SubtitleStyle(4)]));
    assert!(!leaves(&path, &made));
    let files = ["film.mkv", "film.por.srt", "film.por2.srt"];
    assert_eq!(names(folder.path()), files);

    job.entries[0].clip.cuts = vec![Cut {
        start: 0.4,
        stop: 1.0,
    }];
    let text = std::fs::read_to_string(output(&job)).unwrap();
    assert!(text.contains("00:00:00,000 --> 00:00:00,500"), "{text}");

    let silent = quarters(folder.path(), "plain.mp4", (160, 120), 0.2, &H264);
    job.entries[0].clip.cuts.clear();
    job.entries[0].clip.path = silent;
    assert!(refusal(&job).contains("no subtitles"));
}

#[test]
fn a_recording_keeps_its_date_and_place() {
    let folder = tempfile::tempdir().unwrap();
    let tags = [
        "-metadata",
        "creation_time=2026-05-04T03:02:01Z",
        "-metadata",
        "location=-23.5505-046.6333/",
    ];
    let options = [&H264[..], &tags].concat();
    let path = quarters(folder.path(), "phone.mp4", (160, 120), 0.5, &options);
    for picture in [Picture::Kept, Picture::Encoded(encoded(PictureCodec::H264))] {
        let report = probe(&output(&job(&path, VideoFormat::Mp4, picture)));
        let tags = &report["format"]["tags"];
        assert_eq!(tags["creation_time"], "2026-05-04T03:02:01.000000Z");
        assert_eq!(tags["location"], "-23.5505-046.6333/");
    }
}

#[test]
fn the_place_an_iphone_writes_is_kept() {
    let folder = tempfile::tempdir().unwrap();
    let place = "com.apple.quicktime.location.ISO6709=-23.5505-046.6333/";
    let tags = ["-movflags", "use_metadata_tags", "-metadata", place];
    let options = [&H264[..], &tags].concat();
    let path = quarters(folder.path(), "phone.mov", (160, 120), 0.2, &options);
    let report = probe(&output(&job(&path, VideoFormat::Mp4, Picture::Kept)));
    let written = &report["format"]["tags"]["location"];
    assert!(written.as_str().unwrap().starts_with("-23.5505-046.6333"));
}

/// The HEVC film `path` as Dolby Vision `profile`, whose picture without it is
/// of the kind `other`: FFmpeg copies the box that says so, but cannot make it.
fn mark_dolby_vision(path: &Path, profile: u8, other: u8) {
    let mut file = std::fs::read(path).unwrap();
    let find = |file: &[u8], name: &[u8; 4]| {
        let places = file.array_windows().rposition(|window| window == name);
        places.unwrap() - 4
    };
    let place = find(&file, b"hvcC");
    for name in [
        b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"hvc1",
    ] {
        let start = find(&file[..place], name);
        let size = file[start..start + 4].first_chunk_mut::<4>().unwrap();
        *size = (u32::from_be_bytes(*size) + 32).to_be_bytes();
    }
    // Version 1.0, level 4, with its data in the one track of the picture.
    let mut mark = [0; 32];
    mark[3] = 32;
    mark[4..8].copy_from_slice(if profile > 7 { b"dvvC" } else { b"dvcC" });
    mark[8..13].copy_from_slice(&[1, 0, profile << 1, 4 << 3 | 0b101, other << 4]);
    file.splice(place..place, mark);
    std::fs::write(path, file).unwrap();
}

#[test]
fn dolby_vision_is_copied_and_never_lost_in_silence() {
    let folder = tempfile::tempdir().unwrap();
    let hevc = ["-c:v", "libx265", "-x265-params", "log-level=error"];
    let options = [&hevc[..], &["-pix_fmt", "yuv420p10le", "-tag:v", "hvc1"]].concat();
    for (profile, other, tag) in [(8, 4, "hvc1"), (5, 0, "dvh1")] {
        let path = quarters(folder.path(), "phone.mov", (160, 120), 0.2, &options);
        mark_dolby_vision(&path, profile, other);
        let copied = converted(&job(&path, VideoFormat::Mp4, Picture::Kept));
        assert_eq!(copied.losses, BTreeSet::new());
        let copied = picture(&copied.outputs[0]);
        assert_eq!(copied["codec_tag_string"], tag);
        assert_eq!(copied["side_data_list"][0]["dv_profile"], profile);

        let encoding = Picture::Encoded(encoded(PictureCodec::Hevc));
        let encoded = outcome(&job(&path, VideoFormat::Mp4, encoding));
        if other == 0 {
            let refusal = encoded.unwrap_err().to_string();
            assert!(refusal.contains("only in Dolby Vision"), "{refusal}");
        } else {
            let losses = encoded.unwrap().losses;
            assert_eq!(losses, BTreeSet::from([Loss::SceneBrightness]));
        }
    }
}

#[test]
fn every_offered_pair_of_format_and_codec_is_written() {
    let folder = tempfile::tempdir().unwrap();
    let options = [
        &["-f", "lavfi", "-i", "sine=d=0.4"][..],
        &H264,
        &["-c:a", "aac"],
    ]
    .concat();
    let path = quarters(folder.path(), "clip.mkv", (128, 96), 0.4, &options);
    let codecs = [
        (PictureCodec::H264, "h264"),
        (PictureCodec::Hevc, "hevc"),
        (PictureCodec::Av1, "av1"),
        (PictureCodec::Vp9, "vp9"),
        (PictureCodec::ProRes, "prores"),
    ];
    let sounds = [
        (SoundCodec::Aac, "aac"),
        (SoundCodec::Opus, "opus"),
        (SoundCodec::Ac3, "ac3"),
    ];
    for format in FORMATS {
        let mut held = 0;
        for (codec, name) in codecs {
            for (sound_codec, sound_name) in sounds {
                let mut job = job(&path, format, Picture::Encoded(encoded(codec)));
                job.entries[0].output.sound = sound(sound_codec);
                if !format.takes(codec) || !format.takes_sound(sound_codec) {
                    assert!(refusal(&job).contains("format cannot hold"));
                    continue;
                }
                held += 1;
                let output = output(&job);
                let report = probe(&output);
                assert_eq!(tracks(&report, "video")[0]["codec_name"], name);
                assert_eq!(tracks(&report, "audio")[0]["codec_name"], sound_name);
                assert_eq!(seen(&output).0, "RGBW", "{output:?} {name}");
            }
        }
        assert!(held > 0);
    }
}

#[test]
fn turns_and_mirrors_show_the_right_corners() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "plain.mp4", (160, 120), 0.2, &H264);
    // As a phone held upright writes it.
    let upright = folder.path().join("upright.mp4");
    let source = path.to_str().unwrap();
    ffmpeg(
        &["-display_rotation:v", "90", "-i", source, "-c", "copy"],
        &upright,
    );
    assert_eq!(seen(&upright).0, "GWRB");
    let cases = [
        (&path, Turn::None, "RGBW", "GRWB"),
        (&path, Turn::Right, "BRWG", "RBGW"),
        (&path, Turn::Half, "WBGR", "BWRG"),
        (&path, Turn::Left, "GWRB", "WGBR"),
        (&upright, Turn::None, "GWRB", "WGBR"),
        (&upright, Turn::Right, "RGBW", "GRWB"),
        (&upright, Turn::Half, "BRWG", "RBGW"),
    ];
    for (path, turn, plain, mirrored) in cases {
        let mut job = job(path, VideoFormat::Mp4, Picture::Kept);
        job.entries[0].clip.turn = turn;
        assert_eq!(seen(&output(&job)).0, plain, "copied, {turn:?}");
        job.entries[0].output.picture = Picture::Encoded(encoded(PictureCodec::H264));
        let output_path = output(&job);
        assert_eq!(seen(&output_path).0, plain, "{turn:?}");
        let marks = picture(&output_path);
        assert!(marks["side_data_list"].is_null(), "{marks}");
        job.entries[0].clip.is_mirrored = true;
        assert_eq!(seen(&output(&job)).0, mirrored, "mirrored, {turn:?}");
        job.entries[0].output.picture = Picture::Kept;
        let kept = converted(&job);
        assert_eq!(seen(&kept.outputs[0]).0, mirrored, "copied, {turn:?}");
        assert!(kept.losses.contains(&Loss::PictureAsItWas));
    }
}

#[test]
fn mirrored_picture_turns_as_shown() {
    let folder = tempfile::tempdir().unwrap();
    let options = [&H264[..], &["-g", "5"]].concat();
    let plain = quarters(folder.path(), "plain.mp4", (160, 120), 1.0, &options);
    for (degrees, shown) in [
        ("0", "GRWB"),
        ("90", "WGBR"),
        ("180", "BWRG"),
        ("270", "RBGW"),
    ] {
        let path = folder.path().join(format!("mirrored-{degrees}.mp4"));
        let marks = ["-display_rotation:v", degrees, "-display_hflip:v", "-i"];
        let copied = [plain.to_str().unwrap(), "-c", "copy"];
        ffmpeg(&[&marks[..], &copied].concat(), &path);
        assert_eq!(seen(&path).0, shown);
        for (turn, corners) in [
            (Turn::Right, [2, 0, 3, 1]),
            (Turn::Half, [3, 2, 1, 0]),
            (Turn::Left, [1, 3, 0, 2]),
        ] {
            let turned: String = corners.map(|corner| &shown[corner..=corner]).concat();
            for (format, cuts) in [
                (VideoFormat::Mp4, vec![]),
                (VideoFormat::Mp4, vec![cut(0.28, 0.8)]),
                (VideoFormat::Mkv, vec![]),
            ] {
                let is_plain = format == VideoFormat::Mp4 && cuts.is_empty();
                if turn != Turn::Right && !is_plain {
                    continue;
                }
                let mut job = job(&path, format, Picture::Kept);
                job.entries[0].clip.turn = turn;
                job.entries[0].clip.cuts = cuts;
                let kept = converted(&job);
                let found = seen(&kept.outputs[0]).0;
                assert_eq!(found, turned, "{degrees} {turn:?} {format:?}");
                // Players know no mirrored picture in Matroska.
                let is_encoded = kept.losses.contains(&Loss::PictureAsItWas);
                assert_eq!(is_encoded, format == VideoFormat::Mkv);
            }
        }
    }
}

#[test]
fn a_crop_is_of_the_picture_as_shown() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "plain.mp4", (160, 120), 0.2, &H264);
    let upright = folder.path().join("upright.mp4");
    let source = path.to_str().unwrap();
    ffmpeg(
        &["-display_rotation:v", "90", "-i", source, "-c", "copy"],
        &upright,
    );
    let crop = |left, top, width, height| Crop {
        left,
        top,
        width,
        height,
    };
    let cases = [
        (&path, crop(80, 0, 80, 60), "GGGG", (80, 60)),
        (&path, crop(81, 1, 41, 33), "GGGG", (40, 32)),
        (&path, crop(0, 60, 160, 60), "BWBW", (160, 60)),
        (&upright, crop(60, 0, 60, 80), "WWWW", (60, 80)),
    ];
    for (path, crop, colors, size) in cases {
        let encoding = Picture::Encoded(encoded(PictureCodec::H264));
        let mut job = job(path, VideoFormat::Mkv, encoding);
        job.entries[0].clip.crop = Some(crop);
        assert_eq!(seen(&output(&job)), (colors.to_owned(), size), "{crop:?}");
    }
    let outside = [
        crop(80, 0, 81, 60),
        crop(0, 0, 1, 60),
        crop(u32::MAX, 0, 2, 2),
    ];
    for crop in outside {
        let encoding = Picture::Encoded(encoded(PictureCodec::H264));
        let mut job = job(&path, VideoFormat::Mkv, encoding);
        job.entries[0].clip.crop = Some(crop);
        assert!(refusal(&job).contains("crop does not fit"), "{crop:?}");
    }
}

#[test]
fn a_picture_shrinks_to_fit_and_never_grows() {
    let folder = tempfile::tempdir().unwrap();
    let wide = ["-vf", "setsar=2/1"];
    let whole_color = ["-c:v", "libx264", "-pix_fmt", "yuv444p"];
    let cases = [
        (
            (320, 180),
            &H264[..],
            &[][..],
            Some((160, 90)),
            (160, 90),
            "1:1",
        ),
        ((180, 320), &H264, &[], Some((160, 90)), (90, 160), "1:1"),
        ((160, 90), &H264, &[], Some((1920, 1080)), (160, 90), "1:1"),
        (
            (320, 180),
            &H264,
            &[],
            Some((214, 120)),
            (212, 120),
            "160:159",
        ),
        ((160, 120), &H264, &wide, Some((80, 80)), (80, 60), "2:1"),
        ((160, 120), &H264, &wide, None, (160, 120), "2:1"),
        ((161, 91), &whole_color, &[], None, (160, 90), "1:1"),
    ];
    for (size, options, filter, fit, expected, pixel) in cases {
        let options = [options, filter].concat();
        let path = quarters(folder.path(), "clip.mkv", size, 0.2, &options);
        let encoding = PictureEncoding {
            fit,
            ..encoded(PictureCodec::H264)
        };
        let output = output(&job(&path, VideoFormat::Mp4, Picture::Encoded(encoding)));
        let picture = picture(&output);
        assert_eq!(picture["width"], expected.0, "{size:?}");
        assert_eq!(picture["height"], expected.1, "{size:?}");
        let written = picture["sample_aspect_ratio"].as_str().unwrap_or("1:1");
        assert_eq!(written, pixel, "{size:?}");
        assert_eq!(seen(&output).0, "RGBW");
    }
}

#[test]
fn colors_stay_the_same_from_any_source() {
    let folder = tempfile::tempdir().unwrap();
    // Players take a large picture that does not name its colors for BT.709.
    let unnamed =
        "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setparams=colorspace=unknown";
    let large = ["-vf", unnamed, "-c:v", "libx264"];
    // As some programs mark ProRes 4444, though it is not red, green and blue.
    let marked = "scale=out_color_matrix=bt709:out_range=tv,format=yuva444p10le,\
                  setparams=colorspace=gbr";
    let marked = ["-vf", marked, "-c:v", "prores_ks", "-profile:v", "4444"];
    let full = ["-c:v", "mjpeg", "-q:v", "2", "-pix_fmt", "yuvj420p"];
    let rgb = ["-c:v", "ffv1", "-pix_fmt", "bgr0"];
    let small = (160, 120);
    let cases = [
        ("full.mov", small, &full[..], None, Value::from("bt470bg")),
        ("rgb.mkv", small, &rgb, None, Value::from("bt709")),
        ("4444.mov", small, &marked, None, Value::from("bt709")),
        ("small.mkv", small, &H264, None, Value::Null),
        ("less.mkv", small, &H264, Some((80, 60)), Value::Null),
        (
            "large.mkv",
            (1280, 720),
            &large,
            Some((320, 180)),
            Value::from("bt709"),
        ),
    ];
    for (name, size, options, fit, matrix) in cases {
        let path = quarters(folder.path(), name, size, 0.08, options);
        for codec in [PictureCodec::H264, PictureCodec::Hevc] {
            let encoding = PictureEncoding {
                fit,
                ..encoded(codec)
            };
            let output = output(&job(&path, VideoFormat::Mkv, Picture::Encoded(encoding)));
            assert_eq!(seen(&output).0, "RGBW", "{name}");
            assert_eq!(picture(&output)["color_space"], matrix, "{name}");
        }
    }
}

/// A picture in HDR10, with the light levels of its film.
fn high_range(folder: &Path) -> PathBuf {
    let levels = "log-level=error:hdr10=1:max-cll=1000,400:\
                  master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50)";
    let named = "format=yuv420p10le,\
                 setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc:range=tv";
    let options = ["-vf", named, "-c:v", "libx265", "-x265-params", levels];
    quarters(folder, "high.mkv", (160, 120), 0.2, &options)
}

#[test]
fn a_missing_card_leaves_it_to_the_processor() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "film.mkv", (160, 120), 0.08, &H264);
    let mut job = job(
        &path,
        VideoFormat::Mp4,
        Picture::Encoded(encoded(PictureCodec::H264)),
    );
    job.entries[0].output.encoder = Encoder::Card("/dev/dri/none".into());
    let converted = converted(&job);
    assert_eq!(converted.encoded_by, Some(EncodedBy::Processor));
    assert_eq!(seen(&converted.outputs[0]).0, "RGBW");
}

#[test]
#[ignore = "needs a video card that encodes"]
fn a_card_shows_the_same_picture() {
    let folder = tempfile::tempdir().unwrap();
    let size = (640, 480);
    let plain = quarters(folder.path(), "plain.mkv", size, 0.4, &H264);
    let full = ["-c:v", "mjpeg", "-q:v", "2", "-pix_fmt", "yuvj420p"];
    let full = quarters(folder.path(), "full.mov", size, 0.4, &full);
    let deep = ["-c:v", "libx265", "-pix_fmt", "yuv420p10le"];
    let deep = quarters(folder.path(), "deep.mkv", size, 0.4, &deep);
    let phone = |name: &str, more: &[&str]| {
        let path = folder.path().join(name);
        let input = ["-i", plain.to_str().unwrap(), "-c", "copy"];
        ffmpeg(
            &[&["-display_rotation:v", "90"], more, &input].concat(),
            &path,
        );
        path
    };
    let turned = phone("turned.mp4", &[]);
    let mirrored = phone("mirrored.mp4", &["-display_hflip:v"]);
    assert_eq!((&*seen(&turned).0, &*seen(&mirrored).0), ("GWRB", "WGBR"));
    let entry = |path: &Path| {
        let mut job = job(path, VideoFormat::Mp4, Picture::Kept);
        job.entries[0].output.encoder = Encoder::Automatic;
        job.entries.remove(0)
    };
    let changed = |path: &Path, change: fn(&mut Clip)| {
        let mut entry = entry(path);
        change(&mut entry.clip);
        entry
    };
    let cases = [
        (entry(&plain), None, "RGBW"),
        (entry(&turned), None, "GWRB"),
        (entry(&mirrored), Some((240, 320)), "WGBR"),
        (
            changed(&turned, |clip| clip.turn = Turn::Right),
            Some((320, 240)),
            "RGBW",
        ),
        (entry(&full), None, "RGBW"),
        (entry(&deep), Some((320, 240)), "RGBW"),
        (
            changed(&plain, |clip| clip.turn = Turn::Right),
            None,
            "BRWG",
        ),
        (
            changed(&plain, |clip| clip.is_mirrored = true),
            Some((320, 240)),
            "GRWB",
        ),
        (
            changed(&plain, |clip| {
                clip.crop = Some(Crop {
                    left: 0,
                    top: 240,
                    width: 640,
                    height: 240,
                });
            }),
            None,
            "BWBW",
        ),
    ];
    let mut by_card = Vec::new();
    for codec in [
        PictureCodec::H264,
        PictureCodec::Hevc,
        PictureCodec::Vp9,
        PictureCodec::Av1,
    ] {
        for (entry, fit, corners) in &cases {
            let encoding = PictureEncoding {
                fit: *fit,
                ..encoded(codec)
            };
            let mut entry = entry.clone();
            entry.output.picture = Picture::Encoded(encoding);
            let job = VideoJob {
                entries: vec![entry.clone()],
                finds_damage: false,
            };
            let converted = converted(&job);
            let output = &converted.outputs[0];
            assert_eq!(seen(output).0, *corners, "{codec:?} {entry:?}");
            assert_eq!(frames(output), 10, "{codec:?} {entry:?}");
            assert!(picture(output)["side_data_list"].is_null(), "{entry:?}");
            match converted.encoded_by {
                Some(EncodedBy::Card) => by_card.push(codec),
                by => assert_eq!(by, Some(EncodedBy::Processor), "{codec:?} {entry:?}"),
            }
            let headers = match codec {
                PictureCodec::H264 => "7-8",
                PictureCodec::Hevc => "32-34",
                _ => continue,
            };
            // Some players read only the headers of the file.
            let bare = folder.path().join("bare.mp4");
            let remove = format!("filter_units=remove_types={headers}");
            let input = output.to_str().unwrap();
            let options = ["-map", "0:v", "-c", "copy", "-bsf:v", &remove];
            ffmpeg(&[&["-i", input][..], &options].concat(), &bare);
            assert_eq!(seen(&bare).0, *corners, "{codec:?} {entry:?}");
        }
    }
    by_card.dedup();
    assert!(by_card.contains(&PictureCodec::H264), "{by_card:?}");
}

fn frame_data(path: &Path) -> String {
    let arguments = [
        "-show_frames",
        "-read_intervals",
        "%+#1",
        "-select_streams",
        "v:0",
    ];
    tools::probe(path, &arguments).to_string()
}

#[test]
fn high_range_stays_or_becomes_standard() {
    let folder = tempfile::tempdir().unwrap();
    let path = high_range(folder.path());
    let source = VideoSource::open(&path, &Cancel::default()).unwrap();
    assert!(source.has_high_range());
    for (codec, transfer, is_lost) in [
        (PictureCodec::H264, "bt709", true),
        (PictureCodec::Vp9, "bt709", true),
        (PictureCodec::Hevc, "smpte2084", false),
        (PictureCodec::Av1, "smpte2084", false),
    ] {
        let encoding = PictureEncoding {
            fit: Some((80, 60)),
            ..encoded(codec)
        };
        let converted = converted(&job(&path, VideoFormat::Mkv, Picture::Encoded(encoding)));
        let losses = converted.losses.contains(&Loss::HighDynamicRange);
        assert_eq!(losses, is_lost, "{codec:?}");
        let output = &converted.outputs[0];
        assert_eq!(picture(output)["color_transfer"], transfer, "{codec:?}");
        let has_levels = frame_data(output).contains("Mastering display");
        assert_eq!(has_levels, !is_lost, "{codec:?}");
    }
}

#[test]
fn a_brightness_told_by_the_person_is_written() {
    let folder = tempfile::tempdir().unwrap();
    let options = ["-c:v", "libx264", "-pix_fmt", "yuv420p10le"];
    let path = quarters(folder.path(), "unnamed.mkv", (160, 120), 0.2, &options);
    let hevc = Picture::Encoded(encoded(PictureCodec::Hevc));
    let mut job = job(&path, VideoFormat::Mkv, hevc);
    job.entries[0].clip.brightness = Brightness::Hlg;
    let picture = picture(&output(&job));
    assert_eq!(picture["color_transfer"], "arib-std-b67");
    assert_eq!(picture["color_primaries"], "bt2020");
}

#[test]
fn h265_has_the_depth_of_its_source() {
    let folder = tempfile::tempdir().unwrap();
    for (pixels, profile) in [("yuv420p", "Main"), ("yuv420p10le", "Main 10")] {
        let options = ["-c:v", "libx264", "-pix_fmt", pixels];
        let path = quarters(folder.path(), "film.mkv", (160, 120), 0.2, &options);
        let hevc = Picture::Encoded(encoded(PictureCodec::Hevc));
        let picture = picture(&output(&job(&path, VideoFormat::Mp4, hevc)));
        assert_eq!(
            (&picture["profile"], &picture["pix_fmt"]),
            (&profile.into(), &pixels.into())
        );
    }
}

fn frames(path: &Path) -> u32 {
    let arguments = ["-count_frames", "-select_streams", "v:0", "-show_streams"];
    let report = tools::probe(path, &arguments);
    let count = report["streams"][0]["nb_read_frames"].as_str();
    count.unwrap().parse().unwrap()
}

#[test]
fn the_rate_changes_and_the_length_does_not() {
    let folder = tempfile::tempdir().unwrap();
    let options = [&["-r", "30"][..], &H264].concat();
    let path = quarters(folder.path(), "clip.mp4", (160, 120), 2.0, &options);
    assert_eq!(frames(&path), 60);
    for (wanted, count) in [(None, 60), (Some(15), 30), (Some(60), 120), (Some(30), 60)] {
        let encoding = PictureEncoding {
            rate: wanted.map(|frames| FrameRate { frames, seconds: 1 }),
            ..encoded(PictureCodec::H264)
        };
        let output = output(&job(&path, VideoFormat::Mp4, Picture::Encoded(encoding)));
        assert!(frames(&output).abs_diff(count) <= 1, "{wanted:?}");
        let source = VideoSource::open(&output, &Cancel::default()).unwrap();
        assert!((source.seconds().unwrap() - 2.0).abs() < 0.1, "{wanted:?}");
    }
}

#[test]
fn interlaced_pictures_become_whole_ones() {
    let folder = tempfile::tempdir().unwrap();
    let options = [&["-vf", "setfield=tff", "-x264-params", "tff=1"][..], &H264].concat();
    let path = quarters(folder.path(), "broadcast.ts", (160, 120), 0.4, &options);
    assert_eq!(picture(&path)["field_order"], "tt");
    let encoding = Picture::Encoded(encoded(PictureCodec::H264));
    let output = output(&job(&path, VideoFormat::Mp4, encoding));
    assert_eq!(picture(&output)["field_order"], "progressive");
}

/// A clip whose sound is `source`, of FFmpeg's `lavfi`, in `codec`.
fn with_sound(folder: &Path, name: &str, source: &str, codec: &str) -> PathBuf {
    let options = [&["-f", "lavfi", "-i", source][..], &H264, &["-c:a", codec]].concat();
    quarters(folder, name, (160, 120), 0.6, &options)
}

#[test]
fn sound_is_copied_or_told_as_lost() {
    let folder = tempfile::tempdir().unwrap();
    let recorder = with_sound(folder.path(), "camera.mov", "sine=d=0.6", "pcm_s16le");
    let disc = "sine=r=48000:d=0.6,aformat=channel_layouts=stereo";
    let disc = with_sound(folder.path(), "disc.m2ts", disc, "pcm_bluray");
    let slow = "sine=r=11025:d=0.6";
    let slow = with_sound(folder.path(), "old.avi", slow, "libmp3lame");
    let cases = [
        (&recorder, VideoFormat::Mov, "pcm_s16le", None),
        (&recorder, VideoFormat::Mkv, "pcm_s16le", None),
        (
            &recorder,
            VideoFormat::Mp4,
            "aac",
            Some(Loss::SoundAsItWas(1)),
        ),
        (&slow, VideoFormat::Mp4, "aac", Some(Loss::SoundAsItWas(1))),
        (&slow, VideoFormat::Mkv, "mp3", None),
        (&disc, VideoFormat::Mkv, "flac", None),
    ];
    for (path, format, codec, loss) in cases {
        let converted = converted(&job(path, format, Picture::Kept));
        assert_eq!(converted.losses, loss.into_iter().collect(), "{format:?}");
        let report = probe(&converted.outputs[0]);
        assert_eq!(codecs(&report, "audio"), [codec], "{path:?} {format:?}");
    }
    let mut silent = job(&recorder, VideoFormat::Mp4, Picture::Kept);
    silent.entries[0].output.sound = Sound::None;
    let silent = converted(&silent);
    assert_eq!(silent.losses, BTreeSet::from([Loss::Sound]));
    assert!(codecs(&probe(&silent.outputs[0]), "audio").is_empty());
}

#[test]
fn a_source_changed_since_opened_is_read_again() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "clip.mp4", (320, 240), 0.5, &H264);
    let opened = VideoSource::open(&path, &Cancel::default()).unwrap();
    assert_eq!(
        with_sound(folder.path(), "clip.mp4", "sine=d=0.5", "aac"),
        path
    );

    let job = job(
        &path,
        VideoFormat::Mkv,
        Picture::Encoded(encoded(PictureCodec::H264)),
    );
    let made = convert_videos(&job, Some(opened), &Cancel::default(), &|_| {});
    let made = &made[0].as_ref().unwrap().outputs[0];
    assert_eq!(codecs(&probe(made), "audio"), ["aac"]);
}

#[test]
fn a_still_stands_as_the_video_does() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "plain.mp4", (320, 240), 1.0, &H264);
    let upright = folder.path().join("upright.mp4");
    let turned = ["-display_rotation:v", "90", "-i", path.to_str().unwrap()];
    ffmpeg(&[&turned[..], &["-c", "copy"]].concat(), &upright);
    let photo = ["-frames:v", "1", "-q:v", "2"];
    let photo = quarters(folder.path(), "photo.jpg", (1600, 1200), 1.0, &photo);
    for (path, longest, seen_as) in [
        (&path, 160, ("RGBW", (160, 120))),
        (&upright, 200, ("GWRB", (150, 200))),
        (&photo, 160, ("RGBW", (160, 120))),
    ] {
        let source = VideoSource::open(path, &Cancel::default()).unwrap();
        let still = folder.path().join("still.png");
        let bytes = source.still(longest, &[], &Cancel::default()).unwrap();
        std::fs::write(&still, bytes).unwrap();
        let (colors, size) = seen(&still);
        assert_eq!((&*colors, size), seen_as);
    }
}

#[test]
fn a_still_is_from_what_stays() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("two.mp4");
    let picture = "color=red:s=64x64:d=6[a];color=blue:s=64x64:d=4[b];[a][b]concat";
    let made = ["-filter_complex", picture, "-c:v", "libx264", "-g", "999"];
    ffmpeg(&made, &path);
    let source = VideoSource::open(&path, &Cancel::default()).unwrap();
    let cut = |start, stop| Cut { start, stop };
    for (kept, seen_as) in [
        (vec![], "red"),
        (vec![cut(6.5, 8.0)], "blue"),
        (vec![cut(7.0, 8.0), cut(1.0, 2.0)], "blue"),
        (vec![cut(1.0, 1.2), cut(6.5, 8.0)], "blue"),
    ] {
        let still = folder.path().join("still.png");
        let bytes = source.still(64, &kept, &Cancel::default()).unwrap();
        std::fs::write(&still, bytes).unwrap();
        let ([[red, _, blue], ..], _) = middles(&still);
        let color = if red > blue { "red" } else { "blue" };
        assert_eq!(color, seen_as, "{kept:?}");
    }
}

#[test]
fn black_borders_are_found() {
    let folder = tempfile::tempdir().unwrap();
    let found = |filter: &str| {
        let options = [&["-vf", filter], &H264[..]].concat();
        let path = quarters(folder.path(), "film.mp4", (320, 240), 4.0, &options);
        let turned = folder.path().join("turned.mp4");
        let rotated = ["-display_rotation", "90", "-i", path.to_str().unwrap()];
        ffmpeg(&[&rotated[..], &["-c", "copy"]].concat(), &turned);
        [path, turned].map(|path| {
            let source = VideoSource::open(&path, &Cancel::default()).unwrap();
            source.without_borders(&Cancel::default()).unwrap()
        })
    };
    let crop = |left, top, width, height| {
        Some(Crop {
            left,
            top,
            width,
            height,
        })
    };
    // It begins and ends black, which shows no border.
    let film = "pad=320:360:0:60:black,fade=d=1:color=black,fade=out:st=3:d=1";
    let films = found(film);
    assert_eq!(films, [crop(0, 60, 320, 240), crop(60, 0, 240, 320)]);
    let pillars = found("pad=400:240:48:0:black");
    assert_eq!(pillars, [crop(48, 0, 320, 240), crop(0, 32, 240, 320)]);
    for none in ["null", "pad=320:248:0:4:black", "drawbox=t=fill:c=black"] {
        assert_eq!(found(none), [None, None], "{none}");
    }
}

/// AVI has no times, and pictures shown in another order than stored begin late.
#[test]
fn an_avi_keeps_its_picture_with_its_sound() {
    let folder = tempfile::tempdir().unwrap();
    let sound = ["-f", "lavfi", "-i", "sine=d=2", "-c:a", "mp3"];
    let options = [&sound[..], &["-c:v", "mpeg4", "-q:v", "2", "-bf", "2"]].concat();
    let path = quarters(folder.path(), "camera.avi", (640, 360), 2.0, &options);
    let picture_as = Picture::Encoded(encoded(PictureCodec::H264));
    let whole = job(&path, VideoFormat::Mp4, picture_as);
    let apart = limited(whole.clone(), 60_000, Fitting::Detail);
    for job in [whole, apart] {
        let begins = picture(&output(&job))["start_time"].clone();
        assert_eq!(begins, "0.040000");
    }
}

#[test]
fn surround_sound_keeps_its_channels() {
    let folder = tempfile::tempdir().unwrap();
    let surround = "sine=r=48000:d=0.6,aformat=channel_layouts=5.1(side)";
    let path = with_sound(folder.path(), "disc.mkv", surround, "ac3");
    for (channels, count) in [(None, 6), (Some(Channels::Stereo), 2)] {
        let vp9 = Picture::Encoded(encoded(PictureCodec::Vp9));
        let mut job = job(&path, VideoFormat::Webm, vp9);
        job.entries[0].output.sound = Sound::Encoded(SoundEncoding {
            codec: SoundCodec::Opus,
            bitrate: None,
            channels,
        });
        let report = probe(&output(&job));
        assert_eq!(tracks(&report, "audio")[0]["channels"], count);
    }
}

#[test]
fn a_damaged_video_keeps_its_original() {
    let folder = tempfile::tempdir().unwrap();
    let options = [&["-g", "10", "-movflags", "+faststart"][..], &H264].concat();
    let path = quarters(folder.path(), "cut.mp4", (320, 240), 4.0, &options);
    let whole = std::fs::read(&path).unwrap();
    std::fs::write(&path, &whole[..whole.len() * 3 / 4]).unwrap();
    let encoding = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&path, VideoFormat::Mkv, encoding);
    job.finds_damage = true;
    let converted = converted(&job);
    assert!(!converted.is_complete && !leaves(&path, &converted));
}

/// Bad reception: what decodes with a gap can be refused by the new file.
#[test]
fn damaged_sound_is_encoded_where_a_copy_fails() {
    let folder = tempfile::tempdir().unwrap();
    let options = ["-c:a", "aac", "-ac", "1"];
    let path = counted(folder.path(), "news.ts", 4.0, 4.0, &options);
    let mut data = std::fs::read(&path).unwrap();
    let packets = data.as_chunks_mut::<188>().0;
    let late = packets.len() / 2;
    // The second stream, after the picture.
    let is_sound = |packet: &[u8; 188]| packet[1] & 0x1F == 1 && packet[2] == 1;
    let found = packets[late..].iter_mut().find_map(|packet| {
        let is_header = |bytes: &[u8]| bytes[..2] == [0xFF, 0xF1];
        let at = is_sound(packet).then(|| packet[..180].windows(2).position(is_header));
        Some((at.flatten()?, packet))
    });
    let (at, packet) = found.unwrap();
    // Several blocks with checksums, which FFmpeg does not copy into MP4.
    packet[at + 1] &= !1;
    packet[at + 6] |= 1;
    std::fs::write(&path, data).unwrap();
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let converted = converted(&job(&path, VideoFormat::Mp4, h264));
    assert_eq!(converted.losses, BTreeSet::from([Loss::SoundAsItWas(1)]));
    assert_eq!(numbers(&converted.outputs[0]).len(), 100);
}

#[test]
#[ignore = "needs a video card that encodes"]
fn a_card_hides_no_damage_from_who_deletes() {
    let folder = tempfile::tempdir().unwrap();
    let path = busy(folder.path());
    let mut data = std::fs::read(&path).unwrap();
    let middle = data.len() / 2;
    for byte in &mut data[middle..middle + 400] {
        *byte ^= 0x5A;
    }
    std::fs::write(&path, data).unwrap();
    let encoding = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&path, VideoFormat::Mkv, encoding);
    job.entries[0].output.encoder = Encoder::Automatic;
    job.finds_damage = true;
    let converted = converted(&job);
    assert_eq!(converted.encoded_by, Some(EncodedBy::Card));
    assert!(!converted.is_complete);
}

#[test]
fn a_cancelled_video_leaves_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("long.mkv");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=1280x720:d=20",
            "-c:v",
            "mjpeg",
        ],
        &path,
    );
    let mut encoding = encoded(PictureCodec::Av1);
    encoding.speed = Speed::Slowest;
    let job = job(&path, VideoFormat::Mkv, Picture::Encoded(encoding));
    let cancel = Cancel::default();
    let outcomes = convert_videos(&job, None, &cancel, &|_| cancel.cancel());
    assert!(matches!(outcomes[..], [Err(Error::Cancelled)]));
    assert_eq!(names(folder.path()), ["long.mkv"]);
}

#[test]
fn a_skipped_video_stops_no_other() {
    let folder = tempfile::tempdir().unwrap();
    let encoding = encoded(PictureCodec::H264);
    let mut jobs = ["first.mkv", "second.mkv", "third.mkv", "fourth.mkv"].map(|name| {
        let path = quarters(folder.path(), name, (320, 240), 2.0, &H264);
        let encoding = Picture::Encoded(PictureEncoding {
            is_forced: true,
            ..encoding
        });
        job(&path, VideoFormat::Mp4, encoding).entries.remove(0)
    });
    // Would last for as long as the test.
    let Picture::Encoded(slow) = &mut jobs[1].output.picture else {
        unreachable!()
    };
    slow.codec = PictureCodec::Av1;
    slow.speed = Speed::Slowest;
    let job = VideoJob {
        entries: jobs.to_vec(),
        finds_damage: true,
    };
    let cancel = Cancel::default();
    cancel.skip(2);
    let begun = Mutex::new(BTreeSet::new());
    let finished = Mutex::new(Vec::new());
    let outcomes = convert_videos(&job, None, &cancel, &|news| match news {
        News::Progress(one) if one.fraction == 0.0 => {
            begun.lock().unwrap().insert(one.entry);
        }
        News::Log { entry, .. } if !begun.lock().unwrap().contains(&entry) => {
            panic!("{entry} is said to wait while FFmpeg reads it")
        }
        News::Log { entry: 1, .. } => cancel.skip(1),
        News::Finished(entry, made) => finished.lock().unwrap().push((entry, made.is_ok())),
        News::Log { .. } | News::Progress(_) => {}
    });
    let is_made = outcomes.iter().map(Result::is_ok);
    assert_eq!(is_made.collect::<Vec<_>>(), [true, false, false, true]);
    assert_eq!(outcomes[1], Err(Error::Cancelled));
    let told = [(0, true), (1, false), (2, false), (3, true)];
    assert_eq!(finished.into_inner().unwrap(), told);
    assert_eq!(begun.into_inner().unwrap(), BTreeSet::from([0, 1, 3]));
    let left = [
        "first.mkv",
        "first.mp4",
        "fourth.mkv",
        "fourth.mp4",
        "second.mkv",
        "third.mkv",
    ];
    assert_eq!(names(folder.path()), left);
}

#[test]
fn a_source_that_others_need_stays() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "talk.mkv", (320, 240), 1.0, &H264);
    let link = folder.path().join("link.mkv");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let made = converted(&job(&path, VideoFormat::Mp4, Picture::Kept));
    for is_confirmed in [false, true] {
        let removal = Removal {
            needed: vec![link.clone()],
            is_confirmed,
            permanently: true,
        };
        let remove = |_: &Path| -> std::io::Result<()> { panic!("the source is needed") };
        assert!(remove_sources(&[(path.clone(), made.clone())], &removal, &remove)[0].is_kept);
    }
}

#[test]
fn a_source_with_something_left_out_stays() {
    let folder = tempfile::tempdir().unwrap();
    let crop = |entry: &mut VideoEntry| {
        entry.clip.crop = Some(Crop {
            left: 0,
            top: 20,
            width: 160,
            height: 80,
        });
    };
    type Change<'a> = &'a dyn Fn(&mut VideoEntry);
    let changes: [(&str, bool, Change<'_>); 9] = [
        ("whole", false, &|_| {}),
        ("cropped", true, &crop),
        ("borderless", false, &|entry| {
            crop(entry);
            entry.clip.is_borderless = true;
        }),
        ("delayed", true, &|entry| entry.clip.sound_delay = 0.2),
        ("filtered", true, &|entry| {
            entry.output.options = FfmpegOptions::parse("-vf trim=end=0.3").unwrap();
        }),
        ("brighter", false, &|entry| entry.clip.look.brightness = 20),
        ("black", true, &|entry| entry.clip.look.brightness = -100),
        ("mosaic", true, &|entry| {
            entry.clip.look.effects = vec![PictureEffect::Mosaic(64)];
        }),
        ("silent", true, &|entry| entry.clip.effects.volume = 0.0),
    ];
    for (name, is_kept, change) in changes {
        let path = with_sound(folder.path(), &format!("{name}.mkv"), "sine=d=0.6", "aac");
        let h264 = Picture::Encoded(encoded(PictureCodec::H264));
        let mut job = job(&path, VideoFormat::Mp4, h264);
        change(&mut job.entries[0]);
        assert_eq!(leaves(&path, &converted(&job)), !is_kept, "{name}");
    }
}

#[test]
fn a_source_of_two_videos_leaves_once() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "talk.mkv", (320, 240), 2.0, &H264);
    let mut job = job(&path, VideoFormat::Mp4, Picture::Kept);
    job.entries.push(job.entries[0].clone());
    job.entries[1].output.format = VideoFormat::Mov;
    let outcomes = convert_videos(&job, None, &Cancel::default(), &|_| {});
    let made = |outcome: Result<ConvertedVideo, Error>| (path.clone(), outcome.unwrap());
    let videos: Vec<_> = outcomes.into_iter().map(made).collect();
    let removal = Removal {
        needed: Vec::new(),
        is_confirmed: false,
        permanently: true,
    };
    let removed = RefCell::new(0);
    let told = remove_sources(&videos, &removal, &|path| {
        *removed.borrow_mut() += 1;
        std::fs::remove_file(path)
    });
    assert!(told.iter().all(|original| !original.is_kept));
    assert_eq!((removed.into_inner(), path.exists()), (1, false));
}

#[test]
fn a_person_removes_the_source_of_a_part() {
    let folder = tempfile::tempdir().unwrap();
    let path = counted(folder.path(), "talk.mov", 6.0, 6.0, &[]);
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&path, VideoFormat::Mkv, h264);
    job.entries[0].clip.cuts = vec![cut(1.0, 2.0)];
    let made = converted(&job);
    assert!(!made.replaces_source() && made.original.is_none());

    let output = made.outputs[0].clone();
    let videos = [(path.clone(), made)];
    let remove = |path: &Path| std::fs::remove_file(path);
    let removal = Removal {
        needed: Vec::new(),
        is_confirmed: true,
        permanently: true,
    };
    // Not while what was made of it is another file now.
    let whole = std::fs::read(&output).unwrap();
    std::fs::write(&output, "x").unwrap();
    assert!(remove_sources(&videos, &removal, &remove)[0].is_kept && path.exists());
    std::fs::write(&output, whole).unwrap();
    assert!(!remove_sources(&videos, &removal, &remove)[0].is_kept && !path.exists());
}

#[test]
fn a_video_tells_its_rate_and_its_commands() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("it's long.mkv");
    // FFmpeg tells no rate in the first second.
    ffmpeg(&["-f", "lavfi", "-i", "testsrc2=s=1280x720:d=20"], &path);
    let mut encoding = encoded(PictureCodec::H264);
    encoding.speed = Speed::Slowest;
    encoding.fit = Some((960, 540));
    let job = job(&path, VideoFormat::Mp4, Picture::Encoded(encoding));
    let told = Mutex::new(Vec::new());
    let outcomes = convert_videos(&job, None, &Cancel::default(), &|news| {
        told.lock().unwrap().push(news);
    });
    let told = told.into_inner().unwrap();
    let has_rate =
        |news: &News<_>| matches!(news, News::Progress(one) if one.frames_per_second > Some(1.0));
    assert!(told.iter().any(has_rate));
    let commands: Vec<_> = told
        .iter()
        .filter_map(|news| match news {
            News::Log { entry: 0, line } => line.strip_prefix("$ "),
            _ => None,
        })
        .collect();
    let [command] = commands[..] else {
        panic!("{commands:?}");
    };
    // A shell reads it as the program did, with the filters a file of ours had.
    let words = Command::new("sh")
        .args(["-c", &format!("printf '%s\\n' {command}")])
        .output()
        .unwrap();
    let words = String::from_utf8(words.stdout).unwrap();
    assert!(words.lines().any(|word| Path::new(word) == path));
    assert!(words.contains("-filter:v:0\n") && words.contains("960"));
    assert_eq!(told.last(), Some(&News::Finished(0, outcomes[0].clone())));
}

/// How long each frame of [`counted`] lasts.
const FRAME: f64 = 1.0 / 25.0;
/// The samples in a second of its sound.
const RATE: usize = 48_000;

/// A clip of `seconds` in which frame N has the gray 20 + 4 * (N modulo 50) and
/// sample N the value N modulo 30000, so that each tells when it was. Matroska
/// rounds times to the millisecond, so what is compared to the sample is MOV.
fn counted(folder: &Path, name: &str, seconds: f64, sound_lasts: f64, options: &[&str]) -> PathBuf {
    let path = folder.join(name);
    let picture = format!("color=s=64x64:r=25:d={seconds},format=gray,geq=lum='20+4*mod(N,50)'");
    let sound = format!("aevalsrc='mod(n,30000)/32768':s={RATE}:d={sound_lasts}");
    ffmpeg(
        &[
            &["-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &sound][..],
            &["-pix_fmt", "yuv420p", "-c:v", "libx264", "-crf", "1"],
            &["-c:a", "pcm_s16le"],
            options,
        ]
        .concat(),
        &path,
    );
    path
}

/// The second each frame of the file at `path` is shown at, and the number
/// [`counted`] gave it.
fn numbers(path: &Path) -> Vec<(f64, usize)> {
    let arguments = ["-select_streams", "v:0", "-show_entries", "frame=pts_time"];
    let report = tools::probe(path, &arguments);
    let times = report["frames"].as_array().unwrap().iter();
    let times = times.map(|frame| frame["pts_time"].as_str().unwrap().parse().unwrap());
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-fps_mode", "passthrough"])
        .args(["-vf", "scale=1:1:flags=area:out_range=tv,format=gray"])
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap();
    let numbers = output
        .stdout
        .iter()
        .map(|&gray| (usize::from(gray) - 18) / 4);
    times.zip(numbers).collect()
}

fn samples(path: &Path) -> Vec<usize> {
    filtered_samples(path, "anull")
}

/// The samples from the start of the picture, where the sound can come later.
fn heard(path: &Path) -> Vec<usize> {
    filtered_samples(path, "aresample=async=1:min_hard_comp=0.01:first_pts=0")
}

fn filtered_samples(path: &Path, filters: &str) -> Vec<usize> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-af", filters])
        .args(["-f", "s16le", "-c:a", "pcm_s16le", "-"])
        .output()
        .unwrap();
    let pairs = output.stdout.as_chunks::<2>().0;
    let numbers = pairs.iter().map(|&pair| i16::from_le_bytes(pair));
    numbers
        .map(|number| usize::try_from(number).unwrap())
        .collect()
}

fn cut(start: f64, stop: f64) -> Cut {
    Cut { start, stop }
}

/// Every frame and sample of `parts`, which begin and end where frames meet.
fn expected(parts: &[Cut]) -> (Vec<(f64, usize)>, Vec<usize>) {
    let numbers = |rate: f64| {
        parts.iter().flat_map(move |part| {
            (part.start * rate).round() as usize..(part.stop * rate).round() as usize
        })
    };
    let frames = numbers(1.0 / FRAME).map(|number| number % 50);
    let times = (0..).map(|place| f64::from(place) * FRAME);
    let samples = numbers(RATE as f64).map(|number| number % 30_000);
    (times.zip(frames).collect(), samples.collect())
}

fn assert_holds(path: &Path, parts: &[Cut]) {
    let (frames, sound) = expected(parts);
    let found = numbers(path);
    assert_eq!(found.len(), frames.len(), "{path:?}");
    for (found, wanted) in found.iter().zip(&frames) {
        assert!((found.0 - wanted.0).abs() < 0.002, "{found:?} {wanted:?}");
        assert_eq!(found.1, wanted.1, "{found:?} {wanted:?}");
    }
    let found = samples(path);
    let length = found.len().min(sound.len());
    let first = (0..length).find(|&place| found[place] != sound[place]);
    assert_eq!(first, None, "sample of {path:?}");
    assert_eq!(found.len(), sound.len(), "{path:?}");
}

#[test]
fn cuts_are_exact_to_the_frame_and_the_sample() {
    let folder = tempfile::tempdir().unwrap();
    let path = counted(folder.path(), "long.mov", 40.0, 40.0, &[]);
    let near = [cut(0.4, 1.2), cut(2.0, 2.04), cut(3.0, 5.0)];
    // The second one is too far to decode all that lies between.
    let far = [cut(1.0, 2.0), cut(30.0, 31.0), cut(33.0, 34.0)];
    let backwards = [cut(30.0, 31.0), cut(1.0, 2.0), cut(1.52, 3.0)];
    let rest = [cut(0.0, 0.4), cut(1.2, 2.0), cut(2.04, 3.0), cut(5.0, 40.0)];
    let many: Vec<_> = (0..400_u32)
        .map(|part| cut(f64::from(part) * 0.08, f64::from(part) * 0.08 + 0.04))
        .collect();
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let hevc = Picture::Encoded(encoded(PictureCodec::Hevc));
    let av1 = Picture::Encoded(encoded(PictureCodec::Av1));
    for (picture, marked, used_for, in_marked_order, parts) in [
        (h264, &near[..], CutUse::Together, false, &near[..]),
        (h264, &near, CutUse::Remove, true, &rest),
        (h264, &many, CutUse::Together, false, &many),
        (h264, &far, CutUse::Together, false, &far),
        (hevc, &far, CutUse::Together, false, &far),
        (av1, &far, CutUse::Together, false, &far),
        (h264, &backwards, CutUse::Together, true, &backwards),
    ] {
        let mut job = job(&path, VideoFormat::Mkv, picture);
        job.entries[0].clip.cuts = marked.to_vec();
        job.entries[0].output.marked = Cuts {
            used_for,
            in_marked_order,
        };
        let converted = converted(&job);
        assert!(converted.is_complete);
        assert_holds(&converted.outputs[0], parts);
    }
}

#[test]
fn parts_become_files_of_their_own() {
    let folder = tempfile::tempdir().unwrap();
    let path = counted(folder.path(), "talk.mov", 6.0, 6.0, &[]);
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&path, VideoFormat::Mov, h264);
    let parts = [cut(1.0, 2.0), cut(4.0, 6.0)];
    job.entries[0].clip.cuts = parts.to_vec();
    job.entries[0].output.marked.used_for = CutUse::Separate;
    let converted = converted(&job);
    assert!(!leaves(&path, &converted));
    let names = ["talk, part 1 of 2.mov", "talk, part 2 of 2.mov"];
    for ((path, name), part) in converted.outputs.iter().zip(names).zip(parts) {
        assert_eq!(path.file_name().unwrap(), name);
        assert_holds(path, &[part]);
    }
}

#[test]
fn a_part_lasts_where_the_sound_has_ended() {
    let folder = tempfile::tempdir().unwrap();
    let path = counted(folder.path(), "short.mov", 6.0, 3.0, &[]);
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&path, VideoFormat::Mkv, h264);
    job.entries[0].clip.cuts = vec![cut(2.0, 4.0), cut(5.0, 6.0), cut(0.0, 1.0)];
    job.entries[0].output.marked.in_marked_order = true;
    let output = output(&job);
    let found = samples(&output);
    let second = |number: usize| number * RATE..(number + 1) * RATE;
    assert_eq!(found.len(), 4 * RATE);
    assert_eq!(found[RATE - 1], (3 * RATE - 1) % 30_000);
    assert!(found[second(1)].iter().all(|&sample| sample == 0));
    assert!(found[second(2)].iter().all(|&sample| sample == 0));
    assert_eq!(found[3 * RATE + 5], 5);
    let frames = numbers(&output);
    assert_eq!((frames.len(), frames[75].1), (100, 0));
}

#[test]
fn a_late_part_is_silent_after_the_sound() {
    let folder = tempfile::tempdir().unwrap();
    let path = counted(folder.path(), "short.mov", 20.0, 1.0, &[]);
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&path, VideoFormat::Mp4, h264);
    job.entries[0].clip.cuts = vec![cut(0.0, 0.4), cut(18.0, 19.0), cut(0.4, 0.8)];
    job.entries[0].output.marked.in_marked_order = true;
    job.entries[0].output.sound = sound(SoundCodec::Aac);
    let sound = tracks(&probe(&output(&job)), "audio").remove(0);
    let lasts: f64 = sound["duration"].as_str().unwrap().parse().unwrap();
    assert!((lasts - 1.8).abs() < 0.001, "{lasts}");
}

/// FFmpeg starts reading such files at any frame, not only at those that can be
/// decoded without others.
#[test]
fn parts_of_a_broadcast_miss_no_frame() {
    let folder = tempfile::tempdir().unwrap();
    for (name, codec) in [("camera.m2ts", "libx264"), ("disc.mpg", "mpeg2video")] {
        let few_keys = ["-g", "500", "-sc_threshold", "0", "-q:v", "1"];
        let options = [&["-c:v", codec, "-c:a", "mp2"][..], &few_keys].concat();
        let path = counted(folder.path(), name, 20.0, 20.0, &options);
        let h264 = Picture::Encoded(encoded(PictureCodec::H264));
        let mut job = job(&path, VideoFormat::Mp4, h264);
        job.entries[0].clip.cuts = vec![cut(1.0, 1.4), cut(18.0, 19.0)];
        let numbers = numbers(&output(&job));
        assert_eq!(numbers.len(), 35, "{name}");
        let is_next = |pair: &[(f64, usize)]| pair[1].1 == (pair[0].1 + 1) % 50;
        let are_whole = |frames: &[(f64, usize)]| frames.windows(2).all(is_next);
        assert!(are_whole(&numbers[..10]), "{name} {numbers:?}");
        assert!(are_whole(&numbers[10..]), "{name} {numbers:?}");
    }
}

/// The key frames of cameras and live encoders bring only a part of the picture,
/// and the frames after them the rest.
#[test]
fn parts_of_a_slowly_refreshed_picture_are_exact() {
    let folder = tempfile::tempdir().unwrap();
    let refreshed = "intra-refresh=1:keyint=50:scenecut=0:bframes=3:b-adapt=0:b-pyramid=none";
    let options = ["-x264-params", refreshed];
    let path = counted(folder.path(), "live.mov", 12.0, 12.0, &options);
    // Each begins soon after a key frame.
    let parts = [cut(6.52, 8.2), cut(2.4, 3.0)];
    for picture in [Picture::Encoded(encoded(PictureCodec::H264)), Picture::Kept] {
        let mut job = job(&path, VideoFormat::Mkv, picture);
        job.entries[0].clip.cuts = parts.to_vec();
        job.entries[0].output.marked.in_marked_order = true;
        let converted = converted(&job);
        assert!(converted.is_complete);
        assert_holds(&converted.outputs[0], &parts);
    }
}

#[test]
fn chapters_and_subtitles_follow_the_cuts() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path());
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&path, VideoFormat::Mkv, h264);
    job.entries[0].clip.cuts = vec![cut(0.2, 0.4), cut(0.6, 0.8)];
    let converted = converted(&job);
    assert_eq!(converted.losses, BTreeSet::new());
    let report = probe(&converted.outputs[0]);
    assert_eq!(codecs(&report, "video"), ["h264", "png"]);
    assert_eq!(codecs(&report, "audio"), ["aac", "opus"]);
    assert_eq!(codecs(&report, "subtitle"), ["subrip", "ass"]);
    assert_eq!(tracks(&report, "attachment").len(), 1);
    let tags = tracks(&report, "audio").remove(1)["tags"].clone();
    assert_eq!(tags["language"], "eng");
    let time = |value: &Value| value.as_str().unwrap().parse::<f64>().unwrap();
    let chapters = report["chapters"].as_array().unwrap();
    assert!((time(&chapters[1]["start_time"]) - 0.2).abs() < 0.002);
    assert_eq!(chapters[1]["tags"]["title"], "Two");
    let arguments = ["-select_streams", "s:0", "-show_packets"];
    let packets = tools::probe(&converted.outputs[0], &arguments);
    let packet = &packets["packets"][0];
    assert!((time(&packet["duration_time"]) - 0.4).abs() < 0.002);
    assert!(time(&packet["pts_time"]).abs() < 0.03);
}

#[test]
fn effects_change_the_sound_of_a_copied_picture() {
    let folder = tempfile::tempdir().unwrap();
    // The sound begins after the picture, and stays there.
    let late = ["-af", "adelay=1000:all=1,atrim=start=1,volume=0.25"];
    let path = counted(folder.path(), "late.mkv", 3.0, 2.0, &late);
    let source = samples(&path);
    let begins = |path: &Path| {
        let sound = tracks(&probe(path), "audio").remove(0);
        sound["start_time"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap()
    };
    assert!((begins(&path) - 1.0).abs() < 0.001);
    let mut job = job(&path, VideoFormat::Mkv, Picture::Kept);
    job.entries[0].output.effects.volume = 2.0;
    let converted = converted(&job);
    assert!(converted.is_complete && converted.losses.is_empty());
    let louder = samples(&converted.outputs[0]);
    let silent = ((1.0 - begins(&converted.outputs[0])) * RATE as f64).round() as usize;
    assert!(louder[..silent].iter().all(|&sample| sample == 0));
    let pairs = louder[silent..].iter().zip(&source);
    assert!(pairs.clone().all(|(new, old)| new.abs_diff(old * 2) <= 1));
    assert_eq!(pairs.count(), source.len());
}

#[test]
fn a_delay_moves_the_sound_and_not_the_picture() {
    let folder = tempfile::tempdir().unwrap();
    let path = counted(folder.path(), "talk.mov", 3.0, 3.0, &[]);
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let louder = Effects {
        volume: 1.000_001,
        ..Effects::NONE
    };
    let pieces = [cut(0.0, 1.0), cut(2.0, 3.0)];
    for (picture, cuts, effects) in [
        (Picture::Kept, &[][..], Effects::NONE),
        (Picture::Kept, &[], louder),
        (h264, &pieces, Effects::NONE),
    ] {
        for delay in [0.4, -0.4] {
            let mut job = job(&path, VideoFormat::Mov, picture);
            job.entries[0].clip.cuts = cuts.to_vec();
            job.entries[0].clip.sound_delay = delay;
            job.entries[0].output.effects = effects.clone();
            let output = output(&job);
            let whole = [cut(0.0, 3.0)];
            let parts = if cuts.is_empty() { &whole } else { cuts };
            let (frames, times) = expected(parts);
            assert_eq!(numbers(&output).len(), frames.len());
            let heard = heard(&output);
            let length = times.len().abs_diff(heard.len());
            assert!(length < 1100 || delay < 0.0, "{length} {delay} {picture:?}");
            // A copy begins with a whole packet. Silence holds no number.
            for place in (0..heard.len()).filter(|place| place % RATE > 2048) {
                let at = parts[0].start * RATE as f64 + place as f64;
                let gap = if place >= RATE && !cuts.is_empty() {
                    RATE as f64
                } else {
                    0.0
                };
                let own = (at + gap - delay * RATE as f64).round();
                let wanted = if (0.0..3.0 * RATE as f64).contains(&own) {
                    own as usize % 30_000
                } else {
                    0
                };
                let found = heard[place];
                assert!(
                    found.abs_diff(wanted) <= 1,
                    "{place} {found} {wanted} {delay} {picture:?}"
                );
            }
        }
    }
    let mut job = job(&path, VideoFormat::Mov, Picture::Kept);
    job.entries[0].clip.sound_delay = 10.5;
    assert!(refusal(&job).contains("invalid"));
}

#[test]
fn a_cut_that_cannot_be_made_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let path = counted(folder.path(), "clip.mkv", 1.0, 1.0, &[]);
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    for (picture, marked, used_for, because) in [
        (
            Picture::Kept,
            cut(0.2, 1.6),
            CutUse::Together,
            "beyond the end",
        ),
        (h264, cut(0.2, 1.6), CutUse::Together, "beyond the end"),
        (h264, cut(0.6, 0.2), CutUse::Together, "after its start"),
        (
            h264,
            cut(0.4, 0.41),
            CutUse::Together,
            "at least one picture",
        ),
        (h264, cut(0.0, 1.0), CutUse::Remove, "whole file"),
    ] {
        let mut job = job(&path, VideoFormat::Mp4, picture);
        job.entries[0].clip.cuts = vec![marked];
        job.entries[0].output.marked.used_for = used_for;
        assert!(refusal(&job).contains(because), "{because}");
    }
}

/// What mpv shows of `color` with `look`, by its documentation: contrast and
/// saturation multiply, brightness is added, the hue turns the colors and the
/// gamma bends each channel. `light` is that of the temperature of `look`, and
/// `is_negative` whether its table turns the colors round.
fn expected_color(look: &Look, light: [f64; 3], is_negative: bool, color: [u8; 3]) -> [f64; 3] {
    let part = |level: i8| f64::from(level) / 100.0;
    let mut color = color.map(|level| f64::from(level) / 255.0);
    for (level, light) in color.iter_mut().zip(light) {
        *level *= light;
        if is_negative {
            *level = 1.0 - *level;
        }
    }
    let [red, green, blue] = color;
    // BT.601, as pictures this small have it.
    let bright = 0.299 * red + 0.587 * green + 0.114 * blue;
    let (blueness, redness) = ((blue - bright) / 1.772, (red - bright) / 1.402);
    let (sin, cos) = (part(look.hue) * std::f64::consts::PI).sin_cos();
    let amount = 1.0 + part(look.saturation);
    let blueness_turned = amount * (cos * blueness + sin * redness);
    let redness_turned = amount * (cos * redness - sin * blueness);
    [
        bright + 1.402 * redness_turned,
        bright - (0.299 * 1.402 * redness_turned + 0.114 * 1.772 * blueness_turned) / 0.587,
        bright + 1.772 * blueness_turned,
    ]
    .map(|level| {
        let level = level * (1.0 + part(look.contrast)) + part(look.brightness);
        level.clamp(0.0, 1.0).powf(8_f64.powf(-part(look.gamma))) * 255.0
    })
}

#[test]
fn light_and_colors_change_as_the_player_shows() {
    let folder = tempfile::tempdir().unwrap();
    // FFmpeg would take these letters for its own.
    let table = folder.path().join("it's a, [table]:1.CUBE");
    let corner = |number: u32| [0, 1, 2].map(|bit| (1 - (number >> bit & 1)).to_string());
    let corners: Vec<_> = (0..8).map(|number| corner(number).join(" ")).collect();
    std::fs::write(&table, format!("LUT_3D_SIZE 2\n{}\n", corners.join("\n"))).unwrap();
    let full = ["-c:v", "mjpeg", "-q:v", "1", "-pix_fmt", "yuvj420p"];
    let size = (160, 120);
    let television = quarters(folder.path(), "tv.mkv", size, 0.08, &H264);
    let computer = quarters(folder.path(), "full.mov", size, 0.08, &full);
    // As FFmpeg's `colortemperature` colors a white picture.
    let (white, warm) = ([1.0; 3], [1.0, 0.694_90, 0.431_04]);
    let cold = [0.791_00, 0.855_18, 1.0];
    let none = || Look::NONE;
    for (look, light) in [
        (
            Look {
                contrast: 20,
                brightness: -10,
                ..none()
            },
            white,
        ),
        (
            Look {
                gamma: 30,
                contrast: 10,
                ..none()
            },
            white,
        ),
        (
            Look {
                saturation: -60,
                hue: 25,
                brightness: 8,
                ..none()
            },
            white,
        ),
        (
            Look {
                saturation: 30,
                hue: -50,
                gamma: -20,
                ..none()
            },
            white,
        ),
        (
            Look {
                temperature: Some(3000.0),
                ..none()
            },
            warm,
        ),
        (
            Look {
                temperature: Some(10_000.0),
                contrast: -20,
                gamma: 15,
                ..none()
            },
            cold,
        ),
        (
            Look {
                temperature: Some(3000.0),
                saturation: -50,
                gamma: 20,
                ..none()
            },
            warm,
        ),
        (
            Look {
                table: Some(table.clone()),
                ..none()
            },
            white,
        ),
        (
            Look {
                temperature: Some(3000.0),
                table: Some(table),
                brightness: 5,
                ..none()
            },
            warm,
        ),
    ] {
        for (path, codec) in [
            (&television, PictureCodec::H264),
            (&computer, PictureCodec::H264),
            (&television, PictureCodec::Hevc),
        ] {
            let mut job = job(path, VideoFormat::Mkv, Picture::Encoded(encoded(codec)));
            job.entries[0].clip.look = look.clone();
            let found = middles(&output(&job)).0;
            for (found, (_, color)) in found.iter().zip(COLORS) {
                let wanted = expected_color(&look, light, look.table.is_some(), color);
                let is_near = found
                    .iter()
                    .zip(wanted)
                    .all(|(found, wanted)| (f64::from(*found) - wanted).abs() < 5.0);
                assert!(is_near, "{found:?} {wanted:?} {color:?} {codec:?} {look:?}");
            }
        }
    }
}

/// Oracle: red in the numbers of BT.709, by which players show a video of this
/// size that names no colors.
#[test]
fn an_unnamed_picture_is_recolored_as_players_take_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "clip.mkv", (1280, 720), 0.08, &H264);
    assert!(picture(&path)["color_space"].is_null());
    let table = folder.path().join("red.cube");
    std::fs::write(&table, format!("LUT_3D_SIZE 2{}", "\n1 0 0".repeat(8))).unwrap();
    let mut job = job(
        &path,
        VideoFormat::Mkv,
        Picture::Encoded(encoded(PictureCodec::H264)),
    );
    job.entries[0].clip.look.table = Some(table);
    let raw = folder.path().join("red.yuv");
    let red = output(&job);
    let small = ["-frames:v", "1", "-vf", "scale=2:2", "-pix_fmt", "yuv444p"];
    ffmpeg(&[&["-i", red.to_str().unwrap()][..], &small].concat(), &raw);
    let found = std::fs::read(&raw).unwrap();
    for (level, wanted) in found
        .iter()
        .zip([63, 102, 240].iter().flat_map(|level| [level; 4]))
    {
        assert!(level.abs_diff(*wanted) < 3, "{found:?}");
    }
    assert_eq!(found.len(), 12);
}

#[test]
fn every_effect_runs_on_deep_and_cropped_pictures() {
    let folder = tempfile::tempdir().unwrap();
    let options = ["-c:v", "libx264", "-pix_fmt", "yuv420p10le"];
    let path = quarters(folder.path(), "clip.mkv", (160, 120), 0.2, &options);
    let hevc = Picture::Encoded(encoded(PictureCodec::Hevc));
    let mut job = job(&path, VideoFormat::Mkv, hevc);
    job.entries[0].clip.look.effects = vec![PictureEffect::Negative];
    let found = middles(&output(&job)).0;
    let brightest = |color: &[u8; 3]| (0..3).max_by_key(|&channel| color[channel]);
    let darkest = |color: &[u8; 3]| (0..3).min_by_key(|&channel| color[channel]);
    for (found, (name, color)) in found.iter().zip(COLORS).take(3) {
        assert_eq!(darkest(found), brightest(&color), "{name} {found:?}");
    }
    job.entries[0].clip.look.effects = vec![
        PictureEffect::SmoothGradients,
        PictureEffect::Monochrome,
        PictureEffect::Vignette,
        PictureEffect::Vintage,
        PictureEffect::CrossProcess,
        PictureEffect::Mosaic(4),
        PictureEffect::Blur(1.5),
        PictureEffect::MotionTrail(0.85),
        PictureEffect::ReduceGrain(2.5),
        PictureEffect::Sharpness(35.0),
    ];
    job.entries[0].clip.crop = Some(Crop {
        left: 40,
        top: 20,
        width: 80,
        height: 60,
    });
    let converted = converted(&job);
    assert!(converted.is_complete);
    let losses = BTreeSet::from([Loss::FineShades, Loss::UnderEffects]);
    assert_eq!(converted.losses, losses);
    assert_eq!(middles(&converted.outputs[0]).1, (80, 60));
}

/// The mean light of each frame of the file at `path` once it goes through
/// `filters`.
fn lights(path: &Path, filters: &str) -> Vec<u8> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-fps_mode", "passthrough", "-vf"])
        .arg(format!("{filters}scale=1:1:flags=area,format=gray"))
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(output.status.success());
    output.stdout
}

#[test]
fn a_trail_does_not_cross_a_cut() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("flash.mkv");
    let flash = "color=white:s=64x64:r=25:d=0.4[on];color=black:s=64x64:r=25:d=1.2[off];\
                 [on][off]concat";
    ffmpeg(&[&["-f", "lavfi", "-i", flash][..], &H264].concat(), &path);
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&path, VideoFormat::Mkv, h264);
    job.entries[0].clip.look.effects = vec![PictureEffect::MotionTrail(0.8)];
    job.entries[0].clip.cuts = vec![cut(0.0, 0.4), cut(1.2, 1.6)];
    let lights = lights(&output(&job), "");
    assert_eq!(lights.len(), 20);
    // A trail of 20 frames keeps a hundredth; one frame, four fifths.
    assert!(lights[9] > 230 && lights[10] < 24, "{lights:?}");
}

#[test]
fn a_shaking_picture_becomes_steady() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("hand.mkv");
    let shaking = "testsrc2=s=720x540:r=25:d=1,format=gray,format=yuv420p,trim=end_frame=1,\
                   loop=74:1,setpts=N/25/TB,noise=alls=4:allf=t,\
                   crop=640:480:'40+16*sin(n*1.9)':'30+12*sin(n*2.3)'";
    let options = ["-c:v", "libx264", "-pix_fmt", "yuv420p10le"];
    let arguments = ["-f", "lavfi", "-i", shaking];
    ffmpeg(&[&arguments[..], &options].concat(), &path);
    // How much a frame differs from the one before.
    let shake = |path: &Path| {
        let lights = lights(
            path,
            "scale=480:360,crop=400:280,tblend=all_mode=difference,",
        );
        let sum: u32 = lights.iter().copied().map(u32::from).sum();
        f64::from(sum) / lights.len() as f64
    };
    for (cuts, effects, frames) in [
        (vec![], vec![], 75),
        (vec![], vec![PictureEffect::Sharpness(20.0)], 75),
        (vec![cut(0.0, 1.0), cut(1.6, 2.6)], vec![], 50),
    ] {
        let encoding = PictureEncoding {
            fit: Some((480, 360)),
            ..encoded(PictureCodec::Hevc)
        };
        let mut job = job(&path, VideoFormat::Mkv, Picture::Encoded(encoding));
        job.entries[0].clip.cuts = cuts;
        job.entries[0].clip.look = Look {
            is_steady: true,
            effects,
            ..Look::NONE
        };
        let converted = converted(&job);
        assert_eq!(converted.losses, BTreeSet::from([Loss::FineShades]));
        let steady = &converted.outputs[0];
        assert_eq!(numbers(steady).len(), frames);
        assert_eq!(names(folder.path()).len(), 2, "{:?}", names(folder.path()));
        let (before, after) = (shake(&path), shake(steady));
        assert!(after < before / 3.0, "{before} {after}");
        std::fs::remove_file(steady).unwrap();
    }
}

#[test]
fn only_a_table_of_colors_is_one() {
    let folder = tempfile::tempdir().unwrap();
    // FFmpeg would take these letters for its own.
    let file = |name: &str, text: &str| {
        let path = folder.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    let checked = |path: &Path| check_table(path, &Cancel::default());
    let same: Vec<_> = (0..8)
        .map(|n| format!("{} {} {}", n & 1, n >> 1 & 1, n >> 2))
        .collect();
    let same = same.join("\n");
    let whole = file(
        r"it's a, [table];1:x\y%.CUBE",
        &format!("LUT_3D_SIZE 2\n{same}\n"),
    );
    assert_eq!(checked(&whole), Ok(()));
    for (name, text) in [
        ("torn.cube", "LUT_3D_SIZE 2\n0 0"),
        ("huge.cube", "LUT_3D_SIZE 4000000000\n0 0 0"),
        ("one.cube", "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n"),
        ("empty.3dl", ""),
        ("photo.cube", "\u{0}\u{1}PNG"),
    ] {
        let refused = checked(&file(name, text)).unwrap_err().to_string();
        assert!(refused.contains("no table"), "{name}: {refused}");
    }
    let gone = checked(&folder.path().join("gone.cube")).unwrap_err();
    assert!(gone.to_string().starts_with("gone.cube is not there"));
}

#[test]
fn a_look_that_cannot_be_made_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "clip.mkv", (64, 64), 0.2, &H264);
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let bright = Look {
        brightness: 20,
        ..Look::NONE
    };
    let effect = |effect| Look {
        effects: vec![effect],
        ..Look::NONE
    };
    let torn = folder.path().join("torn.cube");
    std::fs::write(&torn, "LUT_3D_SIZE 2\n0 0").unwrap();
    for (picture, look, because) in [
        (
            h264,
            Look {
                hue: 101,
                ..bright.clone()
            },
            "invalid",
        ),
        (
            h264,
            Look {
                temperature: Some(f64::NAN),
                ..bright.clone()
            },
            "invalid",
        ),
        (h264, effect(PictureEffect::Blur(20.5)), "invalid"),
        (h264, effect(PictureEffect::Mosaic(3)), "invalid"),
        (
            h264,
            Look {
                table: Some(torn),
                ..bright.clone()
            },
            "could not be processed",
        ),
        (
            h264,
            Look {
                table: Some(folder.path().join("gone.cube")),
                ..bright
            },
            "gone.cube is not there",
        ),
    ] {
        let mut job = job(&path, VideoFormat::Mkv, picture);
        job.entries[0].clip.look = look;
        assert!(refusal(&job).contains(because), "{because}");
    }
    assert_eq!(names(folder.path()), ["clip.mkv", "torn.cube"]);
}

fn limited(mut job: VideoJob, bytes: u64, fitting: Fitting) -> VideoJob {
    let output = &mut job.entries[0].output;
    output.limit = Some(SizeLimit { bytes, fitting });
    if let Picture::Encoded(encoding) = &mut output.picture {
        encoding.is_forced = false;
    }
    job
}

fn bytes(path: &Path) -> u64 {
    std::fs::metadata(path).unwrap().len()
}

#[test]
fn several_files_hold_every_frame_and_sample() {
    let folder = tempfile::tempdir().unwrap();
    let every_second = ["-g", "25"];
    let path = counted(folder.path(), "long.mov", 40.0, 40.0, &every_second);
    let whole = [cut(0.0, 40.0)];
    // Far from each other, so that each is encoded alone.
    let far = [cut(1.0, 6.0), cut(30.0, 38.0)];
    let hevc = Picture::Encoded(encoded(PictureCodec::Hevc));
    for (picture, cuts, delay, limit) in [
        (Picture::Kept, &[][..], 0.0, 1_000_000),
        (Picture::Kept, &[], 0.4, 1_000_000),
        (hevc, &[], 0.0, 1_000_000),
        (hevc, &far, 0.0, 400_000),
    ] {
        let mut job = limited(job(&path, VideoFormat::Mov, picture), limit, Fitting::Files);
        job.entries[0].clip.cuts = cuts.to_vec();
        job.entries[0].clip.sound_delay = delay;
        let converted = converted(&job);
        assert!(converted.is_complete && converted.outputs.len() > 3);
        let second = converted.outputs[1].to_str().unwrap();
        let named = format!("long, part 2 of {}", converted.outputs.len());
        assert!(second.contains(&named), "{second}");
        let (frames, sound) = expected(if cuts.is_empty() { &whole } else { cuts });
        let (mut found, mut heard) = (Vec::new(), Vec::new());
        for output in &converted.outputs {
            assert!(bytes(output) <= limit, "{output:?}");
            let numbers = numbers(output);
            assert!(numbers[0].0.abs() < 0.03, "{:?}", numbers[0]);
            found.extend(numbers.into_iter().map(|(_, number)| number));
            // The packets of the sound do not end where frames do.
            let missing = |heard: &[usize]| {
                found.len() as f64 * FRAME - delay - heard.len() as f64 / RATE as f64
            };
            let late = missing(&heard);
            heard.extend(samples(output));
            let after = missing(&heard);
            assert!(late > 0.0 && after.abs() < 0.03, "{late} {after}");
        }
        let frames: Vec<_> = frames.into_iter().map(|(_, number)| number).collect();
        assert_eq!(found, frames);
        let sound = &sound[..sound.len() - (delay * RATE as f64) as usize];
        // A copied packet can go on after the last picture.
        let is_whole = heard.starts_with(sound) && heard.len() < sound.len() + 1024;
        assert!(is_whole, "{} {}", heard.len(), sound.len());
        let largest = converted.outputs.iter().map(|path| bytes(path)).max();
        let least = converted.outputs.iter().map(|path| bytes(path)).min();
        assert!(least.unwrap() * 2 > largest.unwrap());
    }
}

/// Pictures that follow a key frame and are shown before it go with those
/// they need, and no file misses them.
#[test]
fn files_split_in_open_groups_miss_no_frame() {
    let folder = tempfile::tempdir().unwrap();
    let options = ["-c:v", "libx265", "-x265-params"];
    let open = ["log-level=error:keyint=25:min-keyint=25:scenecut=0:open-gop=1:bframes=4"];
    let path = counted(
        folder.path(),
        "open.mov",
        40.0,
        40.0,
        &[&options[..], &open, &["-c:a", "aac"]].concat(),
    );
    let whole = path.to_str().unwrap().to_owned();
    // As phones write it, the sound begins before the picture.
    let path = folder.path().join("late.mov");
    ffmpeg(
        &[
            &["-itsoffset", "0.1", "-i", &whole, "-i", &whole][..],
            &["-map", "0:v", "-map", "1:a", "-c", "copy"],
        ]
        .concat(),
        &path,
    );
    let job = job(&path, VideoFormat::Mov, Picture::Kept);
    let job = limited(job, bytes(&path) * 2 / 3, Fitting::Files);
    let outputs = converted(&job).outputs;
    assert!(outputs.len() > 1);
    let mut next = 0;
    for output in &outputs {
        for (_, number) in numbers(output) {
            // The key frame a file begins with can end the one before.
            assert!(
                number == next % 50 || number + 1 == next % 50,
                "{number} {next}"
            );
            if number == next % 50 {
                next += 1;
            }
        }
    }
    assert_eq!(next, 1000);
    let sounds = |path: &Path| {
        let report = tools::probe(path, &["-select_streams", "a", "-show_packets"]);
        report["packets"].as_array().unwrap().len()
    };
    let written: usize = outputs.iter().map(|output| sounds(output)).sum();
    assert_eq!(written, sounds(&path));
}

#[test]
fn files_of_a_film_have_their_own_chapters_and_subtitles() {
    let folder = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| {
        let path = folder.path().join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let lines = write(
        "lines.srt",
        "1\n00:00:30,000 --> 00:00:42,000\nlong\n\n2\n00:00:43,000 --> 00:00:44,000\nlate\n",
    );
    let chapters = write(
        "chapters.txt",
        ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1\nSTART=0\nEND=36\ntitle=One\n\
         [CHAPTER]\nTIMEBASE=1/1\nSTART=36\nEND=72\ntitle=Two\n",
    );
    let path = folder.path().join("film.mkv");
    ffmpeg(
        &[
            &["-f", "lavfi", "-i", "testsrc2=s=320x180:r=5:d=72"][..],
            &["-i", &lines, "-i", &chapters, "-map", "0", "-map", "1"],
            &["-map_chapters", "2", "-metadata:s:s:0", "language=por"],
            &H264,
            &["-g", "5", "-b:v", "800k", "-c:s", "copy"],
        ]
        .concat(),
        &path,
    );
    let time = |value: &Value| value.as_str().unwrap().parse::<f64>().unwrap();
    let limit = bytes(&path) * 2 / 3;
    for (format, subtitles) in [
        (VideoFormat::Mkv, Subtitles::Inside),
        (VideoFormat::Mp4, Subtitles::Beside),
    ] {
        let mut job = limited(job(&path, format, Picture::Kept), limit, Fitting::Files);
        job.entries[0].output.subtitles = subtitles;
        let converted = converted(&job);
        assert_eq!(converted.losses, BTreeSet::new());
        let ends = |end: &str| {
            let mut paths = converted.outputs.iter();
            paths.find(|path| path.to_str().unwrap().ends_with(end))
        };
        let (first, second) = if format == VideoFormat::Mkv {
            (
                ends("part 1 of 2.mkv").unwrap(),
                ends("part 2 of 2.mkv").unwrap(),
            )
        } else {
            (
                ends("part 1 of 2.mp4").unwrap(),
                ends("part 2 of 2.mp4").unwrap(),
            )
        };
        let lasts = time(&probe(first)["format"]["duration"]);
        assert!((34.0..=38.0).contains(&lasts.round()), "{lasts}");
        let titles = |path: &Path| {
            let chapters = probe(path)["chapters"].clone();
            let chapters = chapters.as_array().unwrap().iter();
            chapters
                .map(|chapter| chapter["tags"]["title"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(first)[0], "One");
        assert_eq!(titles(second).last().unwrap(), "Two");
        let shown = |path: &Path| {
            let report = tools::probe(path, &["-select_streams", "s", "-show_packets"]);
            let packets = report["packets"].as_array().unwrap().iter();
            packets
                .map(|line| (time(&line["pts_time"]), time(&line["duration_time"])))
                .collect::<Vec<_>>()
        };
        let (one, two) = if subtitles == Subtitles::Inside {
            (shown(first), shown(second))
        } else {
            let (one, two) = (ends("part 1 of 2.por.srt"), ends("part 2 of 2.por.srt"));
            (shown(one.unwrap()), shown(two.unwrap()))
        };
        let is_near = |line: (f64, f64), wanted: (f64, f64)| {
            (line.0 - wanted.0).abs() < 0.1 && (line.1 - wanted.1).abs() < 0.1
        };
        assert!(
            one.len() == 1 && is_near(one[0], (30.0, lasts - 30.0)),
            "{one:?}"
        );
        assert!(
            two.len() == 2 && is_near(two[0], (0.0, 42.0 - lasts)),
            "{two:?}"
        );
        assert!(is_near(two[1], (43.0 - lasts, 1.0)), "{two:?} {lasts}");
    }
}

/// A video of 22 seconds and 7.8 MB, with sound.
fn busy(folder: &Path) -> PathBuf {
    let path = folder.join("busy.mkv");
    let picture = "testsrc2=s=1280x720:r=5:d=22";
    ffmpeg(
        &[
            &["-f", "lavfi", "-i", picture][..],
            &["-f", "lavfi", "-i", "sine=d=22"],
            &H264,
            &["-preset", "ultrafast", "-crf", "15", "-c:a", "libopus"],
        ]
        .concat(),
        &path,
    );
    path
}

#[test]
fn a_video_uses_the_size_it_may_have() {
    let folder = tempfile::tempdir().unwrap();
    let path = busy(folder.path());
    let output = |codec, limit, fitting, format| {
        let job = job(&path, format, Picture::Encoded(encoded(codec)));
        let converted = converted(&limited(job, limit, fitting));
        assert!(converted.is_complete, "{codec:?}");
        assert_eq!(converted.outputs.len(), 1, "{codec:?}");
        let size = bytes(&converted.outputs[0]);
        assert!(size <= limit, "{codec:?} {size}");
        let picture = picture(&converted.outputs[0]);
        (size as f64 / limit as f64, picture["height"].clone())
    };
    for (codec, format) in [
        (PictureCodec::H264, VideoFormat::Mp4),
        (PictureCodec::Hevc, VideoFormat::Mkv),
        (PictureCodec::Av1, VideoFormat::Mp4),
        (PictureCodec::Vp9, VideoFormat::Webm),
    ] {
        let (used, height) = output(codec, 1_500_000, Fitting::Detail, format);
        assert!(used > 0.85 && height == 720, "{codec:?} {used} {height}");
    }
    let h264 = PictureCodec::H264;
    let (used, height) = output(h264, 1_500_000, Fitting::Automatic, VideoFormat::Mp4);
    assert!(used > 0.85 && height == 480, "{used} {height}");
    // With room to spare it only gets the quality asked for.
    let (used, height) = output(h264, 7_000_000, Fitting::Automatic, VideoFormat::Mkv);
    assert!(used < 0.6 && height == 720, "{used} {height}");
    // What fits as it is only loses detail when it is encoded again.
    let (used, _) = output(h264, 10_000_000, Fitting::Automatic, VideoFormat::Mkv);
    assert!(used > 0.7, "{used}");
}

/// A person decides by what is told before the conversion.
#[test]
fn a_new_file_is_told_before_it_is_made() {
    let folder = tempfile::tempdir().unwrap();
    let path = busy(folder.path());
    let whole = job(
        &path,
        VideoFormat::Mkv,
        Picture::Encoded(encoded(PictureCodec::H264)),
    );
    let mut part = whole.clone();
    part.entries[0].clip.cuts = vec![cut(2.0, 8.0)];
    let fitting = |bytes, fitting| limited(whole.clone(), bytes, fitting);
    for (job, is_smaller, is_poor) in [
        (whole.clone(), false, false),
        (part, false, false),
        (fitting(1_500_000, Fitting::Automatic), true, false),
        (fitting(900_000, Fitting::Automatic), true, true),
        (fitting(300_000, Fitting::Automatic), true, false),
    ] {
        let before = names(folder.path());
        let mut told = estimate_videos(&job, &Cancel::default(), &|_| {});
        let told = told.pop().unwrap().unwrap();
        assert_eq!(names(folder.path()), before);
        assert!(told.takes > 0.0, "{told:?}");
        assert_eq!(told.smaller.is_some(), is_smaller, "{told:?}");
        assert_eq!(told.files_with_detail.is_some(), is_poor, "{told:?}");
        let made = converted(&job);
        let sizes: u64 = made.sizes.iter().sum();
        let of_told = sizes as f64 / told.bytes as f64;
        assert!((0.7..1.4).contains(&of_told), "{told:?} {:?}", made.sizes);
        assert!(
            told.files.abs_diff(made.sizes.len() as u64) <= 2,
            "{told:?} {:?}",
            made.sizes
        );
    }
    let refused = limited(whole, 20_000, Fitting::Detail);
    let told = estimate_videos(&refused, &Cancel::default(), &|_| {});
    assert!(told[0].is_err(), "{told:?}");
}

/// What x264 says in the first frame of the options it was given.
fn x264_options(path: &Path) -> String {
    let file = std::fs::read(path).unwrap();
    let text = String::from_utf8_lossy(&file);
    let (_, options) = text.split_once("options: ").unwrap();
    options.split('\0').next().unwrap().to_owned()
}

/// The commands written here are those of the program before this one, whose
/// files televisions and other devices are known to play.
#[test]
fn h264_is_what_televisions_play() {
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("source.mkv");
    let expected = folder.path().join("expected.mp4");
    let cases = [
        ("1280x720:r=30", "3.1", Quality::Highest, "18", Speed::Fast),
        ("1280x720:r=60", "3.2", Quality::High, "21", Speed::Medium),
        ("1920x1080:r=30", "4.1", Quality::Medium, "24", Speed::Slow),
        ("1920x1080:r=60", "4.2", Quality::Low, "27", Speed::Slowest),
        ("3840x2160:r=30", "5.1", Quality::Lower, "30", Speed::Fast),
        ("640x480:r=25", "3.1", Quality::Lowest, "33", Speed::Fast),
    ];
    for (kind, level, quality, crf, speed) in cases {
        let picture = format!("testsrc2=s={kind}:d=0.2");
        ffmpeg(
            &[&["-f", "lavfi", "-i", &picture][..], &H264].concat(),
            &source,
        );
        let preset = match speed {
            Speed::Fast => "faster",
            Speed::Medium => "medium",
            Speed::Slow => "slow",
            Speed::Slowest => "veryslow",
        };
        let input = ["-i", source.to_str().unwrap(), "-c:v", "libx264"];
        let options = ["-preset", preset, "-crf", crf, "-profile:v", "high"];
        let marks = ["-level:v", level, "-pix_fmt", "yuv420p"];
        ffmpeg(&[&input[..], &options, &marks].concat(), &expected);
        let encoding = PictureEncoding {
            quality,
            speed,
            ..encoded(PictureCodec::H264)
        };
        let job = job(&source, VideoFormat::Mp4, Picture::Encoded(encoding));
        let output = output(&job);
        let show = ["-show_streams", "-show_packets", "-show_data_hash", "md5"];
        let shown = |path: &Path| {
            let mut report = tools::probe(path, &show);
            for packet in report["packets"].as_array_mut().unwrap() {
                packet["pos"].take();
            }
            report
        };
        assert_eq!(shown(&output), shown(&expected), "{kind}");
        std::fs::remove_file(output).unwrap();
    }
}

#[test]
fn a_limit_holds_the_peaks_and_the_kind_of_h264() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("whole.mkv");
    let input = ["-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=2"];
    let whole_color = ["-c:v", "libx264", "-pix_fmt", "yuv444p"];
    ffmpeg(&[&input[..], &whole_color].concat(), &path);
    let within = |limit| {
        let h264 = Picture::Encoded(encoded(PictureCodec::H264));
        let job = job(&path, VideoFormat::Mp4, h264);
        output(&limited(job, limit, Fitting::Detail))
    };
    let options = x264_options(&within(bytes(&path) / 4));
    let value = |name: &str| -> f64 {
        let mut options = options
            .split(' ')
            .filter_map(|option| option.split_once('='));
        let (_, value) = options.find(|(option, _)| *option == name).unwrap();
        value.parse().unwrap()
    };
    let bitrate = value("bitrate");
    assert!(
        (value("vbv_maxrate") - bitrate * 1.5).abs() <= 2.0,
        "{options}"
    );
    assert!(
        (value("vbv_bufsize") - bitrate * 2.0).abs() <= 2.0,
        "{options}"
    );
    // It is small enough as it is, but only computers play it.
    let output = within(bytes(&path) * 2);
    assert_eq!(picture(&output)["pix_fmt"], "yuv420p");
}

/// Encoders told the rate of the shortest frame give each a fourth of its bits.
#[test]
fn uneven_frames_use_the_size_too() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("phone.mp4");
    let picture = "testsrc2=s=1280x720:r=120:d=4,select='eq(mod(n,8),0)+eq(mod(n,8),3)'";
    let input = ["-f", "lavfi", "-i", picture, "-fps_mode", "vfr"];
    ffmpeg(&[&input[..], &H264].concat(), &path);
    let source = self::picture(&path);
    assert_eq!(
        (&source["r_frame_rate"], frames(&path)),
        (&Value::from("120/1"), 120)
    );
    for (codec, level) in [(PictureCodec::Hevc, 93), (PictureCodec::Av1, 5)] {
        let job = job(&path, VideoFormat::Mp4, Picture::Encoded(encoded(codec)));
        let limit = 400_000;
        let output = output(&limited(job, limit, Fitting::Detail));
        let used = bytes(&output) as f64 / limit as f64;
        assert!((0.85..=1.0).contains(&used), "{codec:?} {used}");
        assert_eq!(self::picture(&output)["level"], level, "{codec:?}");
        assert_eq!(frames(&output), 120);
    }
}

#[test]
fn a_video_too_long_for_its_size_is_split_or_refused() {
    let folder = tempfile::tempdir().unwrap();
    let path = busy(folder.path());
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let job =
        |fitting, picture, bytes| limited(job(&path, VideoFormat::Mkv, picture), bytes, fitting);
    let split = converted(&job(Fitting::Automatic, h264, 400_000));
    assert!(split.outputs.len() > 2 && split.losses.is_empty());
    let sizes: Vec<_> = split.outputs.iter().map(|output| bytes(output)).collect();
    assert_eq!(split.sizes, sizes);
    for output in &split.outputs {
        assert!(bytes(output) <= 400_000);
        assert_eq!(picture(output)["height"], 480);
        assert_eq!(codecs(&probe(output), "audio"), ["opus"]);
        std::fs::remove_file(output).unwrap();
    }
    for refused in [
        job(Fitting::Detail, h264, 150_000),
        // The encoder itself says that no picture is as small.
        job(Fitting::Detail, h264, 190_000),
        job(Fitting::Detail, Picture::Kept, 1_000_000),
        // What is copied holds more than this between two key frames.
        job(Fitting::Files, Picture::Kept, 100_000),
    ] {
        assert!(refusal(&refused).contains("does not fit"));
    }
    assert_eq!(names(folder.path()), ["busy.mkv"]);
}

#[test]
fn sound_leaves_room_for_the_picture() {
    let folder = tempfile::tempdir().unwrap();
    let path = counted(
        folder.path(),
        "talk.mov",
        4.0,
        4.0,
        &["-c:a", "aac", "-b:a", "256k"],
    );
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let job = limited(job(&path, VideoFormat::Mp4, h264), 120_000, Fitting::Detail);
    let source = VideoSource::open(&path, &Cancel::default()).unwrap();
    let losses = BTreeSet::from([Loss::SoundAsItWas(1)]);
    assert_eq!(
        job.entries[0].outlook(from_ref(&source)).unwrap().losses,
        losses
    );
    let converted = converted(&job);
    assert_eq!(converted.losses, losses);
    assert!(bytes(&converted.outputs[0]) <= 120_000);
}

#[test]
fn a_recording_without_a_length_is_split() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("call.webm");
    let picture = "testsrc2=s=640x360:r=25:d=8";
    ffmpeg(
        &[
            &[
                "-f", "lavfi", "-i", picture, "-f", "lavfi", "-i", "sine=d=8",
            ][..],
            &[
                "-c:v", "libvpx", "-b:v", "1M", "-g", "25", "-c:a", "libopus", "-live", "1",
            ],
        ]
        .concat(),
        &path,
    );
    assert_eq!(probe(&path)["format"].get("duration"), None);
    for (kept, limit) in [
        (Picture::Kept, 500_000),
        (Picture::Encoded(encoded(PictureCodec::H264)), 200_000),
    ] {
        let job = limited(job(&path, VideoFormat::Mkv, kept), limit, Fitting::Files);
        let split = converted(&job);
        assert!(split.outputs.len() > 1);
        let frames: u32 = split.outputs.iter().map(|output| frames(output)).sum();
        assert_eq!(frames, 200);
        for output in &split.outputs {
            assert!(bytes(output) <= limit);
        }
    }
}
