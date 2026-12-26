// SPDX-License-Identifier: MIT
//! Whole videos converted with the FFmpeg installed, judged by what FFmpeg
//! finds in the files they become.

#![cfg(test)]
#![cfg(not(miri))]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use big_media_convert::{
    Brightness, Cancel, Channels, ConvertedVideo, Crop, Error, FrameRate, Loss, Originals, Picture,
    PictureCodec, PictureEncoding, Quality, Sound, SoundCodec, SoundEncoding, Speed, Subtitles,
    Turn, VideoEntry, VideoFormat, VideoJob, VideoOutput, VideoSource, convert_videos,
};
use serde_json::Value;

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

/// The colors seen in the four quarters of the first picture of the file at
/// `path`, left to right and top to bottom, and its size.
fn seen(path: &Path) -> (String, (usize, usize)) {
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
        let pixel = &pixels[at..at + 3];
        let is_near = |color: &[u8; 3]| pixel.iter().zip(color).all(|(a, b)| a.abs_diff(*b) < 12);
        let known = COLORS.iter().find(|(_, color)| is_near(color));
        known.unwrap_or_else(|| panic!("{pixel:?}")).0
    };
    let places = [(0, 0), (1, 0), (0, 1), (1, 1)];
    (places.map(color).iter().collect(), (width, height))
}

fn encoded(codec: PictureCodec) -> PictureEncoding {
    PictureEncoding {
        codec,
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
    VideoJob {
        entries: vec![VideoEntry::new(path.to_owned())],
        output: VideoOutput {
            format,
            picture,
            sound: Sound::Kept,
            subtitles: Subtitles::Inside,
            folder: None,
        },
        originals: Originals::Keep,
        accepted: BTreeSet::new(),
    }
}

fn outcome(job: &VideoJob) -> Result<ConvertedVideo, Error> {
    let remove = |path: &Path| std::fs::remove_file(path);
    convert_videos(job, &Cancel::default(), &|_| {}, &remove).remove(0)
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
    let films = ["film-converted-1.mkv", "film-converted.mkv", "film.mkv"];
    assert_eq!(names(folder.path()), films);
}

#[test]
fn an_original_stays_until_its_losses_are_accepted() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path());
    let mut job = job(&path, VideoFormat::Mp4, Picture::Kept);
    job.originals = Originals::Delete;
    let first = converted(&job);
    assert_eq!(
        first.losses,
        BTreeSet::from([Loss::SubtitleStyle(4), Loss::Attachments])
    );
    assert!(first.original.unwrap().is_kept && path.exists());
    let report = probe(&first.outputs[0]);
    assert_eq!(codecs(&report, "video"), ["h264", "png"]);
    assert_eq!(codecs(&report, "subtitle"), ["mov_text", "mov_text"]);
    assert_eq!(report["chapters"].as_array().unwrap().len(), 2);

    job.accepted = first.losses;
    assert!(!converted(&job).original.unwrap().is_kept);
    assert!(!path.exists());
}

#[test]
fn subtitles_beside_follow_the_name_of_the_video() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path());
    let mut job = job(&path, VideoFormat::Mp4, Picture::Kept);
    job.output.subtitles = Subtitles::Beside;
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
                job.output.sound = sound(sound_codec);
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
        job.entries[0].turn = turn;
        assert_eq!(seen(&output(&job)).0, plain, "copied, {turn:?}");
        job.output.picture = Picture::Encoded(encoded(PictureCodec::H264));
        let output_path = output(&job);
        assert_eq!(seen(&output_path).0, plain, "{turn:?}");
        let marks = picture(&output_path);
        assert!(marks["side_data_list"].is_null(), "{marks}");
        job.entries[0].is_mirrored = true;
        assert_eq!(seen(&output(&job)).0, mirrored, "mirrored, {turn:?}");
        job.output.picture = Picture::Kept;
        assert!(refusal(&job).contains("can only be turned"));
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
        job.entries[0].crop = Some(crop);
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
        job.entries[0].crop = Some(crop);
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
        ((160, 120), &H264, &wide, Some((160, 160)), (160, 60), "1:1"),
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
    // Large pictures that do not name their colors are taken for BT.709.
    let unnamed =
        "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,setparams=colorspace=unknown";
    let cases: [(&str, (u32, u32), &[&str]); 4] = [
        (
            "full.mov",
            (160, 120),
            &["-c:v", "mjpeg", "-q:v", "2", "-pix_fmt", "yuvj420p"],
        ),
        ("rgb.mkv", (160, 120), &["-c:v", "ffv1", "-pix_fmt", "gbrp"]),
        ("small.mkv", (160, 120), &H264),
        (
            "large.mkv",
            (1280, 720),
            &["-vf", unnamed, "-c:v", "libx264"],
        ),
    ];
    for (name, size, options) in cases {
        let path = quarters(folder.path(), name, size, 0.08, options);
        for (codec, fit) in [
            (PictureCodec::H264, Some((320, 180))),
            (PictureCodec::Hevc, None),
        ] {
            let encoding = PictureEncoding {
                fit,
                ..encoded(codec)
            };
            let output = output(&job(&path, VideoFormat::Mkv, Picture::Encoded(encoding)));
            assert_eq!(seen(&output).0, "RGBW", "{name}");
            let picture = picture(&output);
            assert_ne!(picture["color_space"], Value::Null, "{name}");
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
    job.entries[0].brightness = Brightness::Hlg;
    let picture = picture(&output(&job));
    assert_eq!(picture["color_transfer"], "arib-std-b67");
    assert_eq!(picture["color_primaries"], "bt2020");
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
    let cases = [
        (&recorder, VideoFormat::Mov, "pcm_s16le", None),
        (&recorder, VideoFormat::Mkv, "pcm_s16le", None),
        (
            &recorder,
            VideoFormat::Mp4,
            "aac",
            Some(Loss::SoundAsItWas(1)),
        ),
        (&disc, VideoFormat::Mkv, "flac", None),
    ];
    for (path, format, codec, loss) in cases {
        let converted = converted(&job(path, format, Picture::Kept));
        assert_eq!(converted.losses, loss.into_iter().collect(), "{format:?}");
        let report = probe(&converted.outputs[0]);
        assert_eq!(codecs(&report, "audio"), [codec], "{path:?} {format:?}");
    }
    let mut silent = job(&recorder, VideoFormat::Mp4, Picture::Kept);
    silent.output.sound = Sound::None;
    let silent = converted(&silent);
    assert_eq!(silent.losses, BTreeSet::from([Loss::Sound]));
    assert!(codecs(&probe(&silent.outputs[0]), "audio").is_empty());
}

#[test]
fn surround_sound_keeps_its_channels() {
    let folder = tempfile::tempdir().unwrap();
    let surround = "sine=r=48000:d=0.6,aformat=channel_layouts=5.1(side)";
    let path = with_sound(folder.path(), "disc.mkv", surround, "ac3");
    for (channels, count) in [(None, 6), (Some(Channels::Stereo), 2)] {
        let vp9 = Picture::Encoded(encoded(PictureCodec::Vp9));
        let mut job = job(&path, VideoFormat::Webm, vp9);
        job.output.sound = Sound::Encoded(SoundEncoding {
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
    job.originals = Originals::Delete;
    let converted = converted(&job);
    assert!(!converted.is_complete);
    assert!(converted.original.unwrap().is_kept && path.exists());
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
    let mut job = job(&path, VideoFormat::Mkv, Picture::Encoded(encoding));
    job.originals = Originals::Delete;
    let cancel = Cancel::default();
    let outcomes = convert_videos(&job, &cancel, &|_| cancel.cancel(), &|_| {
        panic!("nothing may be removed")
    });
    assert!(matches!(outcomes[..], [Err(Error::Cancelled)]));
    assert_eq!(names(folder.path()), ["long.mkv"]);
}
