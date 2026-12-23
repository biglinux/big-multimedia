use super::*;
use std::path::PathBuf;
use std::process::Command;

fn ffmpeg(args: &[&str], output: &Path) {
    let made = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y"])
        .args(args)
        .arg(output)
        .status()
        .unwrap();
    assert!(made.success(), "{args:?}");
}

/// Half a second of sound named `name` with every field set, and `extra`.
fn song(dir: &Path, name: &str, extra: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let ogg = matches!(name.rsplit('.').next(), Some("ogg" | "oga" | "opus"));
    let target = if ogg { "-metadata:s:a" } else { "-metadata" };
    let mut args = vec!["-f", "lavfi", "-i", "sine=duration=0.5", "-ac", "2"];
    for tag in [
        "title=Old",
        "artist=Ana",
        "album=Mar",
        "album_artist=Todos",
        "track=3/12",
        "disc=1/2",
        "date=2004-05-01",
        "genre=Rock",
        "comment=mine",
        "composer=Bia",
        "own_key=kept",
    ] {
        args.extend([target, tag]);
    }
    args.extend(extra);
    ffmpeg(&args, &path);
    path
}

fn all_tags(path: &Path) -> std::collections::BTreeMap<String, String> {
    let probe = probe_file(path).unwrap();
    let streams = probe["streams"].as_array().unwrap().iter();
    streams
        .filter(|stream| stream["codec_type"] == "audio")
        .chain([&probe["format"]])
        .filter_map(|part| part["tags"].as_object())
        .flatten()
        .map(|(name, text)| (name.to_lowercase(), text.as_str().unwrap().to_owned()))
        .collect()
}

fn packets(path: &Path) -> Vec<u8> {
    let output = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a", "-c", "copy", "-f", "md5", "-"])
        .output()
        .unwrap();
    assert!(output.status.success());
    output.stdout
}

fn field(path: &Path, field: TagField) -> String {
    let at = TagField::ALL.iter().position(|f| *f == field).unwrap();
    read_tags(path.to_str().unwrap()).unwrap()[at].clone()
}

fn edit(path: &Path, field: TagField, text: &str) -> Result<()> {
    write_tags(path.to_str().unwrap(), &[(field, text.to_owned())])
}

const FORMATS: [(&str, &[&str]); 12] = [
    ("song.mp3", &["-write_id3v1", "1"]),
    ("old.mp3", &["-id3v2_version", "3"]),
    ("song.flac", &[]),
    ("song.ogg", &["-c:a", "libvorbis"]),
    ("song.opus", &["-c:a", "libopus"]),
    ("song.oga", &["-c:a", "flac"]),
    ("song.m4a", &[]),
    ("song.aac", &["-write_id3v2", "1"]),
    ("song.aiff", &["-write_id3v2", "1"]),
    ("song.wav", &[]),
    ("song.wma", &[]),
    ("song.mka", &["-c:a", "flac"]),
];

/// Run `check` on every format at once, each with its own song.
fn for_each_format(check: impl Fn(&str, &Path) + Sync) {
    let dir = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        for (name, extra) in FORMATS {
            let (dir, check) = (dir.path(), &check);
            scope.spawn(move || check(name, &song(dir, name, extra)));
        }
    });
}

#[test]
#[cfg_attr(miri, ignore)]
fn one_edit_leaves_the_rest_alone() {
    for_each_format(|name, path| {
        let (mut expected, sound) = (all_tags(path), packets(path));
        edit(path, TagField::Title, "Novo título").unwrap_or_else(|e| panic!("{name}: {e}"));

        expected.insert("title".into(), "Novo título".into());
        let mut written = all_tags(path);
        // Vorbis comments may hold a number and its total apart.
        for (number, total) in [("track", "tracktotal"), ("disc", "disctotal")] {
            if let Some(total) = written.remove(total) {
                let joined = format!("{}/{total}", written[number]);
                written.insert(number.into(), joined);
            }
        }
        written.retain(|key, _| key != "encoder");
        expected.retain(|key, _| key != "encoder");
        assert_eq!(written, expected, "{name}");
        assert_eq!(packets(path), sound, "{name}");
    });
}

#[test]
#[cfg_attr(miri, ignore)]
fn every_field_sets_and_clears() {
    for_each_format(|name, path| {
        let song = path.to_str().unwrap();
        let set = ["A", "B", "C", "D", "E", "1999", "7/9", "2/3", "F"];
        let edits = |texts: [&str; 9]| -> Vec<_> {
            TagField::ALL
                .into_iter()
                .zip(texts.map(str::to_owned))
                .collect()
        };
        write_tags(song, &edits(set)).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut written = read_tags(song).unwrap();
        for number in &mut written[6..8] {
            number.truncate(1);
        }
        assert_eq!(
            written,
            ["A", "B", "C", "D", "E", "1999", "7", "2", "F"],
            "{name}"
        );
        write_tags(song, &edits([""; 9])).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(read_tags(song).unwrap(), [""; 9], "{name}");
        // A WAV file has no place for a composer.
        let composer = all_tags(path).remove("composer");
        assert!(
            composer.is_some_and(|composer| composer == "Bia") || name == "song.wav",
            "{name}"
        );
    });
}

#[test]
#[cfg_attr(miri, ignore)]
fn cover_stays_with_the_song() {
    let dir = tempfile::tempdir().unwrap();
    let cover = dir.path().join("cover.png");
    ffmpeg(
        &["-f", "lavfi", "-i", "color=red:s=16x16", "-frames:v", "1"],
        &cover,
    );
    let with_cover = ["-i", cover.to_str().unwrap(), "-map", "0:a", "-map", "1:v"];
    let with_cover = [
        &with_cover[..],
        &["-c:v", "copy", "-disposition:v", "attached_pic"],
    ]
    .concat();
    for name in ["a.mp3", "a.flac", "a.m4a"] {
        let path = dir.path().join(name);
        ffmpeg(
            &[&["-f", "lavfi", "-i", "sine=duration=0.5"], &with_cover[..]].concat(),
            &path,
        );
        let shown = || super::super::metadata::extract_album_art(path.to_str().unwrap());
        let before = shown();
        assert!(before.is_some());
        edit(&path, TagField::Genre, "Jazz").unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(shown(), before, "{name}");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn untagged_song_takes_a_tag() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.mp3", "a.flac", "a.m4a", "a.aac", "a.wav", "a.aiff"] {
        let path = dir.path().join(name);
        ffmpeg(&["-f", "lavfi", "-i", "sine=duration=0.5"], &path);
        edit(&path, TagField::AlbumArtist, "Todos").unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(field(&path, TagField::AlbumArtist), "Todos", "{name}");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn audiobook_keeps_chapters() {
    let dir = tempfile::tempdir().unwrap();
    let chapters = dir.path().join("chapters");
    fs::write(
        &chapters,
        ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=200\ntitle=One\n\
         [CHAPTER]\nTIMEBASE=1/1000\nSTART=200\nEND=500\ntitle=Two\n",
    )
    .unwrap();
    let path = dir.path().join("book.m4b");
    let chapters = chapters.to_str().unwrap();
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "sine=duration=0.5",
            "-i",
            chapters,
            "-map_chapters",
            "1",
            "-f",
            "ipod",
        ],
        &path,
    );
    edit(&path, TagField::Title, "Livro").unwrap();
    let shown = Command::new("ffprobe")
        .args(["-v", "error", "-show_chapters", "-of", "csv"])
        .arg(&path)
        .output()
        .unwrap();
    let shown = String::from_utf8(shown.stdout).unwrap();
    assert!(shown.contains("One") && shown.contains("Two"), "{shown}");
}

#[test]
#[cfg_attr(miri, ignore)]
fn refused_edit_leaves_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let not_a_song = dir.path().join("a.flac");
    fs::write(&not_a_song, b"no song").unwrap();
    // ffmpeg copies what is left of a song cut short and reports success.
    let cut = song(
        dir.path(),
        "cut.mka",
        &["-c:a", "pcm_s16le", "-af", "apad=whole_dur=3"],
    );
    let bytes = fs::read(&cut).unwrap();
    fs::write(&cut, &bytes[..bytes.len() / 5]).unwrap();
    // An AU file has a title and no album artist.
    let no_place = song(dir.path(), "song.au", &[]);
    for (path, field) in [
        (&not_a_song, TagField::Title),
        (&cut, TagField::Title),
        (&no_place, TagField::AlbumArtist),
    ] {
        let before = fs::read(path).unwrap();
        assert!(edit(path, field, "Novo").is_err(), "{path:?}");
        assert_eq!(fs::read(path).unwrap(), before);
    }
    edit(&no_place, TagField::Title, "Novo").unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn incomplete_copy_is_refused() {
    let probe = |tags: serde_json::Value, pictures: usize| {
        let mut streams = vec![serde_json::json!({"codec_type": "audio"})];
        streams.extend(vec![serde_json::json!({"codec_type": "video"}); pictures]);
        serde_json::json!({"format": {"tags": tags}, "streams": streams})
    };
    let before = probe(
        serde_json::json!({"title": "Old", "own": "x", "encoder": "e"}),
        1,
    );
    let edits = [(TagField::Title, "New".to_owned())];
    let check = |tags, pictures| check_tags(&before, &probe(tags, pictures), &edits);
    assert!(check(serde_json::json!({"TITLE": "New", "OWN": "x"}), 1).is_ok());
    assert!(check(serde_json::json!({"title": "New"}), 1).is_err());
    assert!(check(serde_json::json!({"title": "New", "own": "x"}), 0).is_err());
    assert!(check(serde_json::json!({"title": "Old", "own": "x"}), 1).is_err());
}

#[test]
fn shorter_copy_is_refused() {
    let probe = |seconds: &str| serde_json::json!({"format": {"duration": seconds}});
    assert!(check_duration(&probe("180.0"), &probe("180.02")).is_ok());
    assert!(check_duration(&probe("180.0"), &probe("90.0")).is_err());
    assert!(check_duration(&probe("180.0"), &serde_json::json!({})).is_err());
}

#[test]
#[cfg_attr(miri, ignore)]
fn linked_song_is_edited_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "real.flac", &[]);
    let link = dir.path().join("link.flac");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    edit(&link, TagField::Title, "Novo").unwrap();
    assert!(link.is_symlink());
    assert_eq!(field(&path, TagField::Title), "Novo");
}

#[test]
fn numbers_and_dates_are_checked() {
    for (field, text, accepted) in [
        (TagField::Track, "", true),
        (TagField::Track, "3", true),
        (TagField::Track, "3/12", true),
        (TagField::Track, "3/", false),
        (TagField::Track, "1a", false),
        (TagField::Disc, "+1", false),
        (TagField::Disc, "70000", false),
        (TagField::Date, "2004", true),
        (TagField::Date, "2004-05-01", true),
        (TagField::Date, "abc", false),
        (TagField::Date, "04", false),
        (TagField::Date, "2004-5", false),
        (TagField::Title, "1a", true),
    ] {
        assert_eq!(field.accepts(text), accepted, "{field:?} {text:?}");
    }
}

#[test]
fn remux_opens_only_files() {
    let input = Path::new("/music/concat:a|b.oga");
    let edits = [(TagField::Title, "T".to_owned())];
    let spec = remux_spec(input, Path::new("/music/.tmp.oga"), "oga", &edits);
    let argv = spec.try_resolved().unwrap().argv;
    let input_at = argv.iter().position(|arg| Path::new(arg) == input).unwrap();
    assert_eq!(
        argv[input_at - 3..input_at],
        ["-protocol_whitelist", "file,pipe", "-i"]
    );
}
