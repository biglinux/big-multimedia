// SPDX-License-Identifier: MIT
//! Videos cut with the FFmpeg installed, compared frame by frame with their
//! source.

#![cfg(test)]
#![cfg(not(miri))]

use std::path::{Path, PathBuf};
use std::process::Command;

use big_media_convert::{
    Cancel, Cut, Ends, Error, LeftOut, Obstacle, Turn, VideoCut, plan_video_cut,
};

mod tools;

use tools::{decoded, ffmpeg, probe};

const WIDTH: usize = 160;
const HEIGHT: usize = 90;
/// Half a packet of AAC at 48 kHz.
const HALF_PACKET: f64 = 512.0 / 48_000.0;

/// A video `seconds` long in `folder`, with a key frame every two seconds and a
/// tone that rises, written with `options`.
fn video(folder: &Path, name: &str, seconds: u32, options: &[&str]) -> PathBuf {
    let path = folder.join(name);
    let picture = format!("testsrc2=s=320x180:r=30000/1001:d={seconds}");
    let sound = format!("aevalsrc=0.4*sin(2*PI*t*(200+20*t)):s=48000:d={seconds}");
    let inputs = ["-f", "lavfi", "-i", &picture, "-f", "lavfi", "-i", &sound];
    let shape = ["-g", "60", "-pix_fmt", "yuv420p", "-c:a", "aac"];
    ffmpeg(&[&inputs[..], &shape, options].concat(), &path);
    path
}

const H264: [&str; 4] = ["-c:v", "libx264", "-preset", "veryfast"];
/// With open groups of frames, as the encoder makes them by itself.
const HEVC: [&str; 6] = [
    "-c:v",
    "libx265",
    "-preset",
    "ultrafast",
    "-x265-params",
    "log-level=error:bframes=4:open-gop=1:pools=2",
];

/// The seconds each frame is shown at, with its picture in gray.
fn frames(path: &Path) -> Vec<(f64, Vec<u8>)> {
    let report = probe(
        path,
        &["-select_streams", "v:0", "-show_entries", "packet=pts_time"],
    );
    let mut times: Vec<f64> = report["packets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|packet| packet["pts_time"].as_str().unwrap().parse().unwrap())
        .collect();
    times.sort_by(f64::total_cmp);
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-noautorotate", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-fps_mode", "passthrough"])
        .args(["-vf", "scale=160:90,format=gray", "-f", "rawvideo", "-"])
        .output()
        .unwrap();
    assert!(output.stderr.is_empty(), "{output:?}");
    let pictures: Vec<_> = output.stdout.chunks(WIDTH * HEIGHT).collect();
    assert_eq!(times.len(), pictures.len(), "{}", path.display());
    let pictures = pictures.into_iter().map(<[u8]>::to_vec);
    times.into_iter().zip(pictures).collect()
}

fn samples(path: &Path) -> Vec<f64> {
    let clock = ["-map", "0:a:0", "-af", "aresample=async=1:first_pts=0"];
    let bytes = decoded(path, &[&clock[..], &["-ac", "1", "-f", "s16le"]].concat());
    let pairs = bytes.as_chunks::<2>().0;
    pairs
        .iter()
        .map(|&pair| f64::from(i16::from_le_bytes(pair)))
        .collect()
}

fn difference(one: &[u8], other: &[u8]) -> u64 {
    let pairs = one.iter().zip(other);
    pairs.map(|(a, b)| u64::from(a.abs_diff(*b))).sum()
}

fn cut(start: f64, stop: f64) -> Cut {
    Cut { start, stop }
}

fn plan(source: &Path, kept: &[Cut], ends: Ends) -> Result<VideoCut, Obstacle> {
    plan_video_cut(source, kept, ends, &Cancel::default()).unwrap()
}

fn save(plan: &VideoCut, wanted: &str, source: &Path) -> PathBuf {
    let wanted = source.with_file_name(format!("{wanted}.{}", plan.extension()));
    match plan.save(&wanted, &Cancel::default(), &|_| {}) {
        Ok(path) => path,
        Err(Error::Failed {
            message, details, ..
        }) => panic!("{message}\n{details}"),
        Err(Error::Cancelled) => unreachable!(),
    }
}

/// Assert that `made` shows the frames of `source` within `kept`, each as long
/// after the first as there; returns how many are the same to the last bit.
fn assert_frames(source: &Path, made: &Path, kept: &[Cut]) -> usize {
    let all = frames(source);
    let made = frames(made);
    // A player counts from here, which can come before the first frame.
    let origin = probe(source, &["-show_format"])["format"]["start_time"].clone();
    let origin: f64 = origin.as_str().unwrap().parse().unwrap();
    let mut expected = Vec::new();
    let mut shown = 0.0;
    for part in kept {
        let inside =
            |time: f64| time - origin >= part.start - 1e-4 && time - origin < part.stop - 1e-4;
        let first = all.iter().position(|(time, _)| inside(*time)).unwrap();
        let count = all.iter().filter(|(time, _)| inside(*time)).count();
        for place in first..first + count {
            expected.push((shown + all[place].0 - all[first].0, place));
        }
        let after = all
            .get(first + count)
            .map_or(part.stop + origin, |next| next.0);
        shown += after - all[first].0;
    }
    assert_eq!(made.len(), expected.len());
    let mut same = 0;
    for ((time, picture), (wanted, place)) in made.iter().zip(expected) {
        assert!(
            (time - made[0].0 - wanted).abs() < 0.0015,
            "{time} {wanted}"
        );
        let to = |place: usize| all.get(place).map(|(_, other)| difference(picture, other));
        let here = to(place).unwrap();
        let beside = [place.checked_sub(1), Some(place + 1)];
        let nearest = beside.into_iter().flatten().filter_map(to).min();
        assert!(
            nearest.is_none_or(|nearest| here < nearest),
            "frame {place}"
        );
        same += usize::from(here == 0);
    }
    same
}

/// Seconds the sound of `made` at `at` lies behind what `source` has at `from`.
fn lag(source: &[f64], made: &[f64], from: f64, at: f64) -> f64 {
    let place = |seconds: f64| (seconds * 48_000.0).round() as usize;
    let heard = &made[place(at)..][..2400];
    let reach = 1500;
    let start = place(from) - reach;
    let closest = (0..2 * reach).min_by(|&one, &other| {
        let distance = |shift: usize| -> f64 {
            let there = &source[start + shift..][..heard.len()];
            there.iter().zip(heard).map(|(a, b)| (a - b).powi(2)).sum()
        };
        distance(one).total_cmp(&distance(other))
    });
    (reach as f64 - closest.unwrap() as f64) / 48_000.0
}

/// Parts of a video of thirty seconds have every frame, and those between key
/// frames are the source's own.
fn assert_exact(name: &str, codec: &[&str]) {
    let folder = tempfile::tempdir().unwrap();
    let source = video(folder.path(), name, 30, codec);
    let kept = [cut(1.3, 9.1), cut(11.05, 11.59), cut(14.5, 28.7)];
    let plan = plan(&source, &kept, Ends::Exact).unwrap();
    // Up to a group of frames at each end, a part within one as it is.
    assert!(plan.encoded_seconds() < 7.0);
    let made = save(&plan, "made", &source);
    let same = assert_frames(&source, &made, &kept);
    // From 2 to 8 and from 16 to 28, less the frames an open group shows before
    // its key frame.
    assert!(same >= 500, "{same}");

    let (before, after) = (samples(&source), samples(&made));
    for (from, at) in [(5.0, 3.7), (11.3, 8.05), (27.0, 20.84)] {
        let lag = lag(&before, &after, from, at);
        // Beside the packet, a part begins at a frame, not at the second asked.
        assert!(lag.abs() < HALF_PACKET + 0.02, "{lag} at {from}");
    }
}

#[test]
fn exact_parts_of_h264() {
    assert_exact("closed.mp4", &H264);
}

#[test]
fn exact_parts_of_h264_without_decoding_times() {
    assert_exact("closed.mkv", &H264);
}

#[test]
fn exact_parts_of_open_groups() {
    assert_exact("open.mp4", &HEVC);
}

/// A decoder that keeps to the standard starts over only where the splice is
/// marked, though FFmpeg's shows the frames either way.
#[test]
fn exact_parts_of_hevc_named_as_phones_do() {
    assert_exact("source.mov", &[&HEVC[..], &["-tag:v", "hvc1"]].concat());
}

#[test]
fn a_splice_into_an_open_group_is_marked() {
    let folder = tempfile::tempdir().unwrap();
    let source = video(folder.path(), "open.mp4", 12, &HEVC);
    let kept = [cut(1.0, 5.0), cut(7.0, 11.0)];
    let made = save(&plan(&source, &kept, Ends::Exact).unwrap(), "made", &source);
    let units = folder.path().join("units.hevc");
    let copied = [
        "-i",
        made.to_str().unwrap(),
        "-c",
        "copy",
        "-bsf:v",
        "hevc_mp4toannexb",
    ];
    ffmpeg(&copied, &units);
    let units = std::fs::read(units).unwrap();
    // BLA_N_LP in table 7-1 of H.265.
    let splices = units
        .windows(4)
        .filter(|unit| unit[..3] == [0, 0, 1] && unit[3] >> 1 == 18);
    assert_eq!(splices.count(), 2);
}

#[test]
fn exact_parts_of_open_groups_without_decoding_times() {
    assert_exact("open.mkv", &HEVC);
}

#[test]
fn exact_parts_of_a_broadcast() {
    assert_exact("broadcast.ts", &H264);
}

#[test]
fn a_part_that_begins_and_ends_with_the_file_encodes_nothing() {
    let folder = tempfile::tempdir().unwrap();
    for (name, codec) in [("whole.mp4", &H264[..]), ("whole.mkv", &HEVC)] {
        let source = video(folder.path(), name, 6, codec);
        let whole = [cut(0.0, 6.0)];
        let plan = plan(&source, &whole, Ends::Exact).unwrap();
        assert!(plan.encoded_seconds().abs() < f64::EPSILON);
        let made = save(&plan, "made", &source);
        assert_eq!(assert_frames(&source, &made, &whole), 180, "{name}");
    }
}

#[test]
fn parts_on_key_frames_are_copied_whole_and_say_where_they_are() {
    let folder = tempfile::tempdir().unwrap();
    for (name, codec) in [("closed.mp4", &H264[..]), ("open.mkv", &HEVC)] {
        let source = video(folder.path(), name, 16, codec);
        // The second and third widen until they meet.
        let kept = [cut(2.5, 3.5), cut(8.5, 9.0), cut(10.5, 11.0)];
        let plan = plan(&source, &kept, Ends::KeyFrames).unwrap();
        let parts = plan.parts();
        assert_eq!(parts.len(), 2, "{name}: {parts:?}");
        for (part, (start, stop)) in parts.iter().zip([(2.002, 4.004), (8.008, 12.012)]) {
            assert!((part.start - start).abs() < 0.002, "{name}: {part:?}");
            // An open group ends some frames before its key frame.
            assert!(
                (stop - 0.2..stop + 0.002).contains(&part.stop),
                "{name}: {part:?}"
            );
        }
        let made = save(&plan, "made", &source);
        let same = assert_frames(&source, &made, &parts);
        assert_eq!(same, frames(&made).len(), "{name}");
    }
}

#[test]
fn uneven_frames_keep_their_times() {
    let folder = tempfile::tempdir().unwrap();
    let uneven = [
        "-vf",
        "select='not(eq(mod(n,7),3)+eq(mod(n,11),5))'",
        "-fps_mode",
        "vfr",
    ];
    let source = video(
        folder.path(),
        "phone.mp4",
        14,
        &[&H264[..], &uneven].concat(),
    );
    let kept = [cut(1.1, 7.7), cut(9.3, 13.1)];
    let plan = plan(&source, &kept, Ends::Exact).unwrap();
    assert_frames(&source, &save(&plan, "made", &source), &kept);
}

#[test]
fn a_turned_video_stays_turned_and_keeps_its_tags() {
    let folder = tempfile::tempdir().unwrap();
    let flat = video(folder.path(), "flat.mp4", 8, &H264);
    let source = folder.path().join("turned.mp4");
    let turned = [
        "-display_rotation",
        "90",
        "-i",
        flat.to_str().unwrap(),
        "-c",
        "copy",
    ];
    let tags = [
        "-metadata",
        "title=Beach",
        "-metadata:s:a:0",
        "language=por",
    ];
    ffmpeg(&[&turned[..], &tags].concat(), &source);
    let made = save(
        &plan(&source, &[cut(1.0, 7.0)], Ends::Exact).unwrap(),
        "made",
        &source,
    );
    let report = probe(&made, &["-show_streams", "-show_format"]);
    assert_eq!(report["streams"][0]["side_data_list"][0]["rotation"], 90);
    assert_eq!(report["format"]["tags"]["title"], "Beach");
    assert_eq!(report["streams"][1]["tags"]["language"], "por");
}

#[test]
fn a_cut_video_is_turned_by_a_mark() {
    let folder = tempfile::tempdir().unwrap();
    for name in ["flat.mp4", "flat.mkv"] {
        let source = video(folder.path(), name, 4, &H264);
        let kept = [cut(1.0, 3.0)];
        let flat = plan(&source, &kept, Ends::Exact).unwrap();
        let own = frames(&save(&flat, "flat-made", &source));
        // Clockwise here, counterclockwise as FFmpeg tells it.
        for (turn, told) in [(Turn::Right, -90), (Turn::Left, 90), (Turn::Half, -180)] {
            let made = save(&flat.clone().turned(turn), "made", &source);
            let report = probe(&made, &["-show_streams"]);
            let marked = &report["streams"][0]["side_data_list"][0]["rotation"];
            assert_eq!(marked, told, "{name} {turn:?}");
            assert!(frames(&made) == own, "no frame of {name} is made again");
        }
        let turned = save(&flat.turned(Turn::Right), "turned", &source);
        let back = plan(&turned, &[cut(0.0, 1.0)], Ends::Exact).unwrap();
        let made = save(&back.turned(Turn::Left), "back", &turned);
        let report = probe(&made, &["-show_streams"]);
        let marked = &report["streams"][0]["side_data_list"][0]["rotation"];
        assert_eq!(marked.as_i64().unwrap_or(0), 0, "{name}");
    }
}

/// Interlaced or not, since no frame is encoded; the sound to the sample.
#[test]
fn whole_frames_are_copied_at_any_place() {
    const RATE: f64 = 8000.0;
    let folder = tempfile::tempdir().unwrap();
    let camera = ["-c:v", "mjpeg", "-q:v", "3", "-pix_fmt", "yuvj420p"];
    let studio = ["-c:v", "prores_ks", "-pix_fmt", "yuv422p10le"];
    let fields = ["-flags", "+ildct", "-field_order", "tt"];
    let sound = |codec| ["-c:a", codec, "-ac", "1", "-ar", "8000"];
    let studio = [&studio[..], &fields].concat();
    for (name, picture, codec, extension) in [
        ("old.avi", &camera[..], "pcm_u8", "mov"),
        ("old.mov", &camera, "pcm_mulaw", "mov"),
        ("camera.mkv", &camera, "pcm_s16le", "mkv"),
        ("studio.mov", &studio, "pcm_s24be", "mov"),
    ] {
        let source = video(folder.path(), name, 6, &[picture, &sound(codec)].concat());
        let kept = [cut(0.7, 2.3), cut(3.1, 5.05)];
        let plan = plan(&source, &kept, Ends::Exact).unwrap();
        assert_eq!(plan.extension(), extension, "{name}");
        assert!(plan.encoded_seconds() <= 0.0, "{name}");
        let made = save(&plan, "made", &source);
        assert_eq!(assert_frames(&source, &made, &kept), frames(&made).len());

        let (all, made) = (samples(&source), samples(&made));
        let place = |seconds: f64| (seconds * RATE).round() as usize;
        let mut shown = 0.0;
        for part in plan.parts() {
            // The ends, which Matroska rounds to the millisecond.
            let inside = 20..place(part.stop - part.start) - 20;
            let own = &all[place(part.start) + 20..][..inside.len()];
            let near = place(shown) + 20 - 8..=place(shown) + 20 + 8;
            let is_there = |at: usize| made[at..][..inside.len()] == *own;
            assert!(near.into_iter().any(is_there), "{name} {part:?}");
            shown += part.stop - part.start;
        }
        assert!(made.len().abs_diff(place(shown)) <= 16, "{name}");
    }
}

#[test]
fn what_cannot_be_joined_is_told_before_saving() {
    let folder = tempfile::tempdir().unwrap();
    let interlaced = [&H264[..], &["-flags", "+ildct+ilme"]].concat();
    let vorbis = [&H264[..], &["-c:a", "libvorbis"]].concat();
    for (name, options, obstacle) in [
        (
            "old.mpg",
            &["-c:v", "mpeg2video", "-r", "30", "-c:a", "mp2"][..],
            Obstacle::Picture,
        ),
        ("fields.mp4", &interlaced, Obstacle::Interlaced),
        ("sound.mkv", &vorbis, Obstacle::Sound),
    ] {
        let source = video(folder.path(), name, 4, options);
        let refused = plan(&source, &[cut(1.0, 3.0)], Ends::Exact);
        assert_eq!(refused.unwrap_err(), obstacle, "{name}");
    }
}

#[test]
fn parts_lie_within_the_video_and_in_its_order() {
    let folder = tempfile::tempdir().unwrap();
    let source = video(folder.path(), "short.mp4", 4, &H264);
    for refused in [
        &[][..],
        &[cut(5.0, 6.0)],
        &[cut(1.0, 9.0)],
        &[cut(2.0, 1.0)],
        &[cut(2.0, 3.0), cut(1.0, 1.5)],
    ] {
        let planned = plan_video_cut(&source, refused, Ends::Exact, &Cancel::default());
        assert!(planned.is_err(), "{refused:?}");
    }
    // The end as a player rounds it.
    let plan = plan(&source, &[cut(2.5, 4.04)], Ends::Exact).unwrap();
    assert!(plan.parts()[0].stop < 4.03);
}

#[test]
fn what_stays_behind_is_named() {
    let folder = tempfile::tempdir().unwrap();
    let video = video(folder.path(), "plain.mkv", 4, &H264);
    let captions = folder.path().join("captions.srt");
    std::fs::write(&captions, "1\n00:00:01,000 --> 00:00:02,000\nHello\n").unwrap();
    let source = folder.path().join("captions.mkv");
    let inputs = [
        "-i",
        video.to_str().unwrap(),
        "-i",
        captions.to_str().unwrap(),
    ];
    ffmpeg(
        &[&inputs[..], &["-map", "0", "-map", "1", "-c", "copy"]].concat(),
        &source,
    );
    let plan = plan(&source, &[cut(1.0, 3.0)], Ends::Exact).unwrap();
    assert_eq!(plan.left_out().collect::<Vec<_>>(), [LeftOut::Subtitles]);
}

#[test]
fn nothing_is_left_when_it_is_cancelled_or_the_source_changes() {
    let folder = tempfile::tempdir().unwrap();
    let source = video(folder.path(), "source.mp4", 8, &H264);
    let plan = plan(&source, &[cut(1.0, 7.0)], Ends::Exact).unwrap();
    let wanted = folder.path().join("made.mp4");
    let left = || std::fs::read_dir(folder.path()).unwrap().count();

    let cancel = Cancel::default();
    let cancelled = plan.save(&wanted, &cancel, &|done| {
        if done > 0.0 {
            cancel.cancel();
        }
    });
    assert_eq!(cancelled.unwrap_err(), Error::Cancelled);
    assert_eq!(left(), 1);

    let changed = plan.save(&wanted, &Cancel::default(), &|_| {
        // Still a video that cuts well, only another one.
        let file = std::fs::File::options().write(true).open(&source).unwrap();
        file.set_modified(std::time::UNIX_EPOCH).unwrap();
    });
    assert!(matches!(changed, Err(Error::Failed { .. })));
    assert_eq!(left(), 1);
}

/// FFmpeg finds the files of a list from its path as from a URL.
#[test]
fn parts_joined_in_url_like_folder() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().join("what? #1");
    std::fs::create_dir(&folder).unwrap();
    let source = video(&folder, "talk.mp4", 8, &H264);
    let kept = [cut(1.0, 3.0), cut(5.0, 8.0)];
    let made = save(&plan(&source, &kept, Ends::Exact).unwrap(), "made", &source);
    assert_frames(&source, &made, &kept);
}

#[test]
fn a_taken_name_is_not_written_over() {
    let folder = tempfile::tempdir().unwrap();
    let source = video(folder.path(), "source.mp4", 4, &H264);
    let plan = plan(&source, &[cut(1.0, 3.0)], Ends::Exact).unwrap();
    let before = std::fs::read(&source).unwrap();
    let made = plan.save(&source, &Cancel::default(), &|_| {}).unwrap();
    assert_eq!(made, folder.path().join("source-1.mp4"));
    assert_eq!(std::fs::read(&source).unwrap(), before);
}
