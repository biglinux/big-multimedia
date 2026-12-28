//! A song under the sound of a video.

use super::joined::{clip, joined, loudest, rate};
use super::*;

/// In Hz, of the sound of a clip and of a song.
pub(super) const VOICE: u32 = 1000;
pub(super) const SONG: u32 = 5000;

fn tone(folder: &Path, name: &str, hertz: u32, seconds: f64) -> PathBuf {
    let path = folder.join(name);
    let sine = format!("sine=frequency={hertz}:sample_rate=44100:duration={seconds},volume=4");
    ffmpeg(&["-f", "lavfi", "-i", &sine], &path);
    path
}

fn song(path: &Path) -> Music {
    Music {
        path: path.to_owned(),
        volume: 1.0,
        is_lower_under_voices: false,
        repeats: true,
        starts: 0.0,
        ends: None,
    }
}

/// How loud the tone of `hertz` is in each tenth of a second of the file at
/// `path`.
pub(super) fn heard_at(path: &Path, hertz: u32) -> Vec<f64> {
    let alone = path.with_extension(format!("{hertz}.wav"));
    let band = format!("bandpass=f={hertz}:width_type=h:w=300,").repeat(2);
    let options = [
        "-i",
        path.to_str().unwrap(),
        "-map",
        "0:a:0",
        "-af",
        band.trim_end_matches(','),
    ];
    ffmpeg(&options, &alone);
    loudest(&alone).into_iter().map(f64::from).collect()
}

/// A film of `seconds` seconds: of a photo, and from the second 2 to 3, when it
/// is that long, a clip in which someone speaks.
fn spoken(folder: &Path, seconds: f64) -> VideoJob {
    let photo = quarters(folder, "photo.png", (64, 64), 0.04, &["-frames:v", "1"]);
    let voice = format!("sine=frequency={VOICE}:sample_rate=48000:duration=1,volume=4");
    let options = [&["-f", "lavfi", "-i", &voice][..], &H264].concat();
    let voice = quarters(folder, "voice.mov", (64, 64), 1.0, &options);
    let clips = [
        clip(&photo, &[cut(0.0, 2.0)]),
        clip(&voice, &[cut(0.0, 1.0)]),
        clip(&photo, &[cut(0.0, seconds - 3.0)]),
    ];
    joined(&clips, (64, 64), rate(25))
}

#[test]
fn a_song_repeats_and_fades_at_the_end() {
    let folder = tempfile::tempdir().unwrap();
    let short = tone(folder.path(), "short.wav", SONG, 1.5);
    let mut job = spoken(folder.path(), 8.0);
    job.entries[0].music = Some(song(&short));
    let made = output(&job);
    assert_eq!(frames(&made), 200);
    let (music, voice) = (heard_at(&made, SONG), heard_at(&made, VOICE));
    let full = music[5];
    // The fade takes a quarter of a short video.
    let is_full = |level: &f64| (level / full - 1.0).abs() < 0.1;
    assert!(music[1..59].iter().all(is_full), "{music:?}");
    assert!(
        music[70] < full * 0.6 && music[78] < full * 0.1,
        "{music:?}"
    );
    assert!(
        voice[25] > full * 0.8 && voice[10] < full * 0.05,
        "{voice:?}"
    );

    job.entries[0].music = Some(Music {
        volume: 0.5,
        repeats: false,
        ..song(&short)
    });
    let music = heard_at(&output(&job), SONG);
    assert!((music[5] / full - 0.5).abs() < 0.05, "{music:?}");
    assert!(
        music[17..].iter().all(|&level| level < full * 0.01),
        "{music:?}"
    );
}

#[test]
fn a_song_is_heard_when_a_person_says() {
    let folder = tempfile::tempdir().unwrap();
    let short = tone(folder.path(), "short.wav", SONG, 1.5);
    let mut job = spoken(folder.path(), 8.0);
    let mut heard = |starts, ends| {
        job.entries[0].music = Some(Music {
            starts,
            ends,
            ..song(&short)
        });
        let made = output(&job);
        assert_eq!(frames(&made), 200);
        assert!(heard_at(&made, VOICE)[25] > 1000.0);
        heard_at(&made, SONG)
    };
    let music = heard(2.0, Some(6.0));
    let full = music[30];
    let is_silent = |level: &f64| *level < full * 0.01;
    assert!(music[..19].iter().all(is_silent), "{music:?}");
    assert!((music[21] / full - 1.0).abs() < 0.1, "{music:?}");
    assert!(music[48] > full * 0.8 && music[58] < full * 0.4);
    assert!(music[61..].iter().all(is_silent), "{music:?}");

    // It ends with a video that is shorter than that, or is not heard at all.
    let music = heard(4.0, Some(60.0));
    assert!(music[68] > full * 0.8 && music[78] < full * 0.3);
    assert!(heard(9.0, None).iter().all(is_silent));
}

/// The sound of the film has 48000 samples a second.
#[test]
fn a_song_has_the_rate_a_person_asks_for() {
    let folder = tempfile::tempdir().unwrap();
    let short = tone(folder.path(), "short.wav", SONG, 1.5);
    let mut job = spoken(folder.path(), 4.0);
    job.entries[0].music = Some(song(&short));
    job.entries[0].output.options = FfmpegOptions::parse("-ar 32000").unwrap();
    let made = output(&job);
    assert_eq!(tracks(&probe(&made), "audio")[0]["sample_rate"], "32000");
    let (music, voice) = (heard_at(&made, SONG), heard_at(&made, VOICE));
    assert!(
        music[5] > 1000.0 && voice[25] > 1000.0,
        "{music:?} {voice:?}"
    );
}

#[test]
fn a_song_makes_room_for_who_speaks() {
    let folder = tempfile::tempdir().unwrap();
    let long = tone(folder.path(), "long.wav", SONG, 9.0);
    let mut job = spoken(folder.path(), 9.0);
    job.entries[0].music = Some(Music {
        is_lower_under_voices: true,
        ..song(&long)
    });
    let made = output(&job);
    let (music, voice) = (heard_at(&made, SONG), heard_at(&made, VOICE));
    let full = music[10];
    assert!(music[25] < full * 0.35, "{music:?}");
    assert!(voice[25] > full * 0.8, "{voice:?}");
    assert!(music[55] > full * 0.9, "{music:?}");
}

/// The picture is not made again for it.
#[test]
fn a_song_leaves_the_rest_of_a_video() {
    let folder = tempfile::tempdir().unwrap();
    let long = tone(folder.path(), "long.mp3", SONG, 3.0);
    let surround = "sine=r=48000:d=0.3,aformat=channel_layouts=5.1(side)";
    let surround = with_sound(folder.path(), "disc.mkv", surround, "ac3");
    let mut job = job(&surround, VideoFormat::Mkv, Picture::Kept);
    job.entries[0].music = Some(song(&long));
    let converted = converted(&job);
    let made = &converted.outputs[0];
    assert!(converted.encoded_by.is_none());
    assert!(!leaves(&surround, &converted));
    let sound = &tracks(&probe(made), "audio")[0];
    assert_eq!(
        (&sound["codec_name"], &sound["channels"]),
        (&"ac3".into(), &6.into())
    );
    // The sound of the video ends in the middle of it.
    let music = heard_at(made, SONG);
    assert!(music[..4].iter().all(|&level| level > 1000.0), "{music:?}");

    job.entries[0].output.sound = Sound::None;
    let alone = output(&job);
    assert_eq!(codecs(&probe(&alone), "audio"), ["aac"]);
    let (own, music) = (heard_at(&alone, 440), heard_at(&alone, SONG));
    assert!(own[2] < music[2] * 0.01, "{own:?} {music:?}");

    std::fs::remove_file(&long).unwrap();
    let name = long.file_name().unwrap().to_string_lossy();
    assert!(refusal(&job).starts_with(&format!("{name} is not there")));
}
