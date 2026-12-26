use super::*;
use crate::player::mpv_backend::types::{AudioCacheProfile, TargetSource};
use std::time::{Duration, Instant};

fn wait_until(label: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {label}");
}

/// Run `program` and return its stdout, failing the test on error.
fn run(program: &str, args: &[&str]) -> Vec<u8> {
    let output = big_os_kit::subprocess::BigSubprocessSpec::builder()
        .program(program)
        .args(args)
        .timeout(Duration::from_secs(5))
        .build()
        .run()
        .unwrap();
    assert!(output.status.success(), "{}", output.stderr_lossy());
    output.stdout
}

#[test]
#[ignore = "requires BIG_MEDIA_TEST_AUDIO_ISOLATED=1, private PipeWire/Pulse and FFmpeg"]
fn native_sound_server_volume_tracks_external_changes() {
    assert_eq!(
        std::env::var("BIG_MEDIA_TEST_AUDIO_ISOLATED").as_deref(),
        Ok("1")
    );
    let temp = tempfile::tempdir().unwrap();
    let input = twenty_seconds_of_silence(temp.path());
    for driver in ["pulse", "pipewire"] {
        let name = format!("volume-test-{}-{driver}", std::process::id());
        let (backend, _events) = muted_at_37_percent(driver, &name, &input);
        let (index, muted, percent) = sink_input(&name);
        assert!(muted, "{driver}: actual server mute");
        assert!((percent - 37.0).abs() < 1.0, "{driver}: server={percent}%");
        run("pactl", &["set-sink-input-volume", &index, "72%"]);
        run("pactl", &["set-sink-input-mute", &index, "0"]);
        wait_until("external mixer changes", || {
            (backend.get_volume() - 72.0).abs() < 0.1 && !backend.get_mute()
        });
        assert_eq!(
            backend.get_property_f64("volume"),
            100.0,
            "{driver}: no double gain"
        );
        backend.set_volume_max(250);
        backend.set_volume(170.0);
        wait_until("amplified volume", || {
            (backend.get_property_f64("ao-volume") - 100.0).abs() < 0.1
                && backend.get_property_f64("volume") == 170.0
        });
        backend.set_volume(72.0);
        backend.pause();
        std::thread::sleep(Duration::from_secs(1));
        run("pactl", &["set-sink-input-mute", &index, "1"]);
        backend.play();
        wait_until("external mute made while paused", || backend.get_mute());
        backend.set_mute(false);
        wait_until("unmute applied", || !backend.get_property_bool("ao-mute"));
        backend.stop();
        wait_until("output closed", || backend.get_current_ao().is_empty());
        backend.load_file(input.to_str().unwrap(), TargetSource::Person);
        wait_until("controls after reopening", || {
            backend.get_current_ao() == driver
                && (backend.get_volume() - 72.0).abs() < 0.1
                && !backend.get_mute()
        });
        backend.play();
        assert_volume_survives_rate_changes(&backend, driver);
    }
}

/// A backend on `driver` whose 37% muted volume, set before any output
/// exists, has moved to the sound server's stream once `input` plays. Its
/// event loop stops when the returned receiver is dropped.
fn muted_at_37_percent(
    driver: &str,
    name: &str,
    input: &std::path::Path,
) -> (MpvBackend, async_channel::Receiver<PlayerEvent>) {
    let mpv = MpvClient::with_initializer(|init| {
        apply_audio_only_options(init)?;
        init.set_option("audio-client-name", name)?;
        init.set_option("ao", driver)
    })
    .unwrap();
    let (tx, events) = async_channel::unbounded();
    let backend =
        MpvBackend::finish_mpv_init(mpv, tx, "test-native-volume", "test native volume", true);
    backend.set_volume(37.0);
    backend.set_mute(true);
    wait_until("pending software volume", || {
        backend.get_property_f64("volume") == 37.0 && backend.get_property_bool("mute")
    });
    backend.load_file(input.to_str().unwrap(), TargetSource::Person);
    wait_until("native output and transferred controls", || {
        backend.get_current_ao() == driver
            && (backend.get_volume() - 37.0).abs() < 0.1
            && backend.get_property_bool("ao-mute")
            && backend.get_property_f64("volume") == 100.0
            && !backend.get_property_bool("mute")
    });
    (backend, events)
}

/// 20 s of 48 kHz stereo silence, long enough for the pauses and reopenings.
fn twenty_seconds_of_silence(dir: &std::path::Path) -> std::path::PathBuf {
    let input = dir.join("silence.wav");
    run(
        "ffmpeg",
        &[
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo",
            "-t",
            "20",
            "-c:a",
            "pcm_s16le",
            input.to_str().unwrap(),
        ],
    );
    input
}

/// Index, mute and volume percent of the sound server's stream named `name`.
fn sink_input(name: &str) -> (String, bool, f64) {
    let listed = run("pactl", &["-f", "json", "list", "sink-inputs"]);
    let streams: Vec<serde_json::Value> = serde_json::from_slice(&listed).unwrap();
    let stream = streams
        .iter()
        .find(|s| s["properties"]["application.name"] == name)
        .expect("test stream visible to the sound server");
    let percent = stream["volume"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap()["value_percent"]
        .as_str()
        .unwrap()
        .trim_end_matches('%')
        .parse::<f64>()
        .unwrap();
    let index = stream["index"].as_u64().unwrap().to_string();
    (index, stream["mute"] == true, percent)
}

/// Changing the effect chain reopens the output at the chain's rate. A new
/// stream reports 0 volume until the server applies ours, and that read-back
/// must not become the player's 72% volume.
fn assert_volume_survives_rate_changes(backend: &MpvBackend, driver: &str) {
    for rate in [44_100, 48_000, 44_100] {
        backend.with_mpv(|mpv| {
            mpv.set_property("af", format!("lavfi=[aresample={rate}]"))
                .unwrap();
            mpv.command("ao-reload", &[]).unwrap();
        });
        wait_until("output reopened at the chain's rate", || {
            backend.with_mpv(|mpv| {
                mpv.get_property::<i64>("audio-out-params/samplerate")
                    .is_ok_and(|value| value == rate)
            })
        });
        std::thread::sleep(Duration::from_millis(1500));
        assert!(
            (backend.get_volume() - 72.0).abs() < 0.1,
            "{driver}: volume after the chain changed to {rate} Hz: {}",
            backend.get_volume()
        );
    }
}

/// Voluntary context switches of this process's thread named `name`.
fn thread_wakeups(name: &str) -> u64 {
    for task in std::fs::read_dir("/proc/self/task").unwrap() {
        let task = task.unwrap().path();
        // Threads of other tests in this process may exit while we look.
        let Ok(comm) = std::fs::read_to_string(task.join("comm")) else {
            continue;
        };
        if comm.trim() != name {
            continue;
        }
        let status = std::fs::read_to_string(task.join("status")).unwrap();
        return status
            .lines()
            .find_map(|line| line.strip_prefix("voluntary_ctxt_switches:"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
    }
    panic!("no thread named {name}");
}

/// An audio-only backend on mpv's null output, its event thread named `thread`.
fn null_output_backend(thread: &str) -> (MpvBackend, async_channel::Receiver<PlayerEvent>) {
    let mpv = MpvClient::with_initializer(|init| {
        apply_audio_only_options(init)?;
        init.set_option("ao", "null")
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, thread, thread, true);
    (backend, rx)
}

#[test]
fn idle_event_thread_waits_for_mpv() {
    let (backend, _rx) = null_output_backend("test-idle");
    let wakeups = wakeups_in_one_second("test-idle");
    assert!(wakeups <= 1, "{wakeups} wakeups with nothing loaded");
    backend.set_volume(40.0);
    wait_until("volume applied while idle", || {
        backend.get_property_f64("volume") == 40.0
    });
}

#[test]
fn volume_mute_work_without_pulse() {
    let (backend, rx) = null_output_backend("test-volume");
    for value in 0..1000 {
        backend.set_volume(f64::from(value % 100));
    }
    backend.set_volume(37.0);
    backend.set_mute(true);
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if backend.get_property_f64("volume") == 37.0 && backend.get_property_bool("mute") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(backend.get_property_f64("volume"), 37.0);
    assert!(backend.get_property_bool("mute"));
    assert_eq!(backend.get_volume(), 37.0);
    assert!(backend.get_mute());
    let mut volume_event = false;
    let mut mute_event = false;
    while Instant::now() < deadline && !(volume_event && mute_event) {
        for event in std::iter::from_fn(|| rx.try_recv().ok()) {
            volume_event |= matches!(event, PlayerEvent::VolumeChanged(v) if v == 37.0);
            mute_event |= matches!(event, PlayerEvent::MuteChanged(true));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(volume_event, "applied volume must reach the UI");
    assert!(mute_event, "applied mute must reach the UI");
}

/// Write four seconds of 8 kHz mono 16-bit silence to `dir/silence.wav`.
fn write_silence(dir: &std::path::Path) -> String {
    write_tone(dir, "silence.wav", 0.0, 8000)
}

/// Four seconds of a tone at a third of full scale.
fn write_tone(dir: &std::path::Path, name: &str, frequency: f64, rate: u32) -> String {
    let input = dir.join(name);
    let samples = rate * 4;
    let data_len = samples * 2;
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data_len).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    for field in [16_u32, 0x0001_0001, rate, rate * 2, 0x0010_0002] {
        wav.extend(field.to_le_bytes());
    }
    wav.extend(b"data");
    wav.extend(data_len.to_le_bytes());
    for sample in 0..samples {
        let phase = std::f64::consts::TAU * frequency * f64::from(sample) / f64::from(rate);
        wav.extend(((phase.sin() * 10_000.0) as i16).to_le_bytes());
    }
    std::fs::write(&input, wav).unwrap();
    input.to_str().unwrap().to_owned()
}

/// Wait until an event received so far, kept in `seen`, satisfies `want`.
fn wait_for_event(
    rx: &async_channel::Receiver<PlayerEvent>,
    seen: &mut Vec<PlayerEvent>,
    label: &str,
    want: impl Fn(&PlayerEvent) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        seen.extend(std::iter::from_fn(|| rx.try_recv().ok()));
        if seen.iter().any(&want) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {label}: {seen:?}");
}

fn wakeups_in_one_second(thread: &str) -> u64 {
    std::thread::sleep(Duration::from_millis(500));
    let before = thread_wakeups(thread);
    std::thread::sleep(Duration::from_secs(1));
    thread_wakeups(thread) - before
}

#[test]
fn a_rotation_and_a_crop_last_one_file() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_silence(temp.path());
    let (backend, rx) = null_output_backend("test-rotation");
    for _ in 0..2 {
        backend.load_file(&input, TargetSource::Person);
        wait_for_event(&rx, &mut Vec::new(), "load", |event| {
            matches!(event, PlayerEvent::FileLoaded(_))
        });
        assert_eq!(backend.get_video_rotate(), 0);
        assert_eq!(backend.video_crop(), "");
        for degrees in [90, 180] {
            backend.set_video_rotate(degrees);
            assert_eq!(backend.get_video_rotate(), degrees);
        }
        backend.set_video_crop("160x180+160+0");
        assert_eq!(backend.video_crop(), "160x180+160+0");
    }
}

/// 20 s of silence with subtitle lines inside it at 1, 6 and 16 seconds.
fn write_spaced_subtitles(dir: &std::path::Path) -> String {
    let lines = dir.join("lines.srt");
    let text = "1\n00:00:01,000 --> 00:00:02,000\nFirst\n\n\
                2\n00:00:06,000 --> 00:00:07,000\nSecond\n\n\
                3\n00:00:16,000 --> 00:00:17,000\nLast\n";
    std::fs::write(&lines, text).unwrap();
    let output = dir.join("spaced.mkv");
    let output = output.to_str().unwrap();
    let lines = lines.to_str().unwrap();
    run(
        "ffmpeg",
        &[
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=d=20",
            "-i",
            lines,
            "-c:a",
            "flac",
            "-c:s",
            "srt",
            output,
        ],
    );
    output.to_owned()
}

#[test]
fn a_step_reaches_a_line_seconds_away() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_spaced_subtitles(temp.path());
    let (backend, rx) = null_output_backend("test-sub-step");
    backend.load_file(&input, TargetSource::Person);
    wait_for_event(&rx, &mut Vec::new(), "load", |event| {
        matches!(event, PlayerEvent::FileLoaded(_))
    });
    backend.set_subtitle_track(1);
    backend.set_demuxer_readahead_secs(MpvBackend::SUB_DELAY_LIMIT_SECONDS);
    backend.seek_absolute(2.5);
    wait_until("the seek", || backend.get_property_f64("time-pos") >= 2.5);
    wait_until("the line at 6 s", || backend.sub_step(1));
    assert!((-4.0..-2.0).contains(&backend.sub_delay()));
    backend.set_sub_delay(0.0);
    backend.seek_absolute(18.0);
    wait_until("the last line passed", || {
        backend.get_property_f64("time-pos") >= 18.0
    });
    assert!(!backend.sub_step(1), "there is no line after the last");
    assert!(backend.sub_delay().abs() < f64::EPSILON);
}

#[test]
fn paused_event_thread_waits_for_mpv() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_silence(temp.path());
    let (backend, rx) = null_output_backend("test-paused");
    let mut seen = Vec::new();
    backend.load_audio_paused(&input, TargetSource::Person, AudioCacheProfile::Music, true);
    wait_for_event(&rx, &mut seen, "file loaded", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    wait_for_event(
        &rx,
        &mut seen,
        "duration",
        |e| matches!(e, PlayerEvent::DurationChanged(d) if (d - 4.0).abs() < 0.01),
    );
    wait_for_event(&rx, &mut seen, "paused", |e| {
        matches!(e, PlayerEvent::PauseChanged(true))
    });
    let wakeups = wakeups_in_one_second("test-paused");
    assert!(wakeups <= 1, "{wakeups} wakeups while paused");

    backend.seek_absolute(2.0);
    wait_for_event(
        &rx,
        &mut seen,
        "seek while paused",
        |e| matches!(e, PlayerEvent::Seeked(p) if (p - 2.0).abs() < 0.01),
    );
    backend.set_speed(1.5);
    wait_for_event(
        &rx,
        &mut seen,
        "rate",
        |e| matches!(e, PlayerEvent::RateChanged(r) if (r - 1.5).abs() < 0.01),
    );
    backend.play();
    wait_for_event(&rx, &mut seen, "playing", |e| {
        matches!(e, PlayerEvent::PauseChanged(false))
    });
    wait_for_event(
        &rx,
        &mut seen,
        "position advancing",
        |e| matches!(e, PlayerEvent::PositionChanged(p) if *p > 2.2),
    );
}

#[test]
fn ended_event_thread_waits_for_mpv() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_silence(temp.path());
    let (backend, rx) = null_output_backend("test-ended");
    let mut seen = Vec::new();
    backend.load_audio_paused(
        &input,
        TargetSource::Person,
        AudioCacheProfile::Music,
        false,
    );
    wait_for_event(&rx, &mut seen, "playing", |e| {
        matches!(e, PlayerEvent::PositionChanged(_))
    });
    backend.seek_absolute(3.5);
    wait_for_event(&rx, &mut seen, "end of file", |e| {
        matches!(e, PlayerEvent::EndFile(EndReason::Eof))
    });
    let wakeups = wakeups_in_one_second("test-ended");
    assert!(wakeups <= 1, "{wakeups} wakeups at the end of the file");
}

/// Settings lines across the directory; mpv also writes comment-only
/// redirect entries for the parent directories.
fn saved_watch_later_lines(watch_dir: &std::path::Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(watch_dir) else {
        return Vec::new();
    };
    entries
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .flat_map(|text| {
            text.lines()
                .filter(|line| !line.starts_with('#'))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect()
}

#[test]
fn close_keeps_position_forgets_finished() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_silence(temp.path());
    let input = input.as_str();
    let watch_dir = temp.path().join("watch_later");
    let open = || {
        let mpv = MpvClient::with_initializer(|init| {
            apply_audio_only_options(init)?;
            init.set_option("ao", "null")?;
            init.set_option("watch-later-directory", watch_dir.to_str().unwrap())?;
            init.set_option("watch-later-options", AUDIO_WATCH_LATER_OPTIONS)
        })
        .unwrap();
        let (tx, rx) = async_channel::unbounded();
        let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-resume", "test resume", true);
        backend.set_save_position(true);
        (backend, rx)
    };
    let saved = || saved_watch_later_lines(&watch_dir);

    let (backend, _rx) = open();
    backend.load_audio_paused(
        input,
        TargetSource::Person,
        AudioCacheProfile::Podcast,
        true,
    );
    // Seek once audio output is up; sent earlier, mpv sometimes drops it.
    wait_until("playback started", || !backend.get_current_ao().is_empty());
    backend.seek_absolute(1.5);
    backend.with_mpv(|m| m.set_property("af", "volume=0.5".to_string()).unwrap());
    wait_until("seek", || {
        (backend.get_property_f64("time-pos") - 1.5).abs() < 0.01
    });
    drop(backend);
    assert_eq!(saved(), ["start=1.500000"], "filters stay with the app");

    let (backend, _rx) = open();
    backend.load_audio_paused(
        input,
        TargetSource::Person,
        AudioCacheProfile::Podcast,
        true,
    );
    wait_until("resumed", || {
        (backend.get_property_f64("time-pos") - 1.5).abs() < 0.01
    });
    backend.seek_absolute(4.0);
    wait_until("end of file", || backend.get_property_bool("eof-reached"));
    drop(backend);
    assert!(
        saved().is_empty(),
        "a finished file must not resume at its end"
    );
}

/// Guards: regression: `loadfile replace` saved a finished song's end, so the
/// song reopened there and ended at once every time it was played again.
#[test]
fn next_file_forgets_finished() {
    let temp = tempfile::tempdir().unwrap();
    let first = write_silence(temp.path());
    let second = temp.path().join("next.wav");
    std::fs::copy(&first, &second).unwrap();
    let watch_dir = temp.path().join("watch_later");
    let mpv = MpvClient::with_initializer(|init| {
        apply_audio_only_options(init)?;
        init.set_option("ao", "null")?;
        init.set_option("watch-later-directory", watch_dir.to_str().unwrap())?;
        init.set_option("watch-later-options", AUDIO_WATCH_LATER_OPTIONS)
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-next", "test next", true);
    backend.set_save_position(true);

    backend.load_audio_paused(
        &first,
        TargetSource::Person,
        AudioCacheProfile::Podcast,
        true,
    );
    wait_until("playback started", || !backend.get_current_ao().is_empty());
    backend.seek_absolute(4.0);
    wait_until("end of file", || backend.get_property_bool("eof-reached"));
    let mut seen = Vec::new();
    wait_for_event(&rx, &mut seen, "first file loaded", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    seen.clear();
    backend.load_audio_paused(
        second.to_str().unwrap(),
        TargetSource::Person,
        AudioCacheProfile::Podcast,
        true,
    );
    wait_for_event(&rx, &mut seen, "next file loaded", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    // A synchronous command runs after every command queued before it.
    backend.with_mpv(|m| m.command("ignore", &[]).unwrap());
    assert!(
        saved_watch_later_lines(&watch_dir).is_empty(),
        "a finished file must not resume at its end"
    );
}

#[test]
fn song_starts_from_its_beginning() {
    let temp = tempfile::tempdir().unwrap();
    let song = write_silence(temp.path());
    let next = temp.path().join("next.wav");
    std::fs::copy(&song, &next).unwrap();
    let watch_dir = temp.path().join("watch_later");
    let open = || {
        let mpv = MpvClient::with_initializer(|init| {
            apply_audio_only_options(init)?;
            init.set_option("ao", "null")?;
            init.set_option("watch-later-directory", watch_dir.to_str().unwrap())?;
            init.set_option("watch-later-options", AUDIO_WATCH_LATER_OPTIONS)
        })
        .unwrap();
        let (tx, rx) = async_channel::unbounded();
        let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-song", "test song", true);
        backend.set_save_position(true);
        (backend, rx)
    };
    let load = |backend: &MpvBackend, path: &str, profile| {
        backend.load_audio_paused(path, TargetSource::Person, profile, true);
        wait_until("loaded", || {
            backend.get_current_file().as_deref() == Some(path)
                && backend.get_property_f64("duration") > 3.0
        });
    };
    let halfway = |backend: &MpvBackend| {
        wait_until("audio output", || !backend.get_current_ao().is_empty());
        backend.seek_absolute(1.5);
        wait_until("seek", || {
            (backend.get_property_f64("time-pos") - 1.5).abs() < 0.01
        });
    };

    // Left for another song and left by closing, a song saves nothing.
    let (backend, _rx) = open();
    load(&backend, &song, AudioCacheProfile::Music);
    halfway(&backend);
    load(&backend, next.to_str().unwrap(), AudioCacheProfile::Music);
    halfway(&backend);
    backend.save_resume_position();
    drop(backend);
    assert!(saved_watch_later_lines(&watch_dir).is_empty());

    // A position an episode left at the same path does not move a song.
    let (backend, _rx) = open();
    load(&backend, &song, AudioCacheProfile::Podcast);
    halfway(&backend);
    backend.save_resume_position();
    drop(backend);
    assert_eq!(saved_watch_later_lines(&watch_dir), ["start=1.500000"]);
    let (backend, _rx) = open();
    load(&backend, &song, AudioCacheProfile::Music);
    wait_until("audio output", || !backend.get_current_ao().is_empty());
    assert!(backend.get_property_f64("time-pos") < 0.5);
}

/// Guards: recovery: a position saved at a file's end made the file end as it
/// opened.
#[test]
fn resume_at_end_starts_over() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_silence(temp.path());
    let watch_dir = temp.path().join("watch_later");
    std::fs::create_dir(&watch_dir).unwrap();
    let saved = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &input)
        .unwrap()
        .to_ascii_uppercase();
    std::fs::write(watch_dir.join(saved.as_str()), "start=4.000000\n").unwrap();
    let mpv = MpvClient::with_initializer(|init| {
        apply_audio_only_options(init)?;
        init.set_option("ao", "null")?;
        init.set_option("watch-later-directory", watch_dir.to_str().unwrap())?;
        init.set_option("watch-later-options", AUDIO_WATCH_LATER_OPTIONS)
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-start-over", "test start over", true);
    backend.set_save_position(true);

    backend.load_audio_paused(
        &input,
        TargetSource::Person,
        AudioCacheProfile::Podcast,
        true,
    );
    let mut seen = Vec::new();
    wait_for_event(&rx, &mut seen, "file loaded", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    wait_until("playback restarted", || {
        backend.get_property_f64("time-pos") < 0.5
    });
    assert!(!backend.get_property_bool("eof-reached"));
}

/// Guards: regression: the start-over check also cleared a `start` the
/// person set, with resume off.
#[test]
fn start_kept_without_resume() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_silence(temp.path());
    let mpv = MpvClient::with_initializer(|init| {
        apply_audio_only_options(init)?;
        init.set_option("ao", "null")?;
        init.set_option("start", "3.5")
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-start", "test start", true);
    backend.set_save_position(false);

    backend.load_audio_paused(&input, TargetSource::Person, AudioCacheProfile::Music, true);
    let mut seen = Vec::new();
    wait_for_event(&rx, &mut seen, "file loaded", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    wait_until("start reached", || {
        backend.get_property_f64("time-pos") >= 3.4
    });
}

/// Guards: regression: a name that is not UTF-8 read back as no file, no
/// playlist entry and no title, so the video editor called the playing file
/// one not on this computer.
#[test]
fn current_file_names_legacy_encoding() {
    use std::os::unix::ffi::OsStrExt as _;
    let temp = tempfile::tempdir().unwrap();
    let input = temp
        .path()
        .join(std::ffi::OsStr::from_bytes(b"silence\xff.wav"));
    big_os_kit::file_io::rename(write_silence(temp.path()), &input).unwrap();
    let mpv = MpvClient::with_initializer(|init| {
        apply_audio_only_options(init)?;
        init.set_option("ao", "null")
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-path", "test path", true);
    backend.set_save_position(false);

    let uri = big_media_engines::url::path_text(&input);
    backend.load_audio_paused(&uri, TargetSource::Person, AudioCacheProfile::Music, true);
    let mut seen = Vec::new();
    wait_for_event(&rx, &mut seen, "file loaded", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    let current = backend.get_current_file().unwrap();
    assert!(current.ends_with("/silence%FF.wav"), "{current}");
    assert_eq!(big_media_engines::url::media_path(&current), input);
    assert_eq!(backend.get_playlist_paths(), std::slice::from_ref(&current));
    assert_eq!(backend.get_playlist_entry(0), Some(current));
    assert_eq!(
        backend.get_media_title().as_deref(),
        Some("silence\u{fffd}.wav")
    );
}

/// A lavfi graph whose `ametadata` filter creates `written` once mpv opens it.
fn file_writing_graph(written: &std::path::Path) -> String {
    format!(
        "av://lavfi:sine=d=1,ametadata=mode=print:file={}",
        written.display()
    )
}

#[test]
fn list_targets_never_reach_loadfile() {
    use big_media_engines::url::ListOrigin;
    let temp = tempfile::tempdir().unwrap();
    let (backend, rx) = null_output_backend("test-list-guard");
    for origin in [ListOrigin::Network, ListOrigin::LocalFile] {
        let source = TargetSource::List(origin);
        let target = file_writing_graph(&temp.path().join(format!("{origin:?}")));
        let files = std::slice::from_ref(&target);
        let loads: [(&str, &dyn Fn()); 7] = [
            ("load_file", &|| backend.load_file(&target, source)),
            ("load_channel", &|| {
                backend.load_channel(&target, source, "Channel", false);
            }),
            ("load_file_append", &|| {
                backend.load_file_append(&target, source);
            }),
            ("load_files_append", &|| {
                backend.load_files_append(files, source);
            }),
            ("load_files_at", &|| {
                backend.load_files_at(files, source, Some(0));
            }),
            ("load_audio_paused", &|| {
                backend.load_audio_paused(&target, source, AudioCacheProfile::Podcast, false);
            }),
            ("load_file_with_audio_profile", &|| {
                backend.load_file_with_audio_profile(&target, source, AudioCacheProfile::Radio);
            }),
        ];
        for (name, load) in loads {
            load();
            // Loads are queued, and `loadlist` has a thread of its own.
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(backend.get_playlist_count(), 0, "{name} from {origin:?}");
        }
    }
    // The same graph from the person loads and writes, so the checks here
    // would see a list entry that got through.
    let control = temp.path().join("person");
    backend.load_file(&file_writing_graph(&control), TargetSource::Person);
    let mut seen = Vec::new();
    wait_for_event(&rx, &mut seen, "file loaded", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    wait_until("the person's graph writes", || control.exists());
    let written: Vec<_> = std::fs::read_dir(temp.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(written, ["person"]);
}

/// yt-dlp stand-in that writes down the address it was given.
#[test]
fn logins_stay_off_the_ytdlp_command_line() {
    use std::os::unix::fs::PermissionsExt as _;
    let temp = tempfile::tempdir().unwrap();
    let (tool, asked) = (temp.path().join("yt-dlp"), temp.path().join("asked"));
    std::fs::write(
        &tool,
        format!(
            "#!/bin/sh\nfor last; do :; done\necho \"$last\" >> '{}'\nexit 1\n",
            asked.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (backend, rx) = null_output_backend("test-ytdl");
    backend.with_mpv(|mpv| {
        let path = format!("ytdl_hook-ytdl_path={}", tool.display());
        mpv.command("change-list", &["script-opts", "append", &path])
            .unwrap();
    });
    // Nothing listens on port 1, so each load fails and reaches yt-dlp.
    let fail = |load: &dyn Fn()| {
        load();
        wait_for_event(&rx, &mut Vec::new(), "load fails", |e| {
            matches!(e, PlayerEvent::EndFile(EndReason::Error))
        });
    };
    let person = TargetSource::Person;
    for path in [
        "LIVE/ana/s3cret/7.ts",
        "movie/ana/s3cret/7.mkv?token=1",
        "series/ana/s3cret/7.mp4",
        "timeshift/ana/s3cret/60/2026-01-01:10-00/7.ts",
        "playlist/ana/s3cret/m3u_plus",
        "get.php?username=ana&password=s3cret",
        "get.php?type=m3u&pass=s3cret",
        "7.m3u8?token=s3cret",
    ] {
        fail(&|| backend.load_file(&format!("http://127.0.0.1:1/{path}"), person));
    }
    fail(&|| backend.load_channel("http://127.0.0.1:1/ana/s3cret/7", person, "Seven", true));
    fail(&|| backend.load_file("http://ana:s3cret@127.0.0.1:1/7.m3u8", person));
    // Pages with the same words still go to yt-dlp, a channel's too.
    let pages = [
        "http://127.0.0.1:1/live/2026/12/23/news",
        "http://127.0.0.1:1/movie/us/avatar/123",
        "http://127.0.0.1:1/live/watch?v=@ana",
    ];
    fail(&|| backend.load_file(pages[0], person));
    fail(&|| backend.load_file(pages[1], person));
    fail(&|| backend.load_channel(pages[2], person, "Live", false));
    let asked = std::fs::read_to_string(asked).unwrap();
    assert_eq!(asked.lines().collect::<Vec<_>>(), pages);
}

#[cfg(feature = "video")]
#[test]
fn subtitle_delay_stays_within_limit() {
    let (backend, _rx) = null_output_backend("test-sub-delay");
    for (asked, applied) in [(25.0, 10.0), (-25.0, -10.0), (-2.5, -2.5)] {
        backend.set_sub_delay(asked);
        assert_eq!(
            backend.get_property_f64("sub-delay"),
            applied,
            "asked {asked}"
        );
    }
}

#[cfg(feature = "video")]
#[test]
fn target_peak_reaches_mpv() {
    let (backend, _rx) = null_output_backend("test-target-peak");
    for (nits, applied) in [(400, "400"), (0, "auto"), (5, "10")] {
        backend.set_target_peak(nits);
        assert_eq!(backend.get_property_string("target-peak"), applied);
    }
}

#[test]
fn quoted_custom_values_keep_their_commas() {
    let options = parse_custom_options(
        r#"sub-fonts-dir="/a,/b", vf=lavfi="[scale=640:-2,hflip]",cache,,title=x"#,
    );
    let expected = [
        ("sub-fonts-dir", "/a,/b"),
        ("vf", r#"lavfi="[scale=640:-2,hflip]""#),
        ("cache", "yes"),
        ("title", "x"),
    ];
    assert_eq!(
        options,
        expected.map(|(key, value)| (key.into(), value.into()))
    );
}

#[test]
fn an_unpaired_quote_hides_no_option() {
    for (custom, title) in [
        (r#"title=5" screen,cache=yes,volume=3"#, r#"5" screen"#),
        (r#"title="open,cache=yes,volume=3"#, r#""open"#),
        (r#"title="a" b,cache=yes,volume=3"#, r#""a" b"#),
    ] {
        let expected = [("title", title), ("cache", "yes"), ("volume", "3")];
        assert_eq!(
            parse_custom_options(custom),
            expected.map(|(key, value)| (key.into(), value.into())),
            "{custom}"
        );
    }
}

#[test]
fn rejected_custom_option_keeps_the_rest() {
    let options = parse_custom_options("no-such-option=1,cache-secs=7");
    let mpv = MpvClient::with_initializer(|init| {
        apply_custom_options(init, &options);
        Ok(())
    })
    .unwrap();
    assert_eq!(mpv.get_property::<f64>("cache-secs").unwrap(), 7.0);
}

#[test]
fn custom_options_outlast_replaced_values() {
    let custom =
        "cache-secs=77,script-opts=a=b,glsl-shaders=/x.glsl,no-such-option=1,profile=high-quality";
    let options = parse_custom_options(custom);
    let mpv = MpvClient::with_initializer(|init| {
        apply_custom_options(init, &options);
        Ok(())
    })
    .unwrap();
    let (tx, _rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-custom", "test-custom", true);
    let values = || {
        ["cache-secs", "script-opts", "glsl-shaders", "scale"]
            .map(|key| backend.get_property_string(key))
    };
    let at_start = values();
    let kept = backend.custom_option_values(custom);
    backend.set_cache_secs(10);
    backend.set_custom_shaders("");
    backend.apply_render_profile("default");
    assert_ne!(values(), at_start);
    backend.restore_custom_options(&kept);
    assert_eq!(values(), at_start);
    assert_eq!(at_start[2..], ["/x.glsl", "ewa_lanczossharp"]);
}

#[test]
fn listed_shaders_reach_mpv_one_by_one() {
    let (backend, _rx) = null_output_backend("test-shaders");
    for files in [
        "/a b.glsl, /c.glsl",
        "/a b.glsl:/c.glsl",
        "/a b.glsl,/c.glsl,",
    ] {
        backend.set_custom_shaders(files);
        assert_eq!(
            backend.get_property_string("glsl-shaders"),
            "/a b.glsl:/c.glsl",
            "{files}"
        );
    }
    backend.set_custom_shaders("");
    assert_eq!(backend.get_property_string("glsl-shaders"), "");
}

#[test]
fn custom_script_options_join_the_login_exclusion() {
    let options = parse_custom_options("script-opts=ytdl_hook-ytdl_path=/opt/tool");
    let mpv = MpvClient::with_initializer(|init| {
        apply_custom_options(init, &options);
        Ok(())
    })
    .unwrap();
    let applied = mpv.get_property::<String>("script-opts").unwrap();
    assert!(
        applied.contains("ytdl_hook-ytdl_path=/opt/tool"),
        "{applied}"
    );
    assert!(applied.contains("ytdl_hook-exclude=/live/"), "{applied}");
}

#[test]
fn blank_chapter_title_falls_back() {
    assert_eq!(chapter_title(String::new(), 0, "Chapter"), "Chapter 1");
    assert_eq!(
        chapter_title("(unnamed)".to_string(), 2, "Chapter"),
        "Chapter 3"
    );
    assert_eq!(
        chapter_title("Unnamed".to_string(), 0, "Chapter"),
        "Chapter 1"
    );
    assert_eq!(chapter_title("Intro".to_string(), 0, "Chapter"), "Intro");
}

/// "Off" in the track menus: mpv refuses a negative track id.
#[cfg(feature = "video")]
#[test]
fn negative_track_id_disables_track() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_silence(temp.path());
    let subtitle = temp.path().join("caption.srt");
    std::fs::write(&subtitle, "1\n00:00:00,000 --> 00:00:04,000\nHello\n").unwrap();
    let (backend, rx) = null_output_backend("test-track-off");
    let mut seen = Vec::new();
    backend.load_file(&input, TargetSource::Person);
    wait_for_event(&rx, &mut seen, "file loaded", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    assert!(backend.add_subtitle_file(subtitle.to_str().unwrap()));
    let track = |property| backend.with_mpv(|mpv| mpv.get_property::<String>(property).unwrap());
    assert_eq!((track("aid"), track("sid")), ("1".into(), "1".into()));
    backend.set_audio_track(-1);
    backend.set_subtitle_track(-1);
    assert_eq!((track("aid"), track("sid")), ("no".into(), "no".into()));
}

/// A picture's player reports a file's tracks again only once it holds them,
/// never the empty list mpv has between two files.
#[test]
fn reload_reports_no_empty_tracks() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_silence(temp.path());
    let mpv = MpvClient::with_initializer(|init| {
        init.set_option("vo", "null")?;
        init.set_option("ao", "null")
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-reload", "test-reload", false);
    let mut all = Vec::new();
    for _ in 0..2 {
        let mut seen = Vec::new();
        backend.load_file(&input, TargetSource::Person);
        wait_for_event(&rx, &mut seen, "file loaded", |e| {
            matches!(e, PlayerEvent::FileLoaded(_))
        });
        wait_for_event(
            &rx,
            &mut seen,
            "tracks",
            |e| matches!(e, PlayerEvent::TracksChanged(tracks) if !tracks.is_empty()),
        );
        all.append(&mut seen);
    }
    std::thread::sleep(Duration::from_millis(200));
    all.extend(std::iter::from_fn(|| rx.try_recv().ok()));
    assert!(
        !all.iter()
            .any(|e| matches!(e, PlayerEvent::TracksChanged(tracks) if tracks.is_empty())),
        "{all:?}"
    );
}

/// The `keep-open` preference goes on to the next file; a hold wins over it,
/// also over one chosen meanwhile, until it is released.
#[test]
fn held_file_stops_at_its_end() {
    let temp = tempfile::tempdir().unwrap();
    let first = write_silence(temp.path());
    let second = temp.path().join("next.wav");
    std::fs::copy(&first, &second).unwrap();
    let (backend, _rx) = null_output_backend("test-hold");
    let position = || backend.get_playlist_pos();
    backend.hold_at_end(true);
    backend.set_keep_open("yes");
    backend.load_files_at(
        &[first, second.to_str().unwrap().to_string()],
        TargetSource::Person,
        None,
    );
    wait_until("playback started", || !backend.get_current_ao().is_empty());
    backend.play();
    backend.seek_absolute(3.8);
    wait_until("end of file", || backend.eof_reached());
    assert_eq!(position(), 0);

    backend.seek_absolute(1.0);
    wait_until("away from the end", || !backend.eof_reached());
    backend.hold_at_end(false);
    backend.seek_absolute(3.8);
    wait_until("the next file", || position() == 1);
}

/// A custom mpv option set over the preference stays until another ending is
/// chosen, and a hold is no choice of the person.
#[test]
fn ending_follows_a_new_choice_only() {
    let (backend, _rx) = null_output_backend("test-ending");
    let in_mpv = || backend.get_property_string("keep-open");
    backend.set_keep_open("always");
    assert!(backend.stops_after_each());
    backend
        .with_mpv(|mpv| mpv.set_property("keep-open", "no"))
        .unwrap();
    backend.follow_keep_open("always");
    assert_eq!(in_mpv(), "no");
    backend.follow_keep_open("yes");
    assert_eq!(in_mpv(), "yes");
    assert!(!backend.stops_after_each());

    backend.set_keep_open("always");
    backend.hold_at_end(true);
    assert!(!backend.stops_after_each());
}

/// The sync pages say "for this video only": the next file starts without the
/// delays, and one saved with its position gets them back.
#[test]
fn delays_last_one_file() {
    let temp = tempfile::tempdir().unwrap();
    let first = write_silence(temp.path());
    let second = temp.path().join("next.wav");
    std::fs::copy(&first, &second).unwrap();
    let watch_dir = temp.path().join("watch_later");
    let mpv = MpvClient::with_initializer(|init| {
        apply_playback_options(init)?;
        init.set_option("vo", "null")?;
        init.set_option("ao", "null")?;
        init.set_option("watch-later-directory", watch_dir.to_str().unwrap())?;
        init.set_option("watch-later-options", VIDEO_WATCH_LATER_OPTIONS)
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-delays", "test delays", false);
    backend.set_save_position(true);
    let open = |path: &str| {
        while rx.try_recv().is_ok() {}
        backend.load_file(path, TargetSource::Person);
        wait_for_event(&rx, &mut Vec::new(), "file loaded", |e| {
            matches!(e, PlayerEvent::FileLoaded(_))
        });
    };
    let delays = || (backend.sub_delay(), backend.audio_delay());

    open(&first);
    backend.pause();
    backend.set_sub_delay(-0.5);
    backend.set_audio_delay(0.25);
    wait_until("delays set", || delays() == (-0.5, 0.25));
    open(second.to_str().unwrap());
    assert_eq!(delays(), (0.0, 0.0));
    open(&first);
    assert_eq!(delays(), (-0.5, 0.25));
}

#[test]
fn second_subtitle_trades_places_with_the_main_one() {
    let temp = tempfile::tempdir().unwrap();
    let input = write_silence(temp.path());
    let mpv = MpvClient::with_initializer(|init| {
        init.set_option("vo", "null")?;
        init.set_option("ao", "null")
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-second", "test second", false);
    backend.load_file(&input, TargetSource::Person);
    wait_for_event(&rx, &mut Vec::new(), "file loaded", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    for name in ["one.srt", "two.srt"] {
        let path = temp.path().join(name);
        std::fs::write(&path, "1\n00:00:00,000 --> 00:00:03,000\nHi\n").unwrap();
        assert!(backend.add_subtitle_file(path.to_str().unwrap()));
    }
    let shown = || (backend.subtitle_track(), backend.secondary_subtitle_track());
    backend.set_subtitle_track(1);
    backend.set_secondary_sid(2);
    assert_eq!(shown(), (1, 2));
    backend.set_subtitle_track(2);
    assert_eq!(shown(), (2, 1));
    backend.set_subtitle_track(-1);
    backend.set_subtitle_track(1);
    assert_eq!(shown().0, 1);
}

/// mpv's `pcm` output takes 65536 samples ahead even while paused, which must
/// end before the mix.
const MIX_RATE: u32 = 48_000;

/// Amplitude of `frequency` in the tenth of a second of `samples` at `second`.
fn tone_at(samples: &[i16], second: f64, frequency: f64) -> f64 {
    let from = (second * f64::from(MIX_RATE)) as usize;
    let (mut real, mut imaginary) = (0.0, 0.0);
    for (offset, sample) in samples[from..from + MIX_RATE as usize / 10]
        .iter()
        .enumerate()
    {
        let phase = std::f64::consts::TAU * frequency * offset as f64 / f64::from(MIX_RATE);
        real += f64::from(*sample) * phase.cos();
        imaginary += f64::from(*sample) * phase.sin();
    }
    real.hypot(imaginary) / f64::from(MIX_RATE / 20)
}

/// Play `first`, mixed from 2 seconds in into `next` over 2 seconds. Returns
/// the events and the left channel of the sound.
fn heard_mix(dir: &std::path::Path, first: &str, next: &str) -> (Vec<PlayerEvent>, Vec<i16>) {
    let heard = dir.join("heard.wav");
    let mpv = MpvClient::with_initializer(|init| {
        apply_audio_only_options(init)?;
        init.set_option("ao", "pcm")?;
        init.set_option("audio-format", "s16")?;
        init.set_option("ao-pcm-file", heard.to_str().unwrap())
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-mix", "test-mix", true);
    backend.set_gapless(false);
    backend.set_replaygain("track");
    backend.set_song_mixes(true);
    let mut seen = Vec::new();
    backend.load_audio_paused(first, TargetSource::Person, AudioCacheProfile::Music, true);
    wait_for_event(&rx, &mut seen, "first song", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    assert!(backend.mix_into(first, next, TargetSource::Person, 2.0, 2.0));
    backend.play();
    wait_for_event(&rx, &mut seen, "end of the next song", |e| {
        matches!(e, PlayerEvent::EndFile(EndReason::Eof))
    });
    assert_eq!(backend.get_property_string("gapless-audio"), "no");
    drop(backend);

    let wav = std::fs::read(heard).unwrap();
    let field = |at: usize| u16::from_le_bytes([wav[at], wav[at + 1]]);
    assert_eq!((field(22), u32::from(field(24))), (2, MIX_RATE));
    let data = wav.windows(4).position(|four| four == b"data").unwrap() + 8;
    let frames = wav[data..].as_chunks::<4>().0.iter();
    let left = frames.map(|bytes| i16::from_le_bytes([bytes[0], bytes[1]]));
    (seen, left.collect())
}

/// Expected levels: an equal-power fade, sine and cosine of a quarter turn.
#[test]
fn a_song_mixes_into_the_next() {
    let temp = tempfile::tempdir().unwrap();
    let first = write_tone(temp.path(), "first, [one]'s.wav", 440.0, MIX_RATE);
    let next = write_tone(temp.path(), "next.wav", 1000.0, MIX_RATE);
    let (seen, samples) = heard_mix(temp.path(), &first, &next);

    let order: Vec<_> = seen
        .iter()
        .filter_map(|event| match event {
            PlayerEvent::FileLoaded(_) => Some("loaded"),
            PlayerEvent::MixingInto(path) if *path == next => Some("mixing"),
            PlayerEvent::EndFile(_) => Some("ended"),
            _ => None,
        })
        .collect();
    assert_eq!(order, ["loaded", "mixing", "loaded", "ended"]);

    let seconds = samples.len() as f64 / f64::from(MIX_RATE);
    assert!((seconds - 6.0).abs() < 0.01, "{seconds} seconds");
    let half = std::f64::consts::FRAC_1_SQRT_2;
    for (second, before, after) in [(1.8, 1.0, 0.0), (2.95, half, half), (4.2, 0.0, 1.0)] {
        for (frequency, share) in [(440.0, before), (1000.0, after)] {
            let level = tone_at(&samples, second, frequency) / 10_000.0;
            assert!(
                (level - share).abs() < 0.05,
                "{frequency} Hz at {second} s: {level}, not {share}"
            );
        }
    }
}

/// An MP3's own times do not start at zero, and its ReplayGain halves it.
#[test]
fn a_mix_goes_on_where_the_song_was_cut() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first.mp3");
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg("aevalsrc='0.3*sin(2*PI*440*t)*(lt(t,1)+gt(t,2.5))':d=4:s=44100")
        .args(["-metadata", "REPLAYGAIN_TRACK_GAIN=-6.02 dB"])
        .args(["-c:a", "libmp3lame", "-b:a", "192k"])
        .arg(&first)
        .status()
        .unwrap();
    assert!(made.success());
    let next = write_tone(temp.path(), "next.wav", 0.0, 8000);
    let (_, samples) = heard_mix(temp.path(), first.to_str().unwrap(), &next);

    let half = 0.15 * f64::from(i16::MAX);
    let level = tone_at(&samples, 0.5, 440.0) / half;
    assert!((level - 1.0).abs() < 0.03, "level {level}");
    let faded = (std::f64::consts::FRAC_PI_4 * 0.65).cos();
    let level = tone_at(&samples, 2.6, 440.0) / half;
    assert!((level - faded).abs() < 0.03, "level {level}, not {faded}");
    let silent = (1.5 * f64::from(MIX_RATE)) as usize;
    let sound = samples[silent..]
        .iter()
        .position(|sample| f64::from(sample.unsigned_abs()) > half / 4.0)
        .unwrap();
    let second = 1.5 + sound as f64 / f64::from(MIX_RATE);
    assert!((second - 2.5).abs() < 0.005, "sound again at {second} s");
}

#[test]
fn a_mix_follows_seeks_and_effects() {
    let temp = tempfile::tempdir().unwrap();
    let first = write_tone(temp.path(), "first.wav", 440.0, MIX_RATE);
    let next = write_tone(temp.path(), "next.wav", 1000.0, MIX_RATE);
    let (backend, rx) = null_output_backend("test-mix-seek");
    let mut seen = Vec::new();
    // A station paused before leaves mpv paused for files that do not say.
    backend.pause();
    backend.load_audio_paused(&first, TargetSource::Person, AudioCacheProfile::Music, true);
    wait_for_event(&rx, &mut seen, "first song", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    let missing = temp.path().join("missing.wav");
    let missing = missing.to_str().unwrap();
    assert!(!backend.mix_into(&first, missing, TargetSource::Person, 1.0, 2.0));
    assert!(!backend.waits_to_mix());
    assert!(backend.mix_into(&first, &next, TargetSource::Person, 1.0, 2.0));
    wait_until("next song queued", || backend.get_playlist_count() == 2);
    backend.seek_absolute(0.5);
    assert!(!backend.waits_to_mix());
    wait_until("next song given up", || backend.get_playlist_count() == 1);
    assert_eq!(
        backend.get_property_string("file-local-options/end"),
        "none"
    );

    assert!(backend.mix_into(&first, &next, TargetSource::Person, 1.0, 2.0));
    backend.play();
    wait_for_event(&rx, &mut seen, "mix", |e| {
        matches!(e, PlayerEvent::MixingInto(_))
    });
    wait_until("mix heard", || backend.is_mixing());
    assert!(!backend.is_paused());
    backend.set_audio_filters(&["volume=0.5".to_owned()]);
    let filters = backend.get_property_string("af");
    assert!(filters.contains("amovie") && filters.contains("volume=0.5"));
    backend.seek_absolute(0.2);
    wait_until("mix left", || {
        !backend.get_property_string("af").contains("amovie")
    });
    assert!(backend.get_property_string("af").contains("volume=0.5"));
}

#[test]
fn a_surround_song_keeps_its_channels() {
    let temp = tempfile::tempdir().unwrap();
    let mono = write_tone(temp.path(), "mono.wav", 440.0, 8000);
    let surround = temp.path().join("surround.wav");
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .args(["anullsrc=channel_layout=5.1:sample_rate=44100", "-t", "4"])
        .arg(&surround)
        .status()
        .unwrap();
    assert!(made.success());
    let (backend, rx) = null_output_backend("test-surround");
    let heard = |path: &str| {
        backend.load_audio_paused(path, TargetSource::Person, AudioCacheProfile::Music, true);
        wait_for_event(&rx, &mut Vec::new(), "song", |e| {
            matches!(e, PlayerEvent::FileLoaded(_))
        });
        let output = |name: &str| backend.get_property_string(&format!("audio-out-params/{name}"));
        wait_until("output open", || !output("samplerate").is_empty());
        (output("channel-count"), output("samplerate"))
    };
    let format = |channels: &str, rate: &str| (channels.to_owned(), rate.to_owned());
    let surround = surround.to_str().unwrap();

    backend.set_gapless(true);
    backend.set_song_mixes(true);
    assert_eq!(heard(&mono), format("2", "48000"));
    assert_eq!(heard(surround), format("6", "44100"));
    assert_eq!(heard(&mono), format("2", "48000"));
    // What the person chose for their speakers holds over both.
    backend.set_audio_channels("mono");
    assert_eq!(heard(surround), format("1", "44100"));
    backend.set_song_mixes(false);
    assert_eq!(heard(&mono), format("1", "8000"));
}

/// A new output starts the graph over.
#[test]
fn a_past_mix_is_not_heard_again() {
    let temp = tempfile::tempdir().unwrap();
    let first = write_tone(temp.path(), "first.wav", 440.0, MIX_RATE);
    let next = write_tone(temp.path(), "next.wav", 1000.0, MIX_RATE);
    let (backend, rx) = null_output_backend("test-mix-output");
    let mut seen = Vec::new();
    backend.load_audio_paused(&first, TargetSource::Person, AudioCacheProfile::Music, true);
    wait_for_event(&rx, &mut seen, "first song", |e| {
        matches!(e, PlayerEvent::FileLoaded(_))
    });
    assert!(backend.mix_into(&first, &next, TargetSource::Person, 1.0, 1.0));
    backend.play();
    wait_until("mix over", || {
        !backend.waits_to_mix() && !backend.is_mixing() && backend.get_position() > 1.5
    });
    assert!(backend.get_property_string("af").contains("amovie"));
    backend.queue_command::<&str>("ao-reload", &[]).unwrap();
    wait_until("mix not started over", || {
        !backend.get_property_string("af").contains("amovie")
    });
}
