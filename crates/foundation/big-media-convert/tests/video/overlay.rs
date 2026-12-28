//! Pictures laid over a video.

use super::joined::{clip, joined, rate, turned_photo};
use super::music::{SONG, VOICE, heard_at};
use super::*;

const SIZE: (u32, u32) = (320, 240);

/// A yellow picture that shows nothing in its lower half, made in `folder`.
fn yellow(folder: &Path) -> PathBuf {
    let path = folder.join("it's [yellow], 1.png");
    let graph = "color=0xE0D020:s=80x60,format=rgba,geq=r=r(X\\,Y):g=g(X\\,Y):b=b(X\\,Y):\
                 a=255*lt(Y\\,30)";
    ffmpeg(&["-f", "lavfi", "-i", graph, "-frames:v", "1"], &path);
    path
}

/// `path` over the left half of a picture while its clip is at `shown`. Only
/// what is over the upper quarter can be seen.
fn over(path: &Path, shown: Cut) -> Overlay {
    Overlay {
        kind: OverlayKind::Drawn,
        path: path.to_owned(),
        shown,
        left: 0.0,
        top: 0.0,
        width: 0.5,
        height: 1.0,
    }
}

/// Where among the frames of the file at `path` the first quarter is yellow.
fn is_yellow(path: &Path) -> String {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-vf",
            "crop=iw/4:ih/4:iw/8:ih/8,scale=1:1:flags=area,format=rgb24",
        ])
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap();
    let (pixels, _) = output.stdout.as_chunks::<3>();
    let name = |[_, green, _]: &[u8; 3]| if *green > 150 { 'Y' } else { '.' };
    pixels.iter().map(name).collect()
}

#[test]
fn an_overlay_goes_with_the_cuts() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let options = [&["-r", "10", "-frames:v", "20"][..], &H264].concat();
    let path = quarters(folder, "clip.mkv", SIZE, 2.0, &options);
    let yellow = yellow(folder);
    let encoding = encoded(PictureCodec::H264);
    let mut whole = job(&path, VideoFormat::Mp4, Picture::Encoded(encoding));
    whole.originals = Originals::Delete;
    whole.entries[0].clip.overlays = vec![over(&yellow, cut(0.5, 1.2))];
    let made = converted(&whole);
    assert_eq!(is_yellow(&made.outputs[0]), ".....YYYYYYY........");
    assert!(made.original.unwrap().is_kept && path.exists());

    whole.entries[0].clip.cuts = vec![cut(0.2, 0.8), cut(1.0, 1.5)];
    assert_eq!(is_yellow(&output(&whole)), "...YYYYY...");
    // Each of these is encoded by itself.
    whole.entries[0].output.marked.in_marked_order = true;
    whole.entries[0].clip.cuts = vec![cut(1.0, 1.5), cut(0.2, 0.8)];
    assert_eq!(is_yellow(&output(&whole)), "YY......YYY");

    let photo = quarters(folder, "photo.png", SIZE, 0.04, &["-frames:v", "1"]);
    let mut clips = [
        clip(&photo, &[cut(0.0, 0.8)]),
        clip(&path, &[cut(1.0, 1.4)]),
    ];
    clips[0].overlays = vec![over(&yellow, cut(0.2, 0.5))];
    clips[1].overlays = vec![over(&yellow, cut(0.0, 1.1)), over(&yellow, cut(1.3, 9.0))];
    let film = output(&joined(&clips, SIZE, rate(10)));
    assert_eq!(is_yellow(&film), "..YYY...Y..Y");
}

#[test]
fn an_overlay_leaves_the_colors_around_it() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let yellow = yellow(folder);
    let full = ["-c:v", "mjpeg", "-q:v", "2", "-pix_fmt", "yuvj420p"];
    let deep = ["-c:v", "libx264", "-pix_fmt", "yuv420p10le"];
    let rgb = ["-c:v", "ffv1", "-pix_fmt", "bgr0"];
    let sources = [
        quarters(folder, "full.mov", SIZE, 0.2, &full),
        quarters(folder, "deep.mkv", SIZE, 0.2, &deep),
        quarters(folder, "rgb.mkv", SIZE, 0.2, &rgb),
        high_range(folder),
    ];
    for path in &sources {
        for codec in [PictureCodec::H264, PictureCodec::Hevc, PictureCodec::ProRes] {
            let format = if codec == PictureCodec::ProRes {
                VideoFormat::Mov
            } else {
                VideoFormat::Mp4
            };
            let mut job = job(path, format, Picture::Encoded(encoded(codec)));
            let plain = middles(&output(&job)).0;
            job.entries[0].clip.overlays = vec![over(&yellow, cut(0.0, 9.0))];
            let [first, others @ ..] = middles(&output(&job)).0;
            let is_near = |one: &[u8; 3], other: &[u8; 3]| {
                one.iter()
                    .zip(other)
                    .all(|(one, other)| one.abs_diff(*other) < 6)
            };
            let around = others.iter().zip(&plain[1..]);
            assert!(
                around.clone().all(|(one, other)| is_near(one, other)),
                "{path:?} {codec:?} {around:?}"
            );
            let is_high = path.ends_with("high.mkv") && codec != PictureCodec::H264;
            assert!(
                is_high || is_near(&first, &[0xE0, 0xD0, 0x20]),
                "{path:?} {codec:?} {first:?}"
            );
        }
    }
}

#[test]
fn an_overlay_needs_a_new_picture() {
    let folder = tempfile::tempdir().unwrap();
    let path = quarters(folder.path(), "clip.mkv", SIZE, 0.2, &H264);
    let mut kept = job(&path, VideoFormat::Mp4, Picture::Kept);
    kept.entries[0].clip.overlays = vec![over(&yellow(folder.path()), cut(0.0, 1.0))];
    assert!(converted(&kept).losses.contains(&Loss::PictureAsItWas));
    kept.entries[0].output.picture = Picture::Encoded(encoded(PictureCodec::H264));
    kept.entries[0].clip.overlays[0].width = f64::NAN;
    refusal(&kept);
}

#[test]
fn a_photo_fills_its_place_upright() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    // An MP4 of this does not tell the range of its colors, as many do not.
    let untold = [
        &["-vf", "format=yuv420p,setparams=range=unknown"][..],
        &H264,
    ]
    .concat();
    let path = quarters(folder, "clip.mp4", SIZE, 0.2, &untold);
    let mut job = job(
        &path,
        VideoFormat::Mp4,
        Picture::Encoded(encoded(PictureCodec::H264)),
    );
    let whole = |photo: &Path| Overlay {
        kind: OverlayKind::Photo,
        width: 1.0,
        ..over(photo, cut(0.0, 9.0))
    };
    let turned = turned_photo(folder, SIZE);
    job.entries[0].clip.overlays = vec![whole(&turned)];
    let made = output(&job);
    assert_eq!(seen(&made), ("BRWG".to_owned(), (320, 240)));
    assert_eq!(picture(&made)["pix_fmt"], "yuv420p");
    // In a corner, its last quarter is over the middle of the first of the video.
    job.entries[0].clip.overlays[0].width = 0.4;
    job.entries[0].clip.overlays[0].height = 0.4;
    assert_eq!(seen(&output(&job)).0, "GGBW");

    let half = yellow(folder);
    job.entries[0].clip.overlays = vec![whole(&half)];
    let (middles, _) = middles(&output(&job));
    assert!(middles[..2].iter().all(|[_, green, _]| *green > 150));
    assert!(middles[2][1] < 100, "{middles:?}");
}

/// A video whose first second is blue and whose second one is yellow, with the
/// tone [`SONG`] in all of it.
fn blue_then_yellow(folder: &Path) -> PathBuf {
    let path = folder.join("it's [blue]; 1.mp4");
    let graph = "color=0x2020C0:s=80x60:r=10:d=1[blue];color=0xE0D020:s=80x60:r=10:d=1[yellow];\
                 [blue][yellow]concat=n=2:v=1:a=0";
    let tone = format!("sine=frequency={SONG}:sample_rate=44100:duration=2,volume=4");
    ffmpeg(
        &[
            &["-f", "lavfi", "-i", graph, "-f", "lavfi", "-i", &tone][..],
            &["-c:a", "aac"],
            &H264,
        ]
        .concat(),
        &path,
    );
    path
}

fn playing(path: &Path, shown: Cut, from: f64, volume: f64) -> Overlay {
    Overlay {
        kind: OverlayKind::Video { from, volume },
        ..over(path, shown)
    }
}

#[test]
fn a_video_plays_over_another() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let options = [&["-r", "10", "-frames:v", "20"][..], &H264].concat();
    let path = quarters(folder, "clip.mkv", SIZE, 2.0, &options);
    let top = blue_then_yellow(folder);
    let encoding = encoded(PictureCodec::H264);
    let mut whole = job(&path, VideoFormat::Mp4, Picture::Encoded(encoding));
    whole.originals = Originals::Delete;
    whole.entries[0].clip.overlays = vec![playing(&top, cut(0.5, 1.5), 0.6, 0.0)];
    let made = converted(&whole);
    assert_eq!(is_yellow(&made.outputs[0]), ".........YYYYYY.....");
    assert!(made.original.unwrap().is_kept && path.exists());
    assert_eq!(codecs(&probe(&made.outputs[0]), "audio"), [""; 0]);

    // What is cut out of the one below takes its time along.
    whole.entries[0].clip.cuts = vec![cut(0.2, 0.8), cut(1.0, 1.5)];
    assert_eq!(is_yellow(&output(&whole)), "......YYYYY");
    whole.entries[0].output.marked.in_marked_order = true;
    whole.entries[0].clip.cuts = vec![cut(1.0, 1.5), cut(0.2, 0.8)];
    assert_eq!(is_yellow(&output(&whole)), "YYYYY......");
    // Its last picture stays.
    whole.entries[0].clip.cuts.clear();
    whole.entries[0].clip.overlays = vec![playing(&top, cut(0.2, 1.8), 1.5, 0.0)];
    assert_eq!(is_yellow(&output(&whole)), "..YYYYYYYYYYYYYYYY..");

    let photo = quarters(folder, "photo.png", SIZE, 0.04, &["-frames:v", "1"]);
    let mut clips = [
        clip(&photo, &[cut(0.0, 0.8)]),
        clip(&path, &[cut(1.0, 1.4)]),
    ];
    clips[0].overlays = vec![playing(&top, cut(0.1, 0.5), 0.8, 0.0)];
    clips[1].overlays = vec![playing(&top, cut(0.9, 1.3), 0.7, 0.0)];
    let film = output(&joined(&clips, SIZE, rate(10)));
    assert_eq!(is_yellow(&film), "...YY.....Y.");
}

/// The way up of each is FFmpeg's.
#[test]
fn a_video_over_another_is_upright() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let plain = quarters(folder, "plain.mp4", (160, 160), 0.3, &H264);
    let path = quarters(folder, "clip.mkv", (160, 160), 0.3, &H264);
    for rotation in ["0", "90", "180", "270"] {
        for flip in [&[][..], &["-display_hflip:v:0"]] {
            let turned = folder.join(format!("turned-{rotation}-{}.mp4", flip.len()));
            let plain = ["-i", plain.to_str().unwrap(), "-c", "copy"];
            let rotated = ["-display_rotation:v:0", rotation];
            ffmpeg(&[&rotated, flip, &plain].concat(), &turned);
            let encoding = encoded(PictureCodec::H264);
            let mut job = job(&path, VideoFormat::Mp4, Picture::Encoded(encoding));
            job.entries[0].clip.overlays = vec![Overlay {
                width: 1.0,
                ..playing(&turned, cut(0.0, 9.0), 0.0, 0.0)
            }];
            assert_eq!(
                seen(&output(&job)).0,
                seen(&turned).0,
                "{rotation} {flip:?}"
            );
        }
    }
}

#[test]
fn a_video_over_another_is_heard() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let voice = format!("sine=frequency={VOICE}:sample_rate=48000:duration=2,volume=4");
    let voice = [&["-f", "lavfi", "-i", &voice, "-ac", "1"][..], &H264].concat();
    let spoken = quarters(folder, "spoken.mov", SIZE, 2.0, &voice);
    let silent = quarters(folder, "silent.mkv", SIZE, 2.0, &H264);
    let top = blue_then_yellow(folder);
    for path in [&spoken, &silent] {
        let encoding = encoded(PictureCodec::H264);
        let mut job = job(path, VideoFormat::Mp4, Picture::Encoded(encoding));
        job.entries[0].clip.overlays = vec![playing(&top, cut(0.5, 1.5), 0.6, 1.0)];
        let made = output(&job);
        let (above, below) = (heard_at(&made, SONG), heard_at(&made, VOICE));
        let full = above[9];
        assert!(full > 1000.0, "{above:?}");
        assert!(
            above[..4].iter().all(|&level| level < full * 0.05),
            "{above:?}"
        );
        assert!(
            above[6..14].iter().all(|&level| level > full * 0.8),
            "{above:?}"
        );
        assert!(
            above[16..].iter().all(|&level| level < full * 0.05),
            "{above:?}"
        );
        let is_heard = below[1..18].iter().all(|&level| level > 1000.0);
        assert_eq!(is_heard, path == &spoken, "{below:?}");

        // Half of it is cut out, and the rest is heard sooner.
        job.entries[0].clip.cuts = vec![cut(1.0, 2.0)];
        let above = heard_at(&output(&job), SONG);
        assert!(
            above[1..4].iter().all(|&level| level > full * 0.8),
            "{above:?}"
        );
        assert!(
            above[6..].iter().all(|&level| level < full * 0.05),
            "{above:?}"
        );
    }
}
