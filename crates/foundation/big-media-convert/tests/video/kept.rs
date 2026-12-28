//! Cut videos whose picture stays as it is.

use super::*;

/// A video as [`counted`] makes it, with a key frame every second.
fn grouped(folder: &Path, name: &str, seconds: f64, options: &[&str]) -> PathBuf {
    let groups = ["-g", "25", "-keyint_min", "25", "-sc_threshold", "0"];
    counted(
        folder,
        name,
        seconds,
        seconds,
        &[&groups[..], options].concat(),
    )
}

/// The packets of the `track` of the file at `path`, as it has them, and when
/// each is shown.
fn stored(path: &Path, track: &str) -> Vec<(String, f64)> {
    let options = ["-show_data_hash", "md5", "-show_packets", "-select_streams"];
    let report = tools::probe(path, &[&options[..], &[track]].concat());
    let text = |packet: &Value, key: &str| packet[key].as_str().unwrap().to_owned();
    let packets = report["packets"].as_array().unwrap().iter();
    packets
        .map(|packet| {
            let time = text(packet, "pts_time").parse().unwrap();
            (text(packet, "data_hash"), time)
        })
        .collect()
}

#[test]
fn parts_of_a_kept_picture_are_exact() {
    let folder = tempfile::tempdir().unwrap();
    let path = grouped(folder.path(), "long.mov", 20.0, &[]);
    let own: BTreeMap<_, _> = stored(&path, "v:0").into_iter().collect();
    let far = [cut(0.4, 5.2), cut(10.0, 12.0), cut(15.52, 20.0)];
    let removed = [cut(5.2, 10.0), cut(12.0, 15.52)];
    let rest = [cut(0.0, 5.2), cut(10.0, 12.0), cut(15.52, 20.0)];
    let backwards = [cut(15.2, 18.6), cut(1.0, 4.0), cut(3.0, 4.52)];
    // The frames that a group within a part holds after its key frame, which gets
    // the settings of the picture before it.
    for (marked, used_for, in_marked_order, parts, least) in [
        (&far[..], CutUse::Together, false, &far[..], 240),
        (&removed, CutUse::Remove, false, &rest, 264),
        (&backwards, CutUse::Together, true, &backwards, 144),
    ] {
        for format in [VideoFormat::Mov, VideoFormat::Mkv] {
            let mut job = job(&path, format, Picture::Kept);
            job.entries[0].clip.cuts = marked.to_vec();
            job.entries[0].output.marked = Cuts {
                used_for,
                in_marked_order,
            };
            let converted = converted(&job);
            assert!(converted.is_complete && converted.encoded_by.is_none());
            assert_eq!(converted.losses, BTreeSet::new());
            assert_holds(&converted.outputs[0], parts);
            let made = stored(&converted.outputs[0], "v:0");
            let same = made.iter().filter(|(one, _)| own.contains_key(one)).count();
            assert!(same >= least, "{same} {marked:?}");
        }
    }
}

#[test]
fn a_kept_picture_becomes_several_files() {
    let folder = tempfile::tempdir().unwrap();
    let flat = grouped(folder.path(), "flat.mov", 6.0, &[]);
    let path = folder.path().join("talk.mov");
    let turned = ["-display_rotation", "90", "-i", flat.to_str().unwrap()];
    ffmpeg(&[&turned[..], &["-c", "copy"]].concat(), &path);
    let mut job = job(&path, VideoFormat::Mov, Picture::Kept);
    let parts = [cut(0.52, 2.0), cut(4.0, 6.0)];
    job.entries[0].clip.cuts = parts.to_vec();
    job.entries[0].output.marked.used_for = CutUse::Separate;
    for (turn, rotation) in [(Turn::None, 90), (Turn::Right, 0), (Turn::Left, 180)] {
        job.entries[0].clip.turn = turn;
        let converted = converted(&job);
        assert_eq!(converted.outputs.len(), 2);
        for (path, part) in converted.outputs.iter().zip(parts) {
            assert_holds(path, &[part]);
            let written = picture(path)["side_data_list"][0]["rotation"].clone();
            assert_eq!(written.as_i64().unwrap_or(0).abs(), rotation, "{turn:?}");
        }
    }
}

#[test]
fn sound_is_copied_with_its_picture() {
    let folder = tempfile::tempdir().unwrap();
    // No two packets are alike.
    let swelling = "volume='0.5+0.4*sin(t)':eval=frame";
    let options = ["-c:a", "aac", "-b:a", "128k", "-af", swelling];
    let path = grouped(folder.path(), "talk.mp4", 20.0, &options);
    let own: BTreeMap<_, _> = stored(&path, "a:0").into_iter().collect();
    let parts = [cut(15.2, 18.6), cut(1.0, 4.0), cut(3.0, 4.52)];
    for used_for in [CutUse::Together, CutUse::Separate] {
        let mut job = job(&path, VideoFormat::Mkv, Picture::Kept);
        job.entries[0].clip.cuts = parts.to_vec();
        job.entries[0].output.marked = Cuts {
            used_for,
            in_marked_order: true,
        };
        let outputs = converted(&job).outputs;
        let shown: Vec<&[Cut]> = match used_for {
            CutUse::Separate => parts.iter().map(from_ref).collect(),
            _ => vec![&parts],
        };
        assert_eq!(outputs.len(), shown.len());
        for (path, parts) in outputs.iter().zip(shown) {
            let sounds = stored(path, "a:0");
            let lasts: f64 = parts.iter().map(|part| part.stop - part.start).sum();
            assert!((sounds.last().unwrap().1 - lasts).abs() < 0.045);
            let mut before = 0.0;
            for part in parts {
                let end = before + part.stop - part.start;
                let is_inside = |time: f64| time > before + 0.03 && time < end - 0.03;
                for (packet, time) in sounds.iter().filter(|(_, time)| is_inside(*time)) {
                    let late = (time - before) - (own[packet] - part.start);
                    // Half a packet, and what Matroska rounds.
                    assert!(late.abs() < 0.0125, "{late} at {time} of {path:?}");
                }
                before = end;
            }
        }
    }
}

/// FFmpeg finds the files of a list from its path as from a URL.
#[test]
fn a_folder_named_like_a_url_serves() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().join("what? #1");
    std::fs::create_dir(&folder).unwrap();
    let talk = grouped(&folder, "talk.mp4", 12.0, &["-c:a", "aac", "-b:a", "128k"]);
    let parts = [cut(0.52, 5.0), cut(7.0, 12.0)];
    let mut whole = job(&talk, VideoFormat::Mp4, Picture::Kept);
    whole.entries[0].clip.cuts = parts.to_vec();
    let several = limited(whole.clone(), 130_000, Fitting::Files);
    let clips = parts.map(|part| joined::clip(&talk, &[part]));
    let film = joined::joined(&clips, (64, 64), joined::rate(25));
    for (job, files) in [(whole, 1), (several, 2), (film, 1)] {
        let converted = converted(&job);
        assert!(converted.is_complete);
        assert!(converted.outputs.len() >= files, "{:?}", converted.outputs);
        let found = converted.outputs.iter().flat_map(|path| numbers(path));
        let shown = expected(&parts).0.into_iter().map(|(_, number)| number);
        assert!(found.map(|(_, number)| number).eq(shown));
    }
}

#[test]
fn all_else_follows_a_kept_picture() {
    let folder = tempfile::tempdir().unwrap();
    let path = film(folder.path());
    let mut job = job(&path, VideoFormat::Mkv, Picture::Kept);
    job.entries[0].clip.cuts = vec![cut(0.2, 0.4), cut(0.6, 0.8)];
    let converted = converted(&job);
    assert_eq!(converted.losses, BTreeSet::new());
    let report = probe(&converted.outputs[0]);
    assert_eq!(codecs(&report, "video"), ["h264", "png"]);
    assert_eq!(codecs(&report, "audio"), ["aac", "opus"]);
    assert_eq!(codecs(&report, "subtitle"), ["subrip", "ass"]);
    assert_eq!(tracks(&report, "attachment").len(), 1);
    assert_eq!(report["chapters"].as_array().unwrap().len(), 2);
    assert_eq!(report["format"]["tags"]["title"], "Film");
}

/// The sound of a phone's video ends each part where its picture does.
#[test]
fn uneven_frames_keep_to_their_sound() {
    let folder = tempfile::tempdir().unwrap();
    let uneven = "color=s=64x64:r=25:d=12,format=gray,geq=lum='20+4*mod(N,50)',\
                  select='not(eq(mod(n,7),3)+eq(mod(n,11),5))'";
    let path = folder.path().join("phone.mov");
    ffmpeg(
        &[
            &["-f", "lavfi", "-i", uneven, "-f", "lavfi", "-i"][..],
            &["aevalsrc='mod(n,30000)/32768':s=48000:d=12"],
            &["-fps_mode", "vfr", "-c:a", "pcm_s16le"],
            &H264,
            &["-crf", "1", "-g", "25"],
        ]
        .concat(),
        &path,
    );
    let mut job = job(&path, VideoFormat::Mov, Picture::Kept);
    let parts = (0..20).map(|part| f64::from(part) * 0.6);
    job.entries[0].clip.cuts = parts.map(|start| cut(start + 0.13, start + 0.47)).collect();
    let made = output(&job);
    let sound = samples(&made);
    for (time, number) in numbers(&made) {
        let heard = sound[(time * RATE as f64).round() as usize];
        // Both count from the start of the video, round and round.
        let shown = (number as f64 * FRAME * RATE as f64) as i64;
        let apart = (heard as i64 - shown).rem_euclid(6000);
        assert!(apart.min(6000 - apart) < 100, "{time}: {apart}");
    }
}

/// A picture that only a copy can cut stays whole where its key frames allow it.
#[test]
fn other_pictures_are_copied_from_a_key_frame() {
    let folder = tempfile::tempdir().unwrap();
    let anywhere = [cut(0.4, 1.2), cut(2.04, 2.8)];
    let beginning = [cut(0.0, 1.32)];
    for (name, options, format, parts) in [
        (
            "camera.avi",
            &["-c:v", "mjpeg", "-q:v", "2", "-pix_fmt", "yuvj420p"][..],
            VideoFormat::Mov,
            &anywhere[..],
        ),
        (
            "studio.mov",
            &["-c:v", "prores_ks", "-pix_fmt", "yuv422p10le"],
            VideoFormat::Mkv,
            &anywhere,
        ),
        (
            "web.mkv",
            &["-c:v", "libvpx-vp9", "-crf", "10"],
            VideoFormat::Mkv,
            &beginning,
        ),
        (
            "old.avi",
            &["-c:v", "mpeg4", "-q:v", "1"],
            VideoFormat::Mkv,
            &beginning,
        ),
    ] {
        let path = grouped(folder.path(), name, 3.0, options);
        let mut job = job(&path, format, Picture::Kept);
        job.entries[0].clip.cuts = parts.to_vec();
        let source = VideoSource::open(&path, &Cancel::default()).unwrap();
        let outlook = job.entries[0].outlook(&[source]).unwrap();
        assert!(outlook.picture.is_none(), "{name}");
        let converted = converted(&job);
        assert_eq!(converted.losses, outlook.losses, "{name}");
        assert_eq!(converted.encoded_by, None, "{name}");
        assert_holds(&converted.outputs[0], parts);
        let own: BTreeMap<_, _> = stored(&path, "v:0").into_iter().collect();
        let made = stored(&converted.outputs[0], "v:0");
        assert!(made.iter().all(|(one, _)| own.contains_key(one)), "{name}");
    }
}

#[test]
fn a_picture_that_cannot_be_cut_is_encoded_and_told() {
    let folder = tempfile::tempdir().unwrap();
    let fields = ["-flags", "+ildct+ilme"];
    for (name, options, format, codec) in [
        (
            "old.mkv",
            &["-c:v", "mpeg2video", "-q:v", "1"][..],
            VideoFormat::Mp4,
            "h264",
        ),
        ("fields.mov", &fields, VideoFormat::Mov, "h264"),
        (
            "web.webm",
            &["-c:v", "libvpx-vp9", "-c:a", "libopus"],
            VideoFormat::Webm,
            "vp9",
        ),
    ] {
        let path = grouped(folder.path(), name, 3.0, options);
        let mut job = job(&path, format, Picture::Kept);
        job.entries[0].clip.cuts = vec![cut(0.4, 1.2)];
        let source = VideoSource::open(&path, &Cancel::default()).unwrap();
        let outlook = job.entries[0].outlook(&[source]).unwrap();
        assert!(outlook.picture.is_some(), "{name}");
        assert!(outlook.losses.contains(&Loss::PictureAsItWas), "{name}");
        let converted = converted(&job);
        assert_eq!(converted.losses, outlook.losses, "{name}");
        assert_eq!(converted.encoded_by, Some(EncodedBy::Processor));
        assert_eq!(picture(&converted.outputs[0])["codec_name"], codec);
        assert_eq!(numbers(&converted.outputs[0]).len(), 20, "{name}");
    }
}

#[test]
fn parts_of_a_kept_picture_fill_files_of_a_size() {
    let folder = tempfile::tempdir().unwrap();
    let path = grouped(folder.path(), "long.mov", 20.0, &[]);
    let parts = [cut(1.0, 9.52), cut(11.0, 19.0)];
    let mut whole = job(&path, VideoFormat::Mov, Picture::Kept);
    whole.entries[0].clip.cuts = parts.to_vec();
    let limit = bytes(&output(&whole)) * 2 / 3;
    let converted = converted(&limited(whole, limit, Fitting::Files));
    assert_eq!(converted.outputs.len(), 2);
    assert!(converted.sizes.iter().all(|&size| size <= limit));
    let found: Vec<_> = (converted.outputs.iter())
        .flat_map(|path| numbers(path))
        .map(|(_, number)| number)
        .collect();
    let wanted: Vec<_> = expected(&parts)
        .0
        .into_iter()
        .map(|(_, number)| number)
        .collect();
    assert_eq!(found, wanted);
}

#[test]
fn parts_that_touch_have_no_seam() {
    let folder = tempfile::tempdir().unwrap();
    let path = grouped(folder.path(), "long.mov", 6.0, &[]);
    let mut whole = job(&path, VideoFormat::Mov, Picture::Kept);
    let made = |job: &VideoJob| std::fs::read(output(job)).unwrap();
    whole.entries[0].clip.cuts = vec![cut(1.0, 5.0)];
    let one = made(&whole);
    whole.entries[0].clip.cuts = vec![cut(1.0, 2.52), cut(2.52, 5.0)];
    assert!(made(&whole) == one);
    whole.entries[0].output.marked.used_for = CutUse::Separate;
    assert_eq!(converted(&whole).outputs.len(), 2);
}

/// Phones write parameter sets shorter than those of the parts encoded here.
#[test]
fn pieces_with_other_settings_become_one_picture() {
    let folder = tempfile::tempdir().unwrap();
    let plain = ["-bf", "0", "-profile:v", "main"];
    let hevc = [
        &["-c:v", "libx265", "-tag:v", "hvc1", "-x265-params"][..],
        &["log-level=error:info=0:pools=2:lossless=1"],
    ]
    .concat();
    let parts = [cut(1.32, 9.52), cut(11.2, 18.6)];
    for (name, options) in [("phone.mov", &plain[..]), ("small.mov", &hevc)] {
        let path = grouped(folder.path(), name, 20.0, options);
        let mut whole = job(&path, VideoFormat::Mov, Picture::Kept);
        whole.entries[0].clip.cuts = parts.to_vec();
        let one = converted(&whole);
        let limit = one.sizes[0] * 2 / 3;
        let several = converted(&limited(whole, limit, Fitting::Files));
        assert_eq!((one.outputs.len(), several.outputs.len()), (1, 2), "{name}");
        for made in [one, several] {
            assert_eq!(made.losses, BTreeSet::new(), "{name}");
            let mut found = Vec::new();
            for mut path in made.outputs {
                if name == "phone.mov" {
                    // As a player that reads them from the header alone.
                    let bare = path.with_extension("bare.mov");
                    let without = ["-c", "copy", "-bsf:v", "filter_units=remove_types=7-8"];
                    let input = ["-i", path.to_str().unwrap(), "-map", "0:v"];
                    ffmpeg(&[&input[..], &without].concat(), &bare);
                    path = bare;
                }
                found.extend(numbers(&path).into_iter().map(|(_, number)| number));
            }
            let wanted = expected(&parts).0.into_iter().map(|(_, number)| number);
            assert_eq!(found, wanted.collect::<Vec<_>>(), "{name}");
        }
    }
}

/// Each picture is refreshed a column at a time, so none begins without those
/// before it.
#[test]
fn a_picture_that_cannot_be_joined_is_encoded_and_told() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("stream.mov");
    let moving = "testsrc2=s=320x180:r=25:d=6,noise=c0s=12:c0f=t";
    let columns = ["-g", "25", "-x264-params", "intra-refresh=1:bframes=0"];
    let input = ["-f", "lavfi", "-i", moving, "-pix_fmt", "yuv420p"];
    ffmpeg(&[&input[..], &H264, &columns].concat(), &path);
    let mut job = job(&path, VideoFormat::Mov, Picture::Kept);
    job.entries[0].clip.cuts = vec![cut(1.32, 4.52)];
    let converted = converted(&job);
    assert_eq!(converted.losses, BTreeSet::from([Loss::PictureAsItWas]));
    assert_eq!(converted.encoded_by, Some(EncodedBy::Processor));
}
