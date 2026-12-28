//! Sources whose picture and sound begin apart, or whose frames stay for long.

use super::*;

/// Six seconds of the frames of [`counted`] and of a tone. The picture and the
/// tone begin at the second given for each.
fn apart(folder: &Path, name: &str, picture_at: &str, tone_at: &str) -> PathBuf {
    let path = folder.join(name);
    let picture = "color=s=64x64:r=25:d=6,format=gray,geq=lum='20+4*mod(N,50)'";
    ffmpeg(
        &[
            &["-itsoffset", picture_at, "-f", "lavfi", "-i", picture][..],
            &[
                "-itsoffset",
                tone_at,
                "-f",
                "lavfi",
                "-i",
                "sine=r=48000:d=6",
            ],
            &["-map", "0", "-map", "1", "-pix_fmt", "yuv420p"],
            &["-c:v", "libx264", "-crf", "1", "-g", "25", "-c:a", "mp2"],
        ]
        .concat(),
        &path,
    );
    path
}

/// The second at which the first frame of the file at `path` is shown, and the
/// one its tone is heard from.
fn beginnings(path: &Path) -> (f64, f64) {
    let options = [
        "-select_streams",
        "v:0",
        "-show_entries",
        "packet=pts_time:format=start_time",
    ];
    let report = tools::probe(path, &options);
    let times = report["packets"].as_array().unwrap().iter();
    let times = times.map(|packet| packet["pts_time"].as_str().unwrap().parse::<f64>().unwrap());
    let level = "aresample=async=1:min_hard_comp=0.01:first_pts=0,aeval=abs(val(0))";
    let sound = filtered_samples(path, level);
    let tone = sound.iter().position(|&level| level > 1000).unwrap();
    // FFmpeg counts from what comes first in the file.
    let origin = report["format"]["start_time"].as_str().unwrap();
    let origin: f64 = origin.parse().unwrap();
    let tone = origin + tone as f64 / RATE as f64;
    (times.fold(f64::MAX, f64::min), tone)
}

#[test]
fn sound_and_picture_of_a_broadcast_stay_together() {
    let folder = tempfile::tempdir().unwrap();
    let whole = |job: VideoJob| job;
    let louder = |mut job: VideoJob| {
        job.entries[0].output.effects.volume = 1.5;
        job
    };
    let small = |job| limited(job, 400_000, Fitting::Detail);
    let part = |mut job: VideoJob| {
        job.entries[0].clip.cuts = vec![cut(0.0, 3.0), cut(4.0, 5.0)];
        job
    };
    let changes: [(&str, &dyn Fn(VideoJob) -> VideoJob); 4] = [
        ("whole", &whole),
        ("louder", &louder),
        ("small", &small),
        ("part", &part),
    ];
    for (name, picture_at, tone_at) in [("news.ts", "0", "1.5"), ("live.ts", "1.5", "0")] {
        let path = apart(folder.path(), name, picture_at, tone_at);
        let (picture_at, tone_at): (f64, f64) =
            (picture_at.parse().unwrap(), tone_at.parse().unwrap());
        for (change, changed) in &changes {
            for delay in [0.0, 0.4, -0.4] {
                let h264 = Picture::Encoded(encoded(PictureCodec::H264));
                let mut job = changed(job(&path, VideoFormat::Mp4, h264));
                job.entries[0].clip.sound_delay = delay;
                let (picture, tone) = beginnings(&output(&job));
                // A cut shows its first frame from its start.
                let shown = if *change == "part" { 0.0 } else { picture_at };
                let told = format!("{name} {change} {delay}: {picture} {tone}");
                assert!((picture - shown).abs() < 0.06, "{told}");
                assert!((tone - (tone_at + delay).max(0.0)).abs() < 0.06, "{told}");
            }
        }
    }
}

/// What a recorder that begins during a broadcast writes first cannot be decoded.
#[test]
fn a_recording_begun_anywhere_stays_together() {
    let folder = tempfile::tempdir().unwrap();
    let options = ["-g", "50", "-sc_threshold", "0", "-c:a", "mp2"];
    let path = counted(folder.path(), "whole.ts", 8.0, 8.0, &options);
    let whole = std::fs::read(&path).unwrap();
    let packets = whole.len() / 188;
    let path = folder.path().join("begun.ts");
    std::fs::write(&path, &whole[packets / 6 * 188..]).unwrap();
    let h264 = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&path, VideoFormat::Mp4, h264);
    let first = numbers(&output(&job))[0];
    assert!(first.0 > 0.1, "{first:?}");
    job.entries[0].output.effects.volume = 1.5;
    let again = numbers(&output(&job))[0];
    assert!((first.0 - again.0).abs() < 0.03, "{first:?} {again:?}");
    assert_eq!(first.1, again.1);
}

/// The recording of a screen: a frame every four seconds.
#[test]
fn a_frame_that_stays_is_shown_when_it_was() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("screen.mkv");
    let slides = "color=s=64x64:r=1/4:d=20,format=gray,geq=lum='20+4*N'";
    ffmpeg(
        &[
            &[
                "-f",
                "lavfi",
                "-i",
                slides,
                "-f",
                "lavfi",
                "-i",
                "sine=d=20",
            ][..],
            &["-pix_fmt", "yuv420p", "-c:v", "libx264", "-crf", "1"],
        ]
        .concat(),
        &path,
    );
    let shown = |parts: &[Cut], rate: Option<u32>| {
        let encoding = PictureEncoding {
            rate: rate.map(|frames| FrameRate { frames, seconds: 1 }),
            ..encoded(PictureCodec::H264)
        };
        let mut job = job(&path, VideoFormat::Mp4, Picture::Encoded(encoding));
        job.entries[0].clip.cuts = parts.to_vec();
        numbers(&output(&job))
    };
    for (parts, wanted) in [
        (
            &[][..],
            &[(0.0, 0), (4.0, 1), (8.0, 2), (12.0, 3), (16.0, 4)][..],
        ),
        (&[cut(1.0, 2.0)], &[(0.0, 0)]),
        (
            &[cut(1.0, 5.5), cut(10.0, 13.0)],
            &[(0.0, 0), (3.0, 1), (4.5, 2), (6.5, 3)],
        ),
    ] {
        let found = shown(parts, None);
        assert_eq!(found.len(), wanted.len(), "{found:?} {wanted:?}");
        for (found, wanted) in found.iter().zip(wanted) {
            assert_eq!(found.1, wanted.1, "{found:?} {wanted:?}");
            assert!((found.0 - wanted.0).abs() < 0.01, "{found:?} {wanted:?}");
        }
    }
    // None is blended from two.
    let faster = shown(&[], Some(10));
    let changes: Vec<_> = faster
        .windows(2)
        .filter(|pair| pair[0].1 != pair[1].1)
        .collect();
    assert_eq!(changes.len(), 4, "{changes:?}");
    assert!(
        changes
            .iter()
            .zip(1..)
            .all(|(pair, slide)| { (pair[1].0 - 4.0 * f64::from(slide)).abs() < 0.11 })
    );
}
