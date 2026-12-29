use std::io;
use std::path::Path;

use super::*;
use crate::media::iptv::PlaylistEntries;
use crate::media::playlist_scan::playlist_io::network_entries;

/// `content` written to `name` in a new directory, which the caller keeps.
fn playlist(name: &str, content: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, content).unwrap();
    (dir, path)
}

fn addresses(list: &PlaylistEntries<PlaylistItem>) -> Vec<String> {
    list.entries
        .iter()
        .map(|item| item.address.clone())
        .collect()
}

fn entries(name: &str, content: &str) -> PlaylistEntries<PlaylistItem> {
    let (_dir, path) = playlist(name, content.as_bytes());
    parse_playlist_file(&path).unwrap()
}

#[test]
fn m3u_keeps_stream_urls() {
    let list = entries(
        "test.m3u",
        "#EXTM3U\n#EXTINF:-1,Station\nhttp://stream.example.com/live\n\n# comment\n  #EXTINF:0,x\nHTTPS://secure.example.com/audio.mp3\n",
    );
    assert_eq!(
        (addresses(&list), list.skipped),
        (
            vec![
                "http://stream.example.com/live".to_string(),
                "HTTPS://secure.example.com/audio.mp3".to_string()
            ],
            0
        )
    );
}

#[test]
fn local_entries_resolve_against_the_list() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["song.mp3", " spaced.ogg ", "a b.flac"] {
        std::fs::write(dir.path().join(name), b"").unwrap();
    }
    let folder = dir.path().to_str().unwrap();
    let m3u = dir.path().join("list.m3u");
    std::fs::write(
        &m3u,
        format!(
            "song.mp3\n spaced.ogg \n  {folder}/song.mp3\nfile://{}/a%20b.flac\nmissing.mp3\n",
            folder.replace(' ', "%20")
        ),
    )
    .unwrap();
    let list = parse_playlist_file(&m3u).unwrap();
    assert_eq!(
        (addresses(&list), list.skipped),
        (
            vec![
                format!("{folder}/song.mp3"),
                format!("{folder}/ spaced.ogg "),
                format!("{folder}/song.mp3"),
                format!("{folder}/a b.flac"),
            ],
            1
        )
    );
}

/// The library is searched by path text, which has no `.` or `..`.
#[test]
fn dotted_entries_name_the_plain_path() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().to_str().unwrap();
    for name in ["Lists", "Music", "Music/deep", "Elsewhere"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    std::fs::write(dir.path().join("Music/a.mp3"), b"a").unwrap();
    std::fs::write(dir.path().join("Lists/b.mp3"), b"b").unwrap();
    // Through the link, `..` is Music, not Elsewhere.
    std::os::unix::fs::symlink(
        dir.path().join("Music/deep"),
        dir.path().join("Elsewhere/link"),
    )
    .unwrap();
    let m3u = dir.path().join("Lists/list.m3u");
    std::fs::write(
        &m3u,
        format!(
            "../Music/a.mp3\n./b.mp3\n{folder}/Lists/../Music/./a.mp3\n../Elsewhere/link/../a.mp3\n"
        ),
    )
    .unwrap();
    assert_eq!(
        addresses(&parse_playlist_file(&m3u).unwrap()),
        [
            format!("{folder}/Music/a.mp3"),
            format!("{folder}/Lists/b.mp3"),
            format!("{folder}/Music/a.mp3"),
            format!("{folder}/Lists/../Elsewhere/link/../a.mp3"),
        ]
    );
}

#[test]
fn pls_is_read_in_index_order() {
    let list = entries(
        "radio.pls",
        "[playlist]\nFile2=http://stream2.example.com\nTitle2=Two\nfile1=http://stream1.example.com\nNumberOfEntries=2\n",
    );
    assert_eq!(
        addresses(&list),
        ["http://stream1.example.com", "http://stream2.example.com"]
    );
}

#[test]
fn malformed_files_are_errors() {
    for (name, content) in [
        ("nul.m3u", &b"http://a/1\nbad\0path\n"[..]),
        ("twice.pls", b"File1=http://a\nFile1=http://b\n"),
        ("zero.pls", b"File0=http://a\n"),
        ("word.pls", b"FileX=http://a\n"),
    ] {
        let (_dir, path) = playlist(name, content);
        assert_eq!(
            parse_playlist_file(&path).map_err(|error| error.kind()),
            Err(io::ErrorKind::InvalidData),
            "{name}"
        );
    }
    assert_eq!(
        parse_playlist_file(Path::new("/nonexistent/playlist.m3u")).map_err(|e| e.kind()),
        Err(io::ErrorKind::NotFound)
    );
}

#[test]
fn comment_only_list_is_empty() {
    let list = entries("empty.m3u", "#EXTM3U\n# nothing\n");
    assert!(list.entries.is_empty() && list.skipped == 0 && !list.truncated);
}

#[test]
fn latin1_list_still_reads() {
    let (_dir, path) = playlist("old.m3u", b"#EXTINF:-1,Not\xedcias\nhttp://a/not\xedcias\n");
    assert_eq!(
        addresses(&parse_playlist_file(&path).unwrap()),
        ["http://a/notícias"]
    );
}

#[test]
fn oversize_file_is_refused() {
    let (_dir, path) = playlist("large.m3u", b"");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    assert!(parse_playlist_file(&path).is_err());
    std::fs::write(&path, vec![b'#'; 16 * 1024 * 1024]).unwrap();
    assert_eq!(
        addresses(&parse_playlist_file(&path).unwrap()),
        Vec::<String>::new()
    );
}

#[test]
fn entry_caps_keep_the_first_entries() {
    let at_cap = "http://a/\n".repeat(100_000);
    let list = entries("list.m3u", &at_cap);
    assert_eq!((list.entries.len(), list.truncated), (100_000, false));
    let list = entries("list.m3u", &format!("{at_cap}http://b/\n"));
    assert_eq!((list.entries.len(), list.truncated), (100_000, true));
    assert_eq!(addresses(&list).last().unwrap(), "http://a/");

    let mut pls = String::from("[playlist]\n");
    for index in (1..=100_001).rev() {
        pls.push_str(&format!("File{index}=http://a/{index}\n"));
    }
    let list = entries("long.pls", &pls);
    assert_eq!((list.entries.len(), list.truncated), (100_000, true));
    assert_eq!(addresses(&list)[0], "http://a/1");
    assert_eq!(addresses(&list).last().unwrap(), "http://a/100000");
}

proptest::proptest! {
    // Any file name the writer accepts, blanks, `#` and `%` included, reads back.
    #[test]
    fn written_names_read_back(
        names in proptest::collection::btree_set("[ #%a-z0-9\\t.:\u{a0}é\u{feff}-]{1,12}", 1..6)
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut files = Vec::new();
        for name in names.iter().filter(|name| !matches!(name.as_str(), "." | "..")) {
            let path = dir.path().join(name);
            std::fs::write(&path, b"fake").unwrap();
            files.push(path.to_str().unwrap().to_owned());
        }
        let m3u = dir.path().join("list.m3u8");
        write_m3u(&m3u, &files.iter().cloned().map(PlaylistItem::new).collect::<Vec<_>>()).unwrap();
        proptest::prop_assert_eq!(addresses(&parse_playlist_file(&m3u).unwrap()), files);
    }
}

#[test]
fn write_m3u_refuses_line_breaks() {
    let dir = tempfile::tempdir().unwrap();
    let m3u = dir.path().join("list.m3u8");
    assert!(write_m3u(&m3u, &[PlaylistItem::new("/a\n/etc/passwd".to_string())]).is_err());
    assert!(!m3u.exists());
}

#[test]
fn hostile_entries_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let control = dir.path().join("control.mp3");
    std::fs::write(&control, b"fake").unwrap();
    let control = control.to_string_lossy().into_owned();
    let link = dir.path().join("hostname.mp3");
    std::os::unix::fs::symlink("/etc/hostname", &link).unwrap();
    let to_root = "../".repeat(dir.path().components().count());
    let written = dir.path().join("written");
    let rows = [
        "/etc/passwd".to_string(),
        format!("{to_root}etc/passwd"),
        link.to_string_lossy().into_owned(),
        "/proc/self/environ".to_string(),
        "/dev/stdin".to_string(),
        "/etc".to_string(),
        "file:///etc/passwd".to_string(),
        format!(
            "av://lavfi:sine,ametadata=mode=print:file={}",
            written.display()
        ),
        "fdclose://0".to_string(),
        "memory://#EXTM3U".to_string(),
    ];
    let m3u = dir.path().join("hostile.m3u");
    let pls = dir.path().join("hostile.pls");
    let mut leaks = Vec::new();
    for row in &rows {
        std::fs::write(&m3u, format!("#EXTM3U\n{control}\n{row}\n")).unwrap();
        std::fs::write(&pls, format!("[playlist]\nFile1={control}\nFile2={row}\n")).unwrap();
        for path in [&m3u, &pls] {
            let list = parse_playlist_file(path).unwrap();
            if addresses(&list) != [control.clone()] || list.skipped != 1 {
                leaks.push(format!("{} {row}: {list:?}", path.display()));
            }
        }
    }
    assert!(leaks.is_empty(), "entries kept: {leaks:#?}");
}

#[test]
fn only_web_lists_are_playlist_addresses() {
    for address in [
        "http://radio.example/listen.m3u",
        "HTTPS://radio.example/listen.PLS?sid=1&t=.mp3#top",
    ] {
        assert!(is_playlist_address(address), "{address}");
    }
    for address in [
        "http://radio.example/live.m3u8",
        "http://radio.example/song.mp3?from=list.m3u",
        "rtsp://radio.example/list.m3u",
        "/music/list.m3u",
    ] {
        assert!(!is_playlist_address(address), "{address}");
    }
}

#[test]
fn network_entries_resolve_against_the_address() {
    let list = network_entries(
        "http://radio.example/lists/day.m3u?key=1",
        b"#EXTM3U\n#EXTINF:0,One\none.mp3\n../two songs.mp3\n/three.mp3\nhttps://other.example/four.mp3\n".to_vec(),
    )
    .unwrap();
    assert_eq!(
        (addresses(&list), list.skipped),
        (
            [
                "http://radio.example/lists/one.mp3",
                "http://radio.example/two%20songs.mp3",
                "http://radio.example/three.mp3",
                "https://other.example/four.mp3",
            ]
            .map(String::from)
            .to_vec(),
            0
        )
    );
    let list = network_entries(
        "http://radio.example/a.pls",
        b"[playlist]\nFile2=b.ogg\nFile1=a.ogg\n".to_vec(),
    )
    .unwrap();
    assert_eq!(
        addresses(&list),
        ["http://radio.example/a.ogg", "http://radio.example/b.ogg"]
    );
}

#[test]
fn network_list_names_no_file_of_this_computer() {
    let dir = tempfile::tempdir().unwrap();
    let song = dir.path().join("song.mp3");
    std::fs::write(&song, b"").unwrap();
    let song = song.to_str().unwrap();
    let list = network_entries(
        "http://radio.example/a.m3u",
        format!("file://{song}\nfile:{song}\nav://lavfi:sine\n{song}\n").into_bytes(),
    )
    .unwrap();
    // A bare path is one on the server.
    assert_eq!(addresses(&list), [format!("http://radio.example{song}")]);
    assert_eq!(list.skipped, 3);
}

#[test]
fn hls_stream_stays_one_entry() {
    let address = "http://radio.example/live.m3u";
    let list = network_entries(
        address,
        b"#EXTM3U\n#EXT-X-TARGETDURATION:10\n#EXTINF:10,\n1.ts\n#EXTINF:10,\n2.ts\n".to_vec(),
    )
    .unwrap();
    assert_eq!(addresses(&list), [address]);
}

/// Oracle: the extended M3U and PLS formats as Winamp wrote them.
#[test]
fn lists_name_their_entries() {
    let named = |address: &str, title: Option<&str>, seconds| PlaylistItem {
        address: address.to_owned(),
        title: title.map(str::to_owned),
        seconds,
    };
    let list = network_entries(
        "http://radio.example/a.m3u",
        b"#EXTM3U\n#EXTINF:-1 tvg-name=\"x,y\",Globo, SP\nhttp://a/1\nhttp://a/2\n\
          #EXTINF:215,Ana - Mar\nhttp://a/3.mp3\n#EXTINF:0,http://ana:pw@a/4\nhttp://a/4\n"
            .to_vec(),
    )
    .unwrap();
    assert_eq!(
        list.entries,
        [
            named("http://a/1", Some("Globo, SP"), None),
            named("http://a/2", None, None),
            named("http://a/3.mp3", Some("Ana - Mar"), Some(215.0)),
            named("http://a/4", None, None),
        ]
    );
    let list = network_entries(
        "http://radio.example/a.pls",
        b"[playlist]\nTitle2=Two\nFile2=http://a/2\nFile1=http://a/1\nLength1=-1\nTitle1=One\nLength2=9\n"
            .to_vec(),
    )
    .unwrap();
    assert_eq!(
        list.entries,
        [
            named("http://a/1", Some("One"), None),
            named("http://a/2", Some("Two"), Some(9.0)),
        ]
    );
}

#[test]
fn written_list_names_its_songs() {
    let dir = tempfile::tempdir().unwrap();
    let m3u = dir.path().join("list.m3u8");
    let song = PlaylistItem {
        address: "/music/01.flac".to_owned(),
        title: Some("Ana - Mar\nAzul".to_owned()),
        seconds: Some(214.6),
    };
    let unknown = PlaylistItem::new("/music/02.flac".to_owned());
    write_m3u(&m3u, &[song, unknown]).unwrap();
    assert_eq!(
        std::fs::read_to_string(&m3u).unwrap(),
        "#EXTM3U\n#EXTINF:215,Ana - Mar Azul\n/music/01.flac\n#EXTINF:-1,02\n/music/02.flac\n"
    );
}
