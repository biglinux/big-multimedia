//! Parts of a picture that are hidden for a time.

use super::joined::{clip, joined, rate};
use super::*;

const SIZE: (u32, u32) = (320, 240);

/// A white video of ten pictures a second with a black line every 4 pixels.
fn lines(folder: &Path, seconds: u32) -> PathBuf {
    let path = folder.join("lines.mkv");
    let (width, height) = SIZE;
    let graph = format!("color=white:s={width}x{height}:r=10,drawgrid=w=4:h=4:t=1:c=black");
    let frames = (seconds * 10).to_string();
    let input = ["-f", "lavfi", "-i", &graph, "-frames:v", &frames];
    ffmpeg(&[&input[..], &H264].concat(), &path);
    path
}

/// A box of 80 by 60 pixels at these places: a second, and pixels from the left
/// and from the top.
fn cover(shown: Cut, places: &[(f64, f64, f64)]) -> Cover {
    let (width, height) = (f64::from(SIZE.0), f64::from(SIZE.1));
    let place = |&(second, left, top): &(f64, f64, f64)| Place {
        second,
        left: left / width,
        top: top / height,
    };
    Cover {
        is_blur: false,
        shown,
        width: 80.0 / width,
        height: 60.0 / height,
        places: places.iter().map(place).collect(),
    }
}

/// The brightness of every pixel of each frame, and the size of these.
fn frames(path: &Path) -> (Vec<Vec<u8>>, usize) {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-f", "image2pipe", "-c:v", "pgm", "-pix_fmt", "gray", "-"])
        .output()
        .unwrap();
    let header = |bytes: &[u8]| {
        let mut lines = bytes.splitn(4, |&byte| byte == b'\n');
        let size = lines.nth(1).unwrap();
        let (width, height) = std::str::from_utf8(size).unwrap().split_once(' ').unwrap();
        let size: (usize, usize) = (width.parse().unwrap(), height.parse().unwrap());
        (size, bytes.len() - lines.nth(1).unwrap().len())
    };
    let ((width, height), start) = header(&output.stdout);
    let frames = output.stdout.chunks(start + width * height);
    (frames.map(|frame| frame[start..].to_vec()).collect(), width)
}

/// The box around what is all black in a frame: left, top, right and bottom.
fn black(frame: &[u8], width: usize) -> Option<[usize; 4]> {
    let is_black = |x: usize, y: usize| {
        let row = &frame[y * width..][..width];
        let next = &frame[(y + 1) * width..][..width];
        row[x..x + 6]
            .iter()
            .chain(&next[x..x + 6])
            .all(|&light| light < 40)
    };
    let rows = frame.len() / width - 1;
    let found = (0..rows).flat_map(|y| (0..width - 5).map(move |x| (x, y)));
    found
        .filter(|&(x, y)| is_black(x, y))
        .fold(None, |around, (x, y)| {
            let [left, top, right, bottom] = around.unwrap_or([x, y, x + 6, y + 2]);
            Some([left.min(x), top.min(y), right.max(x + 6), bottom.max(y + 2)])
        })
}

/// Whether `found` hides all of `wanted` and not much more.
fn hides(found: Option<[usize; 4]>, wanted: [f64; 4]) -> bool {
    let is_between = |value: f64, least: f64, most: f64| (least..=most).contains(&value);
    found.is_some_and(|found| {
        let [left, top, right, bottom] = found.map(|side| side as f64);
        is_between(wanted[0] - left, -1.0, 4.0)
            && is_between(wanted[1] - top, -1.0, 4.0)
            && is_between(right - wanted[2], -1.0, 4.0)
            && is_between(bottom - wanted[3], -1.0, 4.0)
    })
}

fn covered(path: &Path, cover: Cover) -> VideoJob {
    let mut job = job(
        path,
        VideoFormat::Mp4,
        Picture::Encoded(encoded(PictureCodec::H264)),
    );
    job.entries[0].clip.covers = vec![cover];
    job
}

#[test]
fn a_cover_moves_and_goes_with_the_cuts() {
    let folder = tempfile::tempdir().unwrap();
    let path = lines(folder.path(), 3);
    let places = [(0.5, 20.0, 100.0), (1.5, 120.0, 100.0), (2.0, 120.0, 40.0)];
    let mut job = covered(&path, cover(cut(0.2, 2.8), &places));
    job.originals = Originals::Delete;
    // Where its left and top edges are at a second of the clip.
    let place = |second: f64| {
        let across = ((second - 0.5) * 100.0).clamp(0.0, 100.0) + 20.0;
        (across, 100.0 - ((second - 1.5) * 120.0).clamp(0.0, 60.0))
    };
    let check = |path: &Path, seconds: Vec<f64>| {
        let (frames, width) = frames(path);
        assert_eq!(frames.len(), seconds.len());
        for (frame, second) in frames.iter().zip(seconds) {
            let found = black(frame, width);
            if (0.19..2.79).contains(&second) {
                let (left, top) = place(second);
                let wanted = [left, top, left + 80.0, top + 60.0];
                assert!(hides(found, wanted), "{second}: {found:?} {wanted:?}");
            } else {
                assert_eq!(found, None, "{second}");
            }
        }
    };
    let tenths = |from: i32, to: i32| (from..to).map(|tenth| f64::from(tenth) / 10.0);
    let made = converted(&job);
    check(&made.outputs[0], tenths(0, 30).collect());
    assert!(made.original.unwrap().is_kept && path.exists());

    job.originals = Originals::Keep;
    job.entries[0].clip.cuts = vec![cut(0.0, 0.8), cut(1.2, 1.9)];
    check(&output(&job), tenths(0, 8).chain(tenths(12, 19)).collect());

    let mut film = clip(&path, &[cut(0.6, 1.2)]);
    film.covers.clone_from(&job.entries[0].clip.covers);
    let film = joined(&[clip(&path, &[cut(0.0, 0.1)]), film], SIZE, rate(10));
    let seconds = std::iter::once(0.0).chain(tenths(6, 12)).collect();
    check(&output(&film), seconds);
}

/// A photo is one picture however long it is shown.
#[test]
fn a_cover_comes_and_goes_over_a_photo() {
    let folder = tempfile::tempdir().unwrap();
    let path = lines(folder.path(), 1);
    let photo = folder.path().join("photo.png");
    let first = ["-i", path.to_str().unwrap(), "-frames:v", "1"];
    ffmpeg(&first, &photo);
    let mut shown = clip(&photo, &[cut(0.0, 2.0)]);
    shown.turn = Turn::Half;
    shown.covers = vec![cover(cut(0.5, 1.5), &[(0.0, 20.0, 40.0)])];
    let film = joined(&[shown, clip(&path, &[cut(0.0, 0.5)])], SIZE, rate(10));
    let (frames, width) = frames(&output(&film));
    assert_eq!(frames.len(), 25);
    for (number, frame) in frames.iter().enumerate() {
        let found = black(frame, width);
        if (5..15).contains(&number) {
            let wanted = [220.0, 140.0, 300.0, 200.0];
            assert!(hides(found, wanted), "{number}: {found:?}");
        } else {
            assert_eq!(found, None, "{number}");
        }
    }
}

#[test]
fn a_cover_stays_on_what_it_hides() {
    let folder = tempfile::tempdir().unwrap();
    let path = lines(folder.path(), 1);
    let mut job = covered(&path, cover(cut(0.0, 9.0), &[(0.0, 100.0, 60.0)]));
    let made = |job: &VideoJob| {
        let (frames, width) = frames(&output(job));
        black(&frames[3], width)
    };
    let whole = [100.0, 60.0, 180.0, 120.0];
    assert!(hides(made(&job), whole));
    job.entries[0].clip.look.is_steady = true;
    assert!(hides(made(&job), whole));
    job.entries[0].clip.look.effects = vec![PictureEffect::Sharpness(20.0)];
    assert!(hides(made(&job), whole));

    let clip = &mut job.entries[0].clip;
    clip.look = Look::NONE;
    clip.crop = Some(Crop {
        left: 40,
        top: 20,
        width: 200,
        height: 120,
    });
    assert!(hides(made(&job), [60.0, 40.0, 140.0, 100.0]));
    // Clockwise, the top becomes the right side.
    job.entries[0].clip.turn = Turn::Right;
    assert!(hides(made(&job), [20.0, 60.0, 80.0, 140.0]));
    job.entries[0].clip.is_mirrored = true;
    assert!(hides(made(&job), [40.0, 60.0, 100.0, 140.0]));

    // Cropped to less than the box, which leaves the last 20 pixels in sight.
    let clip = &mut job.entries[0].clip;
    (clip.turn, clip.is_mirrored) = (Turn::None, false);
    clip.crop = Some(Crop {
        left: 150,
        top: 64,
        width: 50,
        height: 50,
    });
    clip.covers[0].width = 1.0;
    clip.covers[0].places[0].left = -140.0 / 320.0;
    assert!(hides(made(&job), [0.0, 0.0, 30.0, 50.0]));
}

#[test]
fn a_blur_leaves_no_line_to_read() {
    let folder = tempfile::tempdir().unwrap();
    let path = lines(folder.path(), 1);
    let mut blur = cover(cut(0.0, 9.0), &[(0.0, 100.0, 60.0)]);
    blur.is_blur = true;
    let mut job = covered(&path, blur);
    let (hidden, width) = frames(&output(&job));
    job.entries[0].clip.covers.clear();
    let (plain, _) = frames(&output(&job));
    let row = |frame: &[u8], y: usize| frame[y * width..][..width].to_vec();
    let steps = |row: &[u8]| row.windows(2).map(|pair| pair[0].abs_diff(pair[1])).max();
    let inside = row(&hidden[5], 90);
    assert!(
        steps(&inside[104..176]) < Some(20),
        "{:?}",
        &inside[100..180]
    );
    assert!(steps(&row(&plain[5], 90)[104..176]) > Some(150));
    let near = |one: &[u8], other: &[u8]| {
        one.iter()
            .zip(other)
            .all(|(one, other)| one.abs_diff(*other) < 24)
    };
    assert!(near(&row(&hidden[5], 30), &row(&plain[5], 30)));
    assert!(near(&inside[..90], &row(&plain[5], 90)[..90]));
}

#[test]
fn a_cover_needs_a_new_picture() {
    let folder = tempfile::tempdir().unwrap();
    let path = lines(folder.path(), 1);
    let mut job = covered(&path, cover(cut(0.0, 1.0), &[(0.0, 0.0, 0.0)]));
    job.entries[0].output.picture = Picture::Kept;
    assert!(converted(&job).losses.contains(&Loss::PictureAsItWas));
    job.entries[0].output.picture = Picture::Encoded(encoded(PictureCodec::H264));
    let whole = job.clone();
    let wrong: [fn(&mut Cover); 4] = [
        |cover| cover.width = f64::NAN,
        |cover| cover.places.clear(),
        |cover| cover.places.push(cover.places[0]),
        |cover| cover.places[0].left = f64::INFINITY,
    ];
    for change in wrong {
        let mut job = whole.clone();
        change(&mut job.entries[0].clip.covers[0]);
        refusal(&job);
    }
}

/// Pictures as a decoder and a photo have them.
#[test]
fn a_player_hides_the_same() {
    let folder = tempfile::tempdir().unwrap();
    let path = lines(folder.path(), 2);
    let places = [(0.5, 20.0, 100.0), (1.5, 120.0, 40.0)];
    let cover = cover(cut(0.2, 1.8), &places);
    let shown = folder.path().join("shown.mkv");
    for pixels in ["yuv420p", "nv12", "p010le", "yuv420p10le", "bgr0"] {
        let filters = cover_filters(from_ref(&cover), SIZE, pixels).unwrap();
        let filters = format!("format={pixels},{filters}");
        let input = ["-y", "-i", path.to_str().unwrap(), "-vf", &filters];
        ffmpeg(&[&input[..], &["-c:v", "ffv1"]].concat(), &shown);
        let (frames, width) = frames(&shown);
        for (tenth, frame) in (0..20).map(f64::from).zip(&frames) {
            let second = tenth / 10.0;
            let found = black(frame, width);
            if (0.19..1.79).contains(&second) {
                let (left, top) = cover.at(second);
                let (left, top) = (left * 320.0, top * 240.0);
                let wanted = [left, top, left + 80.0, top + 60.0];
                assert!(hides(found, wanted), "{pixels} {second}: {found:?}");
            } else {
                assert_eq!(found, None, "{pixels} {second}");
            }
        }
        assert_eq!(frames.len(), 20);
    }
    assert_eq!(cover_filters(&[], SIZE, "nv12"), None);
}
