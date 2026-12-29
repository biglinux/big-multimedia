use std::path::PathBuf;
use std::process::Command;

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::AudioFile;
use lofty::flac::FlacFile;
use lofty::tag::TagExt;

use super::*;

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

const FORMATS: [(&str, &[&str]); 13] = [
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
    ("song.wv", &[]),
    ("song.tta", &[]),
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

/// ID3v2 frames, each its name and body.
type Frames<'a> = &'a [(&'a str, &'a [u8])];

/// An ID3v2 tag of `version` 3 or 4 holding `frames`.
fn id3(version: u8, frames: Frames) -> Vec<u8> {
    let size = |size: usize| [size >> 21, size >> 14, size >> 7, size].map(|b| b as u8 & 0x7f);
    let mut body = Vec::new();
    for (name, content) in frames {
        body.extend(name.as_bytes());
        // These frames are short enough for both ways to write a size.
        assert!(content.len() < 128);
        body.extend(size(content.len()));
        body.extend([0, 0]);
        body.extend(*content);
    }
    let mut tag = vec![b'I', b'D', b'3', version, 0, 0];
    tag.extend(size(body.len()));
    tag.extend(body);
    tag
}

/// An mp3 at `name` that starts with `tag`.
fn mp3_with(dir: &Path, name: &str, tag: &[u8]) -> PathBuf {
    let path = dir.join(name);
    let bare = ["-f", "lavfi", "-i", "sine=duration=0.5"];
    let bare = [&bare[..], &["-map_metadata", "-1", "-id3v2_version", "0"]].concat();
    ffmpeg(&[&bare[..], &["-f", "mp3"]].concat(), &path);
    let sound = fs::read(&path).unwrap();
    fs::write(&path, [tag, &sound].concat()).unwrap();
    path
}

fn holds(file: &[u8], bytes: &[u8]) -> bool {
    file.windows(bytes.len()).any(|window| window == bytes)
}

#[test]
#[cfg_attr(miri, ignore)]
fn unedited_id3_frames_stay_as_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let common: [(&str, &[u8]); 7] = [
        ("POPM", b"MusicBee\0\xba\0\0\0\x07"),
        ("POPM", b"no@email\0\x36\0"),
        ("WOAR", b"http://ana.example"),
        ("UFID", b"http://musicbrainz.org\0\xe9id"),
        ("TXXX", b"\0replaygain_track_gain\0-3 dB"),
        ("TRCK", b"\x0003/12"),
        ("COMM", b"\0eng\0mine"),
    ];
    let v3: [(&str, &[u8]); 2] = [("TCON", b"\0(17)(13)"), ("TYER", b"\x002004")];
    let v4: [(&str, &[u8]); 3] = [
        ("TCON", b"\x0017"),
        ("TIPL", b"\0producer\0P\0producer\0Q\0x\0Y"),
        ("TSOP", b"\0Ana, B"),
    ];
    for (version, own) in [(3, &v3[..]), (4, &v4[..])] {
        let frames = [&common[..], own].concat();
        let path = mp3_with(dir.path(), "a.mp3", &id3(version, &frames));
        edit(&path, TagField::Title, "Novo").unwrap();
        let file = fs::read(&path).unwrap();
        assert_eq!(file[..4], [b'I', b'D', b'3', version]);
        for (name, content) in frames {
            // A play count takes four bytes at least.
            let content = content.strip_suffix(b"\x36\0").unwrap_or(content);
            assert!(holds(&file, content), "{name} of version {version}");
        }
        assert_eq!(field(&path, TagField::Title), "Novo");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn id3v23_moves_on_only_for_a_newer_frame() {
    let dir = tempfile::tempdir().unwrap();
    let sorted = id3(3, &[("TIT2", b"\0Old"), ("TSOP", b"\0Ana, B")]);
    let path = mp3_with(dir.path(), "a.mp3", &sorted);
    edit(&path, TagField::Album, "Mar").unwrap();
    let file = fs::read(&path).unwrap();
    assert_eq!(file[3], 4);
    assert!(holds(&file, b"Ana, B"));

    let path = mp3_with(dir.path(), "b.mp3", &id3(3, &[("TIT2", b"\0Old")]));
    edit(&path, TagField::Date, "2004-05").unwrap();
    assert_eq!(field(&path, TagField::Date), "2004-05");
}

#[test]
#[cfg_attr(miri, ignore)]
fn old_id3_tags_are_edited() {
    let dir = tempfile::tempdir().unwrap();
    let mut v2 = b"ID3\x02\0\0\0\0\0\x1a".to_vec();
    v2.extend(b"TT2\0\0\x04\0OldTBP\0\0\x04\x00128");
    v2.extend([0; 6]);
    let path = mp3_with(dir.path(), "a.mp3", &v2);
    edit(&path, TagField::Title, "Novo").unwrap();
    assert!(holds(&fs::read(&path).unwrap(), b"TBPM"));

    let mut v1 = b"TAG".to_vec();
    v1.extend(b"Old".iter().chain(&[0; 27]));
    v1.extend(b"Ana".iter().chain(&[0; 27]));
    v1.extend([0; 30]);
    v1.extend(b"2004");
    v1.extend([b'c'; 30]);
    v1.push(17);
    let path = mp3_with(dir.path(), "b.mp3", &[]);
    let sound = fs::read(&path).unwrap();
    fs::write(&path, [sound, v1].concat()).unwrap();
    let long = "A title no ID3v1 tag has the place for";
    edit(&path, TagField::Title, long).unwrap();
    let written = read_tags(path.to_str().unwrap()).unwrap();
    let comment = "c".repeat(30);
    assert_eq!(
        written,
        [long, "Ana", "", "", "Rock", "2004", "", "", &comment]
    );
}

#[test]
#[cfg_attr(miri, ignore)]
fn comment_with_a_language_is_edited() {
    let dir = tempfile::tempdir().unwrap();
    let comments: [(&str, &[u8]); 2] = [("COMM", b"\0eng\0mine"), ("COMM", b"\0engiTunNORM\0 000")];
    let path = mp3_with(dir.path(), "a.mp3", &id3(4, &comments));
    assert_eq!(field(&path, TagField::Comment), "mine");
    edit(&path, TagField::Comment, "yours").unwrap();
    assert_eq!(field(&path, TagField::Comment), "yours");
    edit(&path, TagField::Comment, "").unwrap();
    assert_eq!(field(&path, TagField::Comment), "");
    assert!(holds(&fs::read(&path).unwrap(), b"iTunNORM"));
}

#[test]
#[cfg_attr(miri, ignore)]
fn several_values_stay_apart() {
    let dir = tempfile::tempdir().unwrap();
    let ana_and_bia = id3(4, &[("TPE1", b"\0Ana\0Bia")]);
    let path = mp3_with(dir.path(), "a.mp3", &ana_and_bia);
    assert_eq!(field(&path, TagField::Artist), "Ana; Bia");
    edit(&path, TagField::Artist, "Ana; Caio").unwrap();
    assert!(holds(&fs::read(&path).unwrap(), b"Ana\0Caio"));

    let path = song(dir.path(), "a.flac", &["-metadata", "artist=Ana; Bia"]);
    edit(&path, TagField::Artist, "Ana; Caio").unwrap();
    assert!(holds(&fs::read(&path).unwrap(), b"=Ana; Caio"));
}

#[test]
#[cfg_attr(miri, ignore)]
fn vorbis_names_of_other_programs_stay() {
    let dir = tempfile::tempdir().unwrap();
    let names = [
        "album artist=Todos",
        "TRACKNUMBER=03",
        "totaltracks=12",
        "ORGANIZATION=Selo",
        "originalyear=1999",
        "COMMENT=mine",
        "DESCRIPTION=other",
    ];
    let path = dir.path().join("a.flac");
    let mut args = vec!["-f", "lavfi", "-i", "sine=duration=0.5"];
    // ffmpeg would write its own name for these two.
    for name in &names[..5] {
        args.extend(["-metadata", name]);
    }
    ffmpeg(&args, &path);
    let mut file = FlacFile::read_from(
        &mut fs::File::open(&path).unwrap(),
        ParseOptions::new().implicit_conversions(false),
    )
    .unwrap();
    let mut tag = file.remove_vorbis_comments().unwrap();
    drop(tag.take_items());
    for name in names {
        let (name, text) = name.split_once('=').unwrap();
        tag.push(name.to_owned(), text.to_owned());
    }
    tag.save_to_path(&path, WriteOptions::default()).unwrap();

    assert_eq!(field(&path, TagField::Track), "03/12");
    edit(&path, TagField::Comment, "yours").unwrap();
    edit(&path, TagField::Track, "4/12").unwrap();
    edit(&path, TagField::AlbumArtist, "Ana").unwrap();
    let written = fs::read(&path).unwrap();
    for text in [
        "album artist=Ana",
        "TRACKNUMBER=4",
        "totaltracks=12",
        "ORGANIZATION=Selo",
        "originalyear=1999",
        "COMMENT=yours",
        "DESCRIPTION=other",
    ] {
        assert!(holds(&written, text.as_bytes()), "{text}");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn song_under_a_wrong_name_keeps_its_format() {
    let dir = tempfile::tempdir().unwrap();
    for (made, name) in [("a.mp3", "b.mka"), ("a.flac", "b.wma"), ("a.aac", "b.m4a")] {
        let path = dir.path().join(name);
        fs::copy(song(dir.path(), made, &[]), &path).unwrap();
        let format = |path| probe_file(path).unwrap()["format"]["format_name"].clone();
        let (before, sound) = (format(&path), packets(&path));
        edit(&path, TagField::Title, "Novo").unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((format(&path), packets(&path)), (before, sound), "{name}");
    }
    let path = dir.path().join("b.mka");
    fs::copy(song(dir.path(), "a.au", &[]), &path).unwrap();
    let before = fs::read(&path).unwrap();
    assert!(edit(&path, TagField::Title, "Novo").is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
#[cfg_attr(miri, ignore)]
fn song_that_would_lose_something_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    // Every later fragment of this kind points at its sound from the start of
    // the file, which a longer tag moves.
    let fragments = ["-movflags", "+frag_keyframe+empty_moov"];
    let fragments = [&fragments[..], &["-af", "apad=whole_dur=8"]].concat();
    let wma = song(dir.path(), "a.wma", &[]);
    let fragmented = song(dir.path(), "a.m4a", &fragments);
    let tta = song(dir.path(), "a.tta", &["-map_metadata", "-1"]);
    let sound = fs::read(&tta).unwrap();
    let tag = id3(
        4,
        &[("TIT2", b"\0Old"), ("POPM", b"MusicBee\0\xba\0\0\0\x07")],
    );
    fs::write(&tta, [tag, sound].concat()).unwrap();
    // Programs of Windows write these texts in its own encoding.
    let wav = song(dir.path(), "a.wav", &["-metadata", "copyright=Selo A"]);
    let mut bytes = fs::read(&wav).unwrap();
    let at = bytes.windows(6).position(|w| w == b"Selo A").unwrap();
    bytes[at + 5] = 0xe9;
    fs::write(&wav, bytes).unwrap();
    // An ID3v2.2 frame no later version has a place for: its name and size
    // take three bytes each.
    let old_frames = b"ID3\x02\0\0\0\0\0\x0bXYZ\0\0\x05\0kept";
    let old_id3 = mp3_with(dir.path(), "a.mp3", old_frames);
    // ffmpeg writes an underscore in the place of the space.
    let mka = song(dir.path(), "a.mka", &["-c:a", "flac"]);
    let mut bytes = fs::read(&mka).unwrap();
    let at = bytes.windows(7).position(|w| w == b"OWN_KEY").unwrap();
    bytes[at + 3] = b' ';
    fs::write(&mka, bytes).unwrap();
    for path in [wma, fragmented, tta, wav, old_id3, mka] {
        let before = fs::read(&path).unwrap();
        let long = "Um título mais comprido do que o antigo".repeat(40);
        let saved = edit(&path, TagField::Album, &long);
        assert!(saved.is_err(), "{path:?}");
        assert_eq!(fs::read(&path).unwrap(), before, "{path:?}");
    }
}

/// A byte order mark, as a paste may bring, is lost on the way back from
/// ID3v2.3 text.
#[test]
#[cfg_attr(miri, ignore)]
fn text_that_reads_back_otherwise_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "old.mp3", &["-id3v2_version", "3"]);
    let before = fs::read(&path).unwrap();
    assert!(edit(&path, TagField::Title, "\u{feff}Novo").is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
#[cfg_attr(miri, ignore)]
fn two_saves_at_once_both_stay() {
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "a.flac", &[]);
    std::thread::scope(|scope| {
        for (field, text) in [(TagField::Album, "Rio"), (TagField::Artist, "Caio")] {
            let path = &path;
            scope.spawn(move || edit(path, field, text).unwrap());
        }
    });
    assert_eq!(field(&path, TagField::Album), "Rio");
    assert_eq!(field(&path, TagField::Artist), "Caio");
}

#[test]
#[cfg_attr(miri, ignore)]
fn song_changed_meanwhile_is_not_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.flac");
    fs::write(&path, "old").unwrap();
    let version = file_version(&path).unwrap();
    let staged = || {
        let staged = NamedTempFile::new_in(dir.path()).unwrap();
        fs::write(staged.path(), "edited").unwrap();
        staged
    };
    fs::write(&path, "new").unwrap();
    assert!(publish(staged(), &path, version).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"new");
    publish(staged(), &path, file_version(&path).unwrap()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"edited");
}

#[test]
#[cfg_attr(miri, ignore)]
fn permissions_and_attributes_stay() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "a.flac", &[]);
    let (name, stars) = ("user.baloo.rating", b"8");
    rustix::fs::setxattr(&path, name, stars, rustix::fs::XattrFlags::empty()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    let old = fs::metadata(&path).unwrap().modified().unwrap();
    edit(&path, TagField::Title, "Novo").unwrap();
    let written = fs::metadata(&path).unwrap();
    assert_eq!(written.permissions().mode() & 0o777, 0o444);
    assert!(written.modified().unwrap() > old);
    let mut value = [0; 8];
    let len = rustix::fs::getxattr(&path, name, &mut value).unwrap();
    assert_eq!(&value[..len], stars);
}

#[test]
fn incomplete_copy_is_refused() {
    let probe = |tags: serde_json::Value, pictures: usize| {
        let mut streams = vec![serde_json::json!({"codec_type": "audio"})];
        let picture = serde_json::json!({"disposition": {"attached_pic": 1}});
        streams.extend(vec![picture; pictures]);
        serde_json::json!({"format": {"tags": tags}, "streams": streams})
    };
    let before = probe(
        serde_json::json!({"title": "Old", "own": "x", "encoder": "e"}),
        1,
    );
    let edits = [(TagField::Title, "New".to_owned())];
    let check = |tags, pictures| {
        let after = probe(tags, pictures);
        check_kept(&before, &after, &[TagField::Title], false)
    };
    assert!(check(serde_json::json!({"TITLE": "New", "OWN": "x"}), 1).is_ok());
    assert!(check(serde_json::json!({"title": "New"}), 1).is_err());
    assert!(check(serde_json::json!({"title": "New", "own": "x"}), 0).is_err());
    assert!(check(serde_json::json!({"title": "New", "own": "y"}), 1).is_err());
    let after = probe(serde_json::json!({"title": "Old", "own": "x"}), 1);
    assert!(check_edits(&after, &edits).is_err());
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

/// A FLAC whose comment block holds `items` and names its encoder.
fn flac_with(dir: &Path, name: &str, items: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let bare = ["-f", "lavfi", "-i", "sine=duration=0.5"];
    ffmpeg(&[&bare[..], &["-map_metadata", "-1"]].concat(), &path);
    let bytes = fs::read(&path).unwrap();
    let mut comments = Vec::new();
    let encoder = "reference libFLAC";
    for text in [encoder].iter().chain(items) {
        comments.extend((text.len() as u32).to_le_bytes());
        comments.extend(text.as_bytes());
        if *text == encoder {
            comments.extend((items.len() as u32).to_le_bytes());
        }
    }
    // The stream description, 34 bytes long, comes first; the sound follows
    // the last block.
    let mut made = bytes[..42].to_vec();
    made[4] &= 0x7f;
    made.push(0x84);
    made.extend(&(comments.len() as u32).to_be_bytes()[1..]);
    made.extend(comments);
    let mut at = 4;
    loop {
        let size = u32::from_be_bytes([0, bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
        let last = bytes[at] & 0x80 != 0;
        at += 4 + size as usize;
        if last {
            break;
        }
    }
    made.extend(&bytes[at..]);
    fs::write(&path, made).unwrap();
    path
}

#[test]
#[cfg_attr(miri, ignore)]
fn flac_that_names_only_its_encoder_takes_a_tag() {
    let dir = tempfile::tempdir().unwrap();
    let path = flac_with(dir.path(), "a.flac", &[]);
    edit(&path, TagField::Title, "Novo").unwrap();
    assert!(holds(&fs::read(&path).unwrap(), b"reference libFLAC"));
    edit(&path, TagField::Title, "").unwrap();
    edit(&path, TagField::Title, "Novo").unwrap();
    assert_eq!(field(&path, TagField::Title), "Novo");
}

#[test]
#[cfg_attr(miri, ignore)]
fn field_under_two_names_changes_in_both() {
    let dir = tempfile::tempdir().unwrap();
    let names = ["DATE=2001", "YEAR=2001", "ALBUMARTIST=A", "ALBUM ARTIST=A"];
    let path = flac_with(dir.path(), "a.flac", &names);
    edit(&path, TagField::Date, "2010").unwrap();
    edit(&path, TagField::AlbumArtist, "B").unwrap();
    let written = fs::read(&path).unwrap();
    for text in ["DATE=2010", "YEAR=2010", "ALBUMARTIST=B", "ALBUM ARTIST=B"] {
        assert!(holds(&written, text.as_bytes()), "{text}");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn atoms_of_one_byte_keep_their_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = song(dir.path(), "a.m4a", &["-metadata", "media_type=10"]);
    let atom = b"stik\0\0\0\x11data\0\0\0\x15\0\0\0\0\x0a";
    assert!(holds(&fs::read(&path).unwrap(), atom));
    edit(&path, TagField::Title, "Novo").unwrap();
    assert!(holds(&fs::read(&path).unwrap(), atom));
}

#[test]
#[cfg_attr(miri, ignore)]
fn id3_frames_that_would_go_unseen_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let refused: [(&str, u8, Frames); 6] = [
        ("links", 3, &[("WOAR", b"http://a"), ("WOAR", b"http://b")]),
        (
            "ratings",
            4,
            &[
                ("POPM", b"a\0\x01\0\0\0\x01"),
                ("POPM", b"a\0\x02\0\0\0\x01"),
            ],
        ),
        (
            "texts of a tag that moves on",
            3,
            &[("TSOP", b"\0A"), ("TXXX", b"\0k\0x"), ("TXXX", b"\0k\0y")],
        ),
        (
            "a name against the standard",
            3,
            &[("TSOP", b"\0A"), ("tx+y", b"\0x")],
        ),
        (
            "a year of two digits",
            3,
            &[("TSOP", b"\0A"), ("TYER", b"\x0098")],
        ),
        (
            "a rating without its count",
            3,
            &[("TPE1", b"\0Ana"), ("POPM", b"a\0\x01")],
        ),
    ];
    for (what, version, frames) in refused {
        let path = mp3_with(dir.path(), "a.mp3", &id3(version, frames));
        let before = fs::read(&path).unwrap();
        assert!(edit(&path, TagField::Title, "Novo").is_err(), "{what}");
        assert_eq!(fs::read(&path).unwrap(), before, "{what}");
        assert!(read_tags(path.to_str().unwrap()).is_ok(), "{what}");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn id3_tag_inside_another_container_is_counted() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a.wav", "a.aiff"] {
        for (frames, saved) in [
            (&[("TPE1", &b"\0Ana"[..]), ("WOAR", b"http://a")][..], true),
            (&[("WOAR", b"http://a"), ("WOAR", b"http://b")], false),
        ] {
            let path = dir.path().join(name);
            ffmpeg(&["-f", "lavfi", "-i", "sine=duration=0.5"], &path);
            let mut tag = id3(3, frames);
            tag.resize(tag.len().next_multiple_of(2), 0);
            let mut file = fs::read(&path).unwrap();
            let size = |size: usize| match name {
                "a.wav" => (size as u32).to_le_bytes(),
                _ => (size as u32).to_be_bytes(),
            };
            file.extend(b"ID3 ");
            file.extend(size(tag.len()));
            file.extend(tag);
            let whole = size(file.len() - 8);
            file[4..8].copy_from_slice(&whole);
            fs::write(&path, file).unwrap();
            assert_eq!(edit(&path, TagField::Album, "Mar").is_ok(), saved, "{name}");
        }
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn id3_tag_kept_from_looking_like_sound_is_edited() {
    let dir = tempfile::tempdir().unwrap();
    for version in [3, 4] {
        // A zero follows each byte of all ones.
        let mut tag = id3(
            version,
            &[("TPE1", b"\x01\xff\0\xfeA\0"), ("TALB", b"\0Mar")],
        );
        tag[5] = 0x80;
        if version == 3 {
            // The size of the frame leaves the added zero out.
            tag[17] -= 1;
        }
        let path = mp3_with(dir.path(), "a.mp3", &tag);
        edit(&path, TagField::Title, "Novo").unwrap_or_else(|e| panic!("{version}: {e}"));
        assert_eq!(field(&path, TagField::Artist), "A");
        assert_eq!(field(&path, TagField::Album), "Mar");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn date_in_the_frames_of_an_older_id3_is_edited() {
    let dir = tempfile::tempdir().unwrap();
    let frames: [(&str, &[u8]); 2] = [("TYER", b"\x002004"), ("TDAT", b"\x000105")];
    let path = mp3_with(dir.path(), "a.mp3", &id3(4, &frames));
    assert_eq!(field(&path, TagField::Date), "2004-05-01");
    edit(&path, TagField::Date, "2010").unwrap();
    assert_eq!(all_tags(&path)["date"], "2010");
    edit(&path, TagField::Date, "").unwrap();
    assert_eq!(all_tags(&path).get("date"), None);
}

#[test]
#[cfg_attr(miri, ignore)]
fn id3v1_with_an_accent_is_edited() {
    let dir = tempfile::tempdir().unwrap();
    let mut tag = b"TAGCan\xe7\xe3o".to_vec();
    tag.resize(93, 0);
    tag.extend(b"2004");
    tag.resize(128, 0);
    let path = mp3_with(dir.path(), "a.mp3", &[]);
    let sound = fs::read(&path).unwrap();
    fs::write(&path, [sound, tag].concat()).unwrap();
    edit(&path, TagField::Genre, "Jazz").unwrap();
    assert_eq!(field(&path, TagField::Title), "Canção");
    assert_eq!(all_tags(&path)["title"], "Canção");
}

#[test]
#[cfg_attr(miri, ignore)]
fn repeated_names_ffmpeg_would_join_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mka = song(dir.path(), "a.mka", &["-c:a", "flac"]);
    let mut bytes = fs::read(&mka).unwrap();
    // Two names of one length make a repeated one.
    let at = bytes.windows(7).position(|w| w == b"OWN_KEY").unwrap();
    bytes[at..at + 7].copy_from_slice(b"COMMENT");
    fs::write(&mka, bytes).unwrap();
    let oga = song(
        dir.path(),
        "a.oga",
        &["-c:a", "flac", "-metadata:s:a", "performer=Ana;Bia"],
    );
    for path in [mka, oga] {
        let before = fs::read(&path).unwrap();
        assert!(edit(&path, TagField::Title, "Novo").is_err(), "{path:?}");
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

/// An APEv2 tag of `items`, each its name and text.
fn ape(items: &[(&str, &str)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, text) in items {
        body.extend((text.len() as u32).to_le_bytes());
        body.extend([0; 4]);
        body.extend(name.bytes().chain([0]).chain(text.bytes()));
    }
    let edge = |kind: u8| {
        let mut edge = b"APETAGEX".to_vec();
        for number in [2000, body.len() as u32 + 32, items.len() as u32] {
            edge.extend(number.to_le_bytes());
        }
        edge.extend([0, 0, 0, kind]);
        edge.extend([0; 8]);
        edge
    };
    [edge(0xa0), body.clone(), edge(0x80)].concat()
}

#[test]
#[cfg_attr(miri, ignore)]
fn mp3_with_an_ape_tag_is_edited_where_players_read() {
    let dir = tempfile::tempdir().unwrap();
    let gain = ("REPLAYGAIN_TRACK_GAIN", "-3 dB");
    let mut v1 = b"TAGOld".to_vec();
    v1.resize(33, 0);
    v1.extend(b"Ana");
    v1.resize(127, 0);
    v1.push(17);
    let named = ape(&[gain, ("Title", "Old"), ("Artist", "Ana"), ("Genre", "Rock")]);
    let ends = [
        ("gain beside ID3v1", [ape(&[gain]), v1].concat()),
        ("APE alone", named),
    ];
    for (what, end) in ends {
        let path = mp3_with(dir.path(), "a.mp3", &[]);
        let sound = fs::read(&path).unwrap();
        fs::write(&path, [sound, end].concat()).unwrap();
        let long = "A title no ID3v1 tag has the place for";
        edit(&path, TagField::Title, long).unwrap();
        edit(&path, TagField::AlbumArtist, "Bia").unwrap();
        let tags = all_tags(&path);
        let shown = ["title", "artist", "genre", "album_artist"].map(|name| tags[name].as_str());
        assert_eq!(shown, [long, "Ana", "Rock", "Bia"], "{what}");
        assert!(holds(&fs::read(&path).unwrap(), b"-3 dB"), "{what}");
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn clearing_the_date_clears_the_release_and_the_recording() {
    let dir = tempfile::tempdir().unwrap();
    let dates: [(&str, &[u8]); 2] = [("TDRL", b"\x002004"), ("TDRC", b"\x001999")];
    let path = mp3_with(dir.path(), "a.mp3", &id3(4, &dates));
    assert_eq!(field(&path, TagField::Date), "2004");
    edit(&path, TagField::Date, "").unwrap();
    assert_eq!(field(&path, TagField::Date), "");
    assert_eq!(all_tags(&path).get("date"), None);
}

#[test]
#[cfg_attr(miri, ignore)]
fn matroska_tags_ffmpeg_would_drop_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let element = |id: &[u8], content: &[u8]| [id, &[0x80 | content.len() as u8], content].concat();
    let performer = |more: &[u8]| {
        let name = element(&[0x45, 0xa3], b"PERFORMER");
        let text = element(&[0x44, 0x87], b"Bia");
        element(&[0x67, 0xc8], &[&name, &text, more].concat())
    };
    let level: &[u8] = &[0x68, 0xca];
    let binary = element(&[0x44, 0x85], b"\x01");
    let rows: [(&[u8], &[u8], &[u8], bool); 6] = [
        (level, &[50], b"", true),
        (level, &[0, 50], b"", true),
        (level, &[30], b"", false),
        (&[0x63, 0xca], b"ALBUM", b"", false),
        (level, &[50], &binary, false),
        (level, &[50], &performer(b""), false),
    ];
    for (id, value, more, saved) in rows {
        let path = song(dir.path(), "a.mka", &["-c:a", "flac"]);
        let target = element(&[0x63, 0xc0], &element(id, value));
        let tag = element(&[0x73, 0x73], &[target, performer(more)].concat());
        let tags = element(&[0x12, 0x54, 0xc3, 0x67], &tag);
        let mut file = fs::read(&path).unwrap();
        let segment = [0x18, 0x53, 0x80, 0x67, 0x01];
        let size = file.windows(5).position(|w| w == segment).unwrap() + 4;
        let whole = u64::from_be_bytes(file[size..size + 8].try_into().unwrap());
        let whole = whole + tags.len() as u64;
        file[size..size + 8].copy_from_slice(&whole.to_be_bytes());
        file.extend(tags);
        fs::write(&path, &file).unwrap();
        let edited = edit(&path, TagField::Title, "Novo");
        assert_eq!(
            edited.is_ok(),
            saved,
            "{id:x?} {value:?} {more:x?}: {edited:?}"
        );
        assert_eq!(fs::read(&path).unwrap() == file, !saved);
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn odd_dates_stop_no_edit_and_none_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let with = |tags: &[&[u8]]| {
        let path = mp3_with(dir.path(), "a.mp3", &[]);
        let sound = fs::read(&path).unwrap();
        fs::write(&path, [&sound, tags.concat().as_slice()].concat()).unwrap();
        path
    };
    for (year, shown) in [
        ("1999/05/03", Some("1999")),
        ("1999-5-3", Some("1999")),
        ("1999-2000", Some("1999")),
        ("2004\x002005", Some("2004")),
        ("2004-05-03", Some("2004-05-03")),
        ("1998-99", Some("1998")),
        ("2004-13-45", Some("2004")),
        ("2004-05-01T25:00:00", Some("2004")),
        ("20040501", Some("2004-05-01")),
        (" 2004", Some("2004")),
        ("c. 1985", None),
        ("85", None),
    ] {
        let path = with(&[&ape(&[("Year", year)])]);
        edit(&path, TagField::Title, "Novo").unwrap_or_else(|e| panic!("{year}: {e}"));
        let date = all_tags(&path).get("date").cloned();
        assert_eq!(date.as_deref(), shown, "{year}");
        assert!(holds(&fs::read(&path).unwrap(), year.as_bytes()), "{year}");
    }

    // A year no tag can hold would go with the ID3v1 that has it.
    let mut v1 = b"TAGOld".to_vec();
    v1.resize(93, 0);
    v1.extend(b"85");
    v1.resize(128, 0);
    let path = with(&[&ape(&[("REPLAYGAIN_TRACK_GAIN", "-3 dB")]), &v1]);
    let before = fs::read(&path).unwrap();
    assert!(edit(&path, TagField::Title, "Novo").is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
#[cfg_attr(miri, ignore)]
fn id3v1_padding_and_empty_year_are_not_copied() {
    let dir = tempfile::tempdir().unwrap();
    let path = mp3_with(dir.path(), "a.mp3", &[]);
    let sound = fs::read(&path).unwrap();
    for year in ["0\0\0\0", "0000"] {
        let v1 = format!("TAG{:30}{:30}{:30}{year}{:30}\u{11}", "Old", "Ana", "", "");
        fs::write(&path, [&sound, v1.as_bytes()].concat()).unwrap();
        edit(&path, TagField::Title, "Novo").unwrap();
        let tags = all_tags(&path);
        assert_eq!(tags["title"], "Novo");
        assert_eq!(tags["artist"], "Ana");
        assert_eq!(tags["genre"], "Rock");
        for absent in ["album", "comment", "date"] {
            assert_eq!(tags.get(absent), None, "{absent}");
        }
    }
}

#[test]
#[cfg_attr(miri, ignore)]
fn fields_an_id3v2_tag_lacks_come_from_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = mp3_with(dir.path(), "a.mp3", &id3(4, &[("TSSE", b"\0Lavf")]));
    let sound = fs::read(&path).unwrap();
    let tags = ape(&[("Artist", "Ana"), ("Comment", "one\0two")]);
    fs::write(&path, [sound, tags].concat()).unwrap();
    edit(&path, TagField::Title, "Novo").unwrap();
    assert_eq!(all_tags(&path)["artist"], "Ana");
    assert_eq!(field(&path, TagField::Comment), "one; two");
    edit(&path, TagField::Album, "Mar").unwrap();
    assert!(holds(&fs::read(&path).unwrap(), b"one\0two"));
}
