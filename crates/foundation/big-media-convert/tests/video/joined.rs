//! Clips and photos that become one video.

use big_audio_effects::noise_reduction::NoiseModel;
use big_media_convert::Noise;

use super::*;

const FULL_HEIGHT: (u32, u32) = (320, 240);

pub(super) fn rate(frames: u32) -> FrameRate {
    FrameRate { frames, seconds: 1 }
}

pub(super) fn clip(path: &Path, cuts: &[Cut]) -> Clip {
    Clip {
        cuts: cuts.to_vec(),
        ..Clip::new(path.to_owned())
    }
}

/// A job for one video of `size` made of `clips`.
pub(super) fn joined(clips: &[Clip], size: (u32, u32), rate: FrameRate) -> VideoJob {
    let picture = Picture::Encoded(encoded(PictureCodec::H264));
    let mut job = job(&clips[0].path, VideoFormat::Mp4, picture);
    job.entries[0].clip = clips[0].clone();
    job.entries[0].film = Some(Film {
        then: clips[1..].to_vec(),
        size,
        rate,
    });
    job.entries[0].output.name = Some("film".into());
    job
}

/// A photo of `size` whose `Exif` says to turn it a quarter to the right.
pub(super) fn turned_photo(folder: &Path, size: (u32, u32)) -> PathBuf {
    let path = quarters(folder, "turned.jpg", size, 0.04, &["-frames:v", "1"]);
    let photo = std::fs::read(&path).unwrap();
    let orientation = b"\x01\x12\0\x03\0\0\0\x01\0\x06\0\0";
    let exif = [&b"Exif\0\0MM\0*\0\0\0\x08\0\x01"[..], orientation, &[0; 4]].concat();
    let length = u16::try_from(exif.len() + 2).unwrap().to_be_bytes();
    let turned = [&photo[..2], b"\xFF\xE1", &length, &exif, &photo[2..]].concat();
    std::fs::write(&path, turned).unwrap();
    path
}

/// The headers of the pictures of the H.264 file at `path`, each once.
fn headers(path: &Path) -> BTreeSet<Vec<u8>> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-c", "copy", "-bsf:v", "h264_mp4toannexb"])
        .args(["-f", "h264", "-"])
        .output()
        .unwrap();
    let mut headers = BTreeSet::new();
    let mut unit: Vec<u8> = Vec::new();
    for &byte in output.stdout.iter().chain(&[0, 0, 1]) {
        unit.push(byte);
        if unit.ends_with(&[0, 0, 1]) {
            unit.truncate(unit.len() - 3);
            if unit.first().is_some_and(|kind| matches!(kind & 31, 7 | 8)) {
                let end = unit.iter().rposition(|&byte| byte != 0).unwrap();
                headers.insert(unit[..=end].to_vec());
            }
            unit.clear();
        }
    }
    headers
}

/// The loudest sample in each tenth of a second of the file at `path`.
pub(super) fn loudest(path: &Path) -> Vec<u16> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-ar", "48000", "-ac", "1"])
        .args(["-f", "s16le", "-c:a", "pcm_s16le", "-"])
        .output()
        .unwrap();
    // The middle of each, since AAC spreads what begins or ends there.
    let tenths = output.stdout.chunks(2 * RATE / 10);
    let middles = tenths.map(|tenth| &tenth[tenth.len() / 4..tenth.len() * 3 / 4]);
    middles
        .map(|middle| {
            let samples = middle.as_chunks::<2>().0.iter();
            let samples = samples.map(|&pair| i16::from_le_bytes(pair).unsigned_abs());
            samples.max().unwrap_or(0)
        })
        .collect()
}

#[test]
fn clips_follow_each_other_to_the_frame() {
    let folder = tempfile::tempdir().unwrap();
    let first = counted(folder.path(), "first.mov", 2.0, 2.0, &[]);
    let silent = folder.path().join("silent.mkv");
    let without_sound = ["-i", first.to_str().unwrap(), "-c", "copy", "-an"];
    ffmpeg(&without_sound, &silent);
    let photo = folder.path().join("photo.png");
    let gray = [
        "-f",
        "lavfi",
        "-i",
        "color=0x929292:s=64x64",
        "-frames:v",
        "1",
    ];
    ffmpeg(&gray, &photo);
    let clips = [
        clip(&first, &[cut(0.4, 1.0), cut(1.6, 2.0)]),
        clip(&silent, &[cut(1.0, 1.4)]),
        clip(&photo, &[cut(0.0, 0.6)]),
        clip(&first, &[cut(0.2, 0.6)]),
    ];
    let output = output(&joined(&clips, (64, 64), rate(25)));
    let (times, numbers): (Vec<_>, Vec<_>) = numbers(&output).into_iter().unzip();
    let photo = numbers[35];
    let expected = (10..25).chain(40..50).chain(25..35).chain([photo; 15]);
    assert_eq!(numbers, expected.chain(5..15).collect::<Vec<_>>());
    let is_on_time = |(place, time): (usize, &f64)| (time - place as f64 * FRAME).abs() < 0.001;
    assert!(times.iter().enumerate().all(is_on_time), "{times:?}");
    let levels = loudest(&output);
    let heard = levels[..24].iter().map(|&sample| sample > 300);
    let expected = [vec![true; 10], vec![false; 10], vec![true; 4]].concat();
    assert_eq!(heard.collect::<Vec<_>>(), expected);
    let lasts: f64 = tracks(&probe(&output), "audio")[0]["duration"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((lasts - 2.4).abs() < 0.001, "{lasts}");
}

#[test]
fn every_kind_of_clip_gets_one_shape() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let small = quarters(folder, "small.mkv", (160, 120), 0.2, &H264);
    let deep = ["-c:v", "libx265", "-pix_fmt", "yuv420p10le", "-r", "50"];
    let deep = quarters(folder, "deep.mkv", (180, 240), 0.2, &deep);
    let photo = quarters(folder, "photo.jpg", (600, 800), 0.04, &["-frames:v", "1"]);
    let drawn = quarters(folder, "drawn.png", (333, 251), 0.04, &["-frames:v", "1"]);
    let turned = turned_photo(folder, (640, 480));
    let kept = |name: &str, photo: &[u8]| {
        let path = folder.join(name);
        std::fs::write(&path, photo).unwrap();
        path
    };
    // Six pictures of 64 by 64, turned a quarter to the right.
    let tiled = kept("tiled.heic", include_bytes!("tiles.heic"));
    // 151 by 113, of which more is stored than shown.
    let odd = kept("odd.heic", include_bytes!("odd.heic"));
    let high = high_range(folder);
    let changed = |path: &Path, change: fn(&mut Clip)| {
        let mut clip = clip(path, &[cut(0.0, 0.2)]);
        change(&mut clip);
        clip
    };
    let clips = [
        (changed(&small, |_| {}), "RGBW"),
        (changed(&deep, |_| {}), "RGBW"),
        (changed(&photo, |clip| clip.fill = Fill::Covering), "RGBW"),
        (changed(&drawn, |clip| clip.is_mirrored = true), "GRWB"),
        (changed(&turned, |_| {}), "BRWG"),
        (changed(&tiled, |_| {}), "BRWG"),
        (changed(&odd, |_| {}), "RGBW"),
        (changed(&small, |clip| clip.turn = Turn::Half), "WBGR"),
    ];
    for (clip, corners) in &clips {
        let output = output(&joined(from_ref(clip), FULL_HEIGHT, rate(30)));
        assert_eq!(seen(&output), ((*corners).to_owned(), (320, 240)));
        assert_eq!(frames(&output), 6);
    }
    let mut clips: Vec<_> = clips.map(|(clip, _)| clip).to_vec();
    clips.push(changed(&high, |_| {}));
    let output = output(&joined(&clips, FULL_HEIGHT, rate(30)));
    assert_eq!(frames(&output), 54);
    // Players take the headers of the first clip for all of the video.
    assert_eq!(headers(&output).len(), 2);
}

#[test]
fn a_film_of_kept_pictures_gets_a_new_one() {
    let folder = tempfile::tempdir().unwrap();
    let path = counted(folder.path(), "clip.mov", 1.0, 1.0, &[]);
    let clips = [clip(&path, &[]), clip(&path, &[cut(0.2, 0.6)])];
    let mut job = joined(&clips, (64, 64), rate(25));
    job.entries[0].output.picture = Picture::Kept;
    let source = || VideoSource::open(&path, &Cancel::default()).unwrap();
    let outlook = job.entries[0].outlook(&[source(), source()]).unwrap();
    assert!(outlook.losses.contains(&Loss::PictureAsItWas));
    let film = converted(&job);
    assert_eq!(film.losses, outlook.losses);
    assert_eq!(numbers(&film.outputs[0]).len(), 35);
}

#[test]
fn tracks_a_film_has_no_place_for_are_told() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path());
    let source = || VideoSource::open(&path, &Cancel::default()).unwrap();
    let lost = [Loss::FilmSubtitles, Loss::FilmSounds];
    let mut job = joined(&[clip(&path, &[]), clip(&path, &[])], (160, 90), rate(25));
    let losses = converted(&job).losses;
    assert!(lost.iter().all(|loss| losses.contains(loss)), "{losses:?}");
    // What the person left out is not missed.
    let own = source();
    let sounds = own.sounds().into_iter().skip(1).map(|track| track.stream);
    let subtitles = own.subtitles().iter().map(|track| track.stream);
    let left_out: BTreeSet<_> = sounds.chain(subtitles).collect();
    job.entries[0].clip.left_out.clone_from(&left_out);
    job.entries[0].film.as_mut().unwrap().then[0].left_out = left_out;
    let losses = job.entries[0].outlook(&[own, source()]).unwrap().losses;
    assert!(!lost.iter().any(|loss| losses.contains(loss)), "{losses:?}");
}

#[test]
fn a_film_stays_under_its_limit() {
    let folder = tempfile::tempdir().unwrap();
    let busy = busy(folder.path());
    let photo = quarters(
        folder.path(),
        "photo.jpg",
        (600, 800),
        0.04,
        &["-frames:v", "1"],
    );
    let clips = [
        clip(&photo, &[cut(0.0, 1.0)]),
        clip(&busy, &[]),
        clip(&busy, &[]),
    ];
    let job = joined(&clips, FULL_HEIGHT, rate(25));
    let whole = converted(&job);
    // Its sound takes nearly half of it, and cannot take much less.
    let limit = whole.sizes[0] * 4 / 5;
    let one = converted(&limited(job.clone(), limit, Fitting::Detail));
    assert_eq!(one.outputs.len(), 1);
    let used = one.sizes[0] as f64 / limit as f64;
    assert!((0.85..=1.0).contains(&used), "{used}");
    let limit = whole.sizes[0] / 3;
    let several = converted(&limited(job, limit, Fitting::Files));
    assert!(several.outputs.len() > 2, "{:?}", several.sizes);
    assert!(several.sizes.iter().all(|&size| size <= limit));
    let all = frames(&whole.outputs[0]);
    assert_eq!(frames(&one.outputs[0]), all);
    assert_eq!(
        several.outputs.iter().map(|path| frames(path)).sum::<u32>(),
        all
    );
}

#[test]
fn sources_of_a_film_are_never_removed() {
    let folder = tempfile::tempdir().unwrap();
    let small = quarters(folder.path(), "small.mkv", (160, 120), 0.2, &H264);
    let other = quarters(folder.path(), "other.mkv", (160, 120), 0.2, &H264);
    let mut job = joined(
        &[clip(&small, &[]), clip(&other, &[])],
        FULL_HEIGHT,
        rate(25),
    );
    let picture = Picture::Encoded(encoded(PictureCodec::H264));
    job.entries.push(
        super::job(&other, VideoFormat::Mp4, picture)
            .entries
            .remove(0),
    );
    job.entries.swap(0, 1);
    job.originals = Originals::Delete;
    let remove = |path: &Path| std::fs::remove_file(path);
    let made = convert_videos(&job, None, &Cancel::default(), &|_| {}, &remove);
    assert!(made.iter().all(Result::is_ok), "{made:?}");
    assert_eq!(
        names(folder.path()),
        ["film.mp4", "other.mkv", "other.mp4", "small.mkv"]
    );
}

/// Two clips are encoded at once, each with files of its own for FFmpeg.
#[test]
fn each_clip_has_its_own_look() {
    let folder = tempfile::tempdir().unwrap();
    let small = quarters(folder.path(), "small.mkv", (160, 120), 0.2, &H264);
    let shades = ["0.2", "0.4", "0.6", "0.8"];
    let clips = shades.map(|shade| {
        let table = folder.path().join(format!("{shade}.cube"));
        let everywhere = format!("{shade} {shade} {shade}\n").repeat(8);
        std::fs::write(&table, format!("LUT_3D_SIZE 2\n{everywhere}")).unwrap();
        let mut clip = clip(&small, &[cut(0.0, 0.2)]);
        clip.look.table = Some(table);
        clip
    });
    let output = output(&joined(&clips, FULL_HEIGHT, rate(25)));
    let shown = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(&output)
        .args(["-vf", "scale=1:1:flags=area,format=rgb24"])
        .args(["-f", "rawvideo", "-"])
        .output()
        .unwrap()
        .stdout;
    assert_eq!(shown.len(), 20 * 3);
    let wanted = shades.map(|shade| (shade.parse::<f64>().unwrap() * 255.0) as u8);
    for (frames, wanted) in shown.chunks(5 * 3).zip(wanted) {
        let is_right = |shade: &u8| shade.abs_diff(wanted) < 3;
        assert!(frames.iter().all(is_right), "{shown:?}");
    }
}

#[test]
fn the_copy_behind_a_clip_is_darker() {
    let folder = tempfile::tempdir().unwrap();
    for pixels in ["yuv420p", "yuv420p10le"] {
        let path = folder.path().join(format!("{pixels}.mkv"));
        let red = "color=0xB03028:s=40x240:d=0.2,scale=out_color_matrix=bt709";
        let input = ["-f", "lavfi", "-i", red, "-colorspace", "bt709"];
        let encoder = ["-c:v", "ffv1", "-pix_fmt", pixels];
        ffmpeg(&[&input[..], &encoder].concat(), &path);
        let output = output(&joined(&[clip(&path, &[])], FULL_HEIGHT, rate(25)));
        for pixel in middles(&output).0 {
            // Seven tenths of 0xB0, 0x30 and 0x28.
            let is_near = |(one, other): (&u8, u8)| one.abs_diff(other) < 5;
            assert!(pixel.iter().zip([123, 34, 28]).all(is_near), "{pixel:?}");
        }
    }
}

/// A clip on its own keeps to its volume and levels as one among others does.
#[test]
fn each_clip_has_its_own_sound() {
    let folder = tempfile::tempdir().unwrap();
    let tone = with_sound(
        folder.path(),
        "tone.mov",
        "sine=frequency=1000:sample_rate=48000:duration=1",
        "pcm_s16le",
    );
    let whole = clip(&tone, &[cut(0.0, 0.4)]);
    let mut halved = whole.clone();
    halved.effects.volume = 0.5;
    let mut lowered = whole.clone();
    // The band at 1 kHz.
    lowered.effects.equalizer[5] = -12.0;
    let film = output(&joined(&[whole, halved, lowered], (64, 64), rate(25)));
    let levels = loudest(&film);
    let as_first = |tenth: usize| f64::from(levels[tenth]) / f64::from(levels[2]);
    assert!((as_first(6) - 0.5).abs() < 0.03, "{levels:?}");
    assert!((as_first(10) - 0.25).abs() < 0.03, "{levels:?}");

    let mut alone = job(&tone, VideoFormat::Mov, Picture::Kept);
    alone.entries[0].clip.effects.volume = 0.5;
    let halved = loudest(&output(&alone))[2];
    let share = f64::from(halved) / f64::from(loudest(&tone)[2]);
    assert!((share - 0.5).abs() < 0.01, "{share}");
}

/// A quiet clip and a loud one come out as loud as each other, before what the
/// person changes in the volume of one.
#[test]
fn each_clip_comes_to_the_standard_volume() {
    let folder = tempfile::tempdir().unwrap();
    let [quiet, loud] = [0.05, 1.0].map(|volume| {
        let tone = format!("sine=frequency=1000:sample_rate=48000:duration=1,volume={volume}");
        let name = format!("{volume}.mov");
        let tone = with_sound(folder.path(), &name, &tone, "pcm_s16le");
        let mut clip = clip(&tone, &[cut(0.0, 1.0)]);
        clip.effects.standard_volume = true;
        clip
    });
    let mut halved = loud.clone();
    halved.effects.volume = 0.5;
    let film = output(&joined(&[quiet, loud, halved], (64, 64), rate(25)));
    let levels = loudest(&film);
    let as_first = |tenth: usize| f64::from(levels[tenth]) / f64::from(levels[4]);
    assert!((as_first(14) - 1.0).abs() < 0.03, "{levels:?}");
    assert!((as_first(24) - 0.5).abs() < 0.03, "{levels:?}");
}

/// The program is another package, which not every computer has.
#[test]
fn one_clip_loses_its_noise() {
    if Command::new("dpdfnet-enhance")
        .arg("--help")
        .output()
        .is_err()
    {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let hiss = with_sound(
        folder.path(),
        "hiss.mov",
        "anoisesrc=color=pink:amplitude=0.3:sample_rate=48000:duration=2",
        "pcm_s16le",
    );
    let as_it_is = clip(&hiss, &[cut(0.0, 1.0)]);
    let mut cleaned = as_it_is.clone();
    cleaned.cuts = vec![cut(0.0, 0.5), cut(1.0, 1.5)];
    cleaned.effects.noise = Some(Noise {
        model: NoiseModel::DpdfNet2,
        strength: 1.0,
        voice_only: None,
    });
    let film = output(&joined(
        &[cleaned.clone(), as_it_is, cleaned.clone()],
        (64, 64),
        rate(25),
    ));
    let levels = loudest(&film);
    let mean = |tenths: std::ops::Range<usize>| {
        let count = tenths.len() as f64;
        levels[tenths].iter().copied().map(f64::from).sum::<f64>() / count
    };
    let hiss = mean(10..20);
    assert!(mean(2..10) < hiss / 4.0, "{levels:?}");
    assert!(mean(22..30) < hiss / 4.0, "{levels:?}");

    let mut alone = job(&cleaned.path, VideoFormat::Mov, Picture::Kept);
    alone.entries[0].clip.effects = cleaned.effects;
    let levels = loudest(&output(&alone));
    assert_eq!(levels.len(), 20);
    let mean = levels[2..].iter().copied().map(f64::from).sum::<f64>() / 18.0;
    assert!(mean < hiss / 4.0, "{levels:?}");
}
