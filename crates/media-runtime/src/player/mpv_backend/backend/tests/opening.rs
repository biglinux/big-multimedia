//! What mpv opens besides the file it was given, and the playlist it gets.

use super::*;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;

const PERSON: TargetSource = TargetSource::Person;

/// An address on this computer that serves the files of a folder and writes
/// down what it was asked for.
struct Site {
    address: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Site {
    fn serve(dir: &Path) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let (dir, heard) = (dir.to_owned(), asked.clone());
        std::thread::spawn(move || {
            for connection in listener.incoming() {
                let mut connection = connection.unwrap();
                let mut lines = BufReader::new(connection.try_clone().unwrap()).lines();
                let request = lines.next().unwrap().unwrap();
                // Closing with a request half read would reset the connection.
                while lines.next().unwrap().unwrap() != "" {}
                let path = request.split(' ').nth(1).unwrap().to_owned();
                let body = std::fs::read(dir.join(&path[1..]));
                heard.lock().unwrap().push(path);
                let (status, body) = body.map_or(("404 Not Found", Vec::new()), |b| ("200 OK", b));
                let length = body.len();
                let head = format!("HTTP/1.0 {status}\r\nContent-Length: {length}\r\n\r\n");
                // The player may leave before the end of a file.
                let _ = connection.write_all(&[head.into_bytes(), body].concat());
            }
        });
        Self { address, asked }
    }

    /// What was asked for since the last call.
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }

    /// Texts that lead mpv to this address, by the format each is in.
    fn lists(&self) -> [(&'static str, String); 4] {
        let at = &self.address;
        [
            ("extended", format!("#EXTM3U\n{at}/extended.mp4\n")),
            ("edl", format!("# mpv EDL v0\n{at}/edl.mp4,0,5\n")),
            (
                "hls",
                format!(
                    "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXTINF:5,\n{at}/hls.ts\n#EXT-X-ENDLIST\n"
                ),
            ),
            (
                "dash",
                format!(
                    r#"<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT5S"
 profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"><Period><AdaptationSet mimeType="text/vtt">
<Representation id="1" bandwidth="1"><BaseURL>{at}/dash.vtt</BaseURL><SegmentList>
<Initialization sourceURL="{at}/init.mp4"/><SegmentURL media="{at}/seg.mp4"/>
</SegmentList></Representation></AdaptationSet></Period></MPD>"#
                ),
            ),
        ]
    }
}

/// The video player's engine without a picture or a sound.
fn film_backend() -> (MpvBackend, async_channel::Receiver<PlayerEvent>) {
    let mpv = MpvClient::with_initializer(|init| {
        apply_playback_options(init)?;
        init.set_option("vo", "null")?;
        init.set_option("ao", "null")
    })
    .unwrap();
    let (tx, rx) = async_channel::unbounded();
    let backend = MpvBackend::finish_mpv_init(mpv, tx, "test-film", "test film", false);
    (backend, rx)
}

/// Open `path` and wait until it plays, or until mpv gives up on it.
fn opens(backend: &MpvBackend, rx: &async_channel::Receiver<PlayerEvent>, path: &Path) -> bool {
    let mut seen = Vec::new();
    backend.load_file(path.to_str().unwrap(), PERSON);
    wait_for_event(rx, &mut seen, "an answer", |event| {
        matches!(
            event,
            PlayerEvent::FileLoaded(_) | PlayerEvent::EndFile(EndReason::Error)
        )
    });
    seen.iter()
        .any(|event| matches!(event, PlayerEvent::FileLoaded(_)))
}

fn external_tracks(backend: &MpvBackend) -> i64 {
    backend.with_mpv(|mpv| {
        let tracks = mpv.get_property::<i64>("track-list/count").unwrap();
        let external = |id: &i64| mpv.get_property(&format!("track-list/{id}/external"));
        (0..tracks).filter(|id| external(id).unwrap()).count() as i64
    })
}

/// Four seconds of silence in a Matroska file, whose ordered chapters play
/// the first second only.
fn write_ordered_film(film: &Path) {
    let arguments = "-v error -f lavfi -i anullsrc=d=4 -c:a flac -f matroska -";
    let arguments: Vec<_> = arguments.split(' ').collect();
    let mut bytes = run("ffmpeg", &arguments);
    let element = |id: &[u8], payload: &[u8]| {
        let size = 0x80 | u8::try_from(payload.len()).unwrap();
        [id, &[size], payload].concat()
    };
    let end = 1_000_000_000_u64.to_be_bytes();
    let chapter = [
        element(&[0x73, 0xC4], &[1]),
        element(&[0x91], &[0]),
        element(&[0x92], &end),
    ];
    let edition = [
        element(&[0x45, 0xDD], &[1]),
        element(&[0xB6], &chapter.concat()),
    ];
    let edition = element(&[0x45, 0xB9], &edition.concat());
    let chapters = element(&[0x10, 0x43, 0xA7, 0x70], &edition);
    let cluster = [0x1F, 0x43, 0xB6, 0x75];
    let at = bytes.windows(4).position(|four| four == cluster).unwrap();
    bytes.splice(at..at, chapters);
    std::fs::write(film, bytes).unwrap();
}

/// Guards: security refusal: a file with a song's or a film's name leads to no
/// address, whatever list it holds, and starts no yt-dlp.
#[test]
fn a_disguised_list_leads_nowhere() {
    use std::os::unix::fs::PermissionsExt as _;
    let temp = tempfile::tempdir().unwrap();
    let site = Site::serve(temp.path());
    let (tool, ran) = (temp.path().join("yt-dlp"), temp.path().join("ran"));
    let script = format!("#!/bin/sh\ntouch '{}'\nexit 1\n", ran.display());
    std::fs::write(&tool, script).unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (backend, rx) in [null_output_backend("test-disguised"), film_backend()] {
        backend.with_mpv(|mpv| {
            let path = format!("ytdl_hook-ytdl_path={}", tool.display());
            mpv.command("change-list", &["script-opts", "append", &path])
                .unwrap();
        });
        for (format, list) in site.lists() {
            for name in ["film.mp4", "film.mkv", "song.mp3", "disc.iso"] {
                let file = temp.path().join(name);
                std::fs::write(&file, &list).unwrap();
                assert!(!opens(&backend, &rx, &file), "{format} as {name}");
                assert_eq!(site.asked(), [""; 0], "{format} as {name}");
            }
            let archive = temp.path().join("songs.zip");
            let (dir, archive) = (temp.path().to_str().unwrap(), archive.to_str().unwrap());
            run(
                "bsdtar",
                &["-C", dir, "--format", "zip", "-cf", archive, "song.mp3"],
            );
            assert!(!opens(&backend, &rx, archive.as_ref()), "{format} in a zip");
            assert_eq!(site.asked(), [""; 0], "{format} in a zip");
        }
    }
    assert!(!ran.exists());
}

/// Guards: security refusal: the song after one from an address is not opened
/// ahead with what that address may follow.
#[test]
fn a_disguised_list_after_a_stream_leads_nowhere() {
    let temp = tempfile::tempdir().unwrap();
    write_silence(temp.path());
    let site = Site::serve(temp.path());
    for (format, list) in site.lists() {
        let next = temp.path().join("next.mp3");
        std::fs::write(&next, list).unwrap();
        let (backend, rx) = null_output_backend("test-ahead");
        backend.with_mpv(|mpv| mpv.set_property("speed", 8.0).unwrap());
        backend.load_file(&format!("{}/silence.wav", site.address), PERSON);
        backend.load_file_append(next.to_str().unwrap(), PERSON);
        wait_for_event(&rx, &mut Vec::new(), "the disguised list fails", |event| {
            matches!(event, PlayerEvent::EndFile(EndReason::Error))
        });
        assert_eq!(site.asked(), ["/silence.wav"], "{format}");
    }
}

/// Guards: security refusal: a subtitle beside a film in parts, or added to a
/// stream, leads to no address. A real one is read in both.
#[test]
fn a_disguised_subtitle_leads_nowhere() {
    let temp = tempfile::tempdir().unwrap();
    write_silence(temp.path());
    let site = Site::serve(temp.path());
    let subtitle = temp.path().join("film.srt");
    let film = temp.path().join("film.mkv");
    write_ordered_film(&film);
    let (backend, rx) = film_backend();
    let real = "1\n00:00:00,000 --> 00:00:04,000\nHello\n".to_owned();
    for (format, text) in site.lists().into_iter().chain([("srt", real)]) {
        let is_real = format == "srt";
        std::fs::write(&subtitle, text).unwrap();
        assert!(opens(&backend, &rx, &film));
        assert_eq!(external_tracks(&backend), i64::from(is_real), "{format}");
        assert_eq!(backend.get_property_f64("duration"), 1.0, "{format}");
        assert_eq!(site.asked(), [""; 0], "{format} beside a film");

        let stream = format!("{}/silence.wav", site.address);
        assert!(opens(&backend, &rx, stream.as_ref()));
        let added = backend.add_subtitle_file(subtitle.to_str().unwrap());
        assert_eq!(added, is_real, "{format}");
        assert_eq!(site.asked(), ["/silence.wav"], "{format} on a stream");
        assert!(backend.get_property_bool("access-references"));
    }
}

/// A list, a folder and an archive the person opens play what they hold, and
/// a stream in pieces plays from its address.
#[test]
fn a_list_plays_what_it_names() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("album");
    std::fs::create_dir(&folder).unwrap();
    let song = write_silence(&folder);
    let site = Site::serve(temp.path());
    let at = |name: &str| temp.path().join(name);
    std::fs::write(at("list.m3u"), format!("#EXTM3U\n{song}\n")).unwrap();
    let archive = at("album.zip");
    let (dir, archive) = (temp.path().to_str().unwrap(), archive.to_str().unwrap());
    run(
        "bsdtar",
        &["-C", dir, "--format", "zip", "-cf", archive, "album"],
    );
    let pieces = at("live.m3u8");
    run(
        "ffmpeg",
        &[
            "-v",
            "error",
            "-i",
            &song,
            "-hls_time",
            "1",
            pieces.to_str().unwrap(),
        ],
    );
    let (backend, rx) = film_backend();
    for target in [at("list.m3u"), folder, at("album.zip"), pieces] {
        assert!(opens(&backend, &rx, &target), "{}", target.display());
    }
    let stream = format!("{}/live.m3u8", site.address);
    assert!(opens(&backend, &rx, stream.as_ref()));
    assert!(site.asked().iter().any(|path| path == "/live0.ts"));
}

/// More entries than mpv has room for at once land in order around the file
/// that plays, whatever their names hold.
#[test]
fn a_large_folder_keeps_its_order() {
    let temp = tempfile::tempdir().unwrap();
    let song = write_silence(temp.path());
    let (backend, _rx) = null_output_backend("test-large");
    let name = |number: usize| format!("/none/ {number}\n.mp3 ");
    let (before, after): (Vec<_>, Vec<_>) = (
        (0..2_000).map(name).collect(),
        (2_001..3_000).map(name).collect(),
    );
    backend.load_file(&song, PERSON);
    backend.load_files_at(&before, PERSON, Some(0));
    backend.load_files_append(&after, PERSON);
    wait_until("the whole folder", || backend.get_playlist_count() == 3_000);
    let listed: Vec<String> = backend.with_mpv(|mpv| {
        let entry = |at| {
            mpv.get_property(&format!("playlist/{at}/filename"))
                .unwrap()
        };
        (0..3_000).map(entry).collect()
    });
    assert_eq!(listed, [before, vec![song], after].concat());
}

/// A folder still going in is dropped by the file opened in its place.
#[test]
fn a_replaced_folder_stops_going_in() {
    let temp = tempfile::tempdir().unwrap();
    let song = write_silence(temp.path());
    let (backend, rx) = null_output_backend("test-replaced");
    let folder = vec!["/none/song.mp3".to_owned(); 5_000];
    for replace in [
        &(|| backend.load_file(&song, PERSON)) as &dyn Fn(),
        &|| {
            backend.playlist_clear();
            backend.load_file(&song, PERSON);
        },
        &|| {
            backend.stop();
            backend.load_file(&song, PERSON);
        },
    ] {
        backend.load_file(&song, PERSON);
        backend.load_files_append(&folder, PERSON);
        replace();
        wait_until("the replies", || backend.queued_loads.is_empty());
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(backend.get_playlist_count(), 1);
        while rx.try_recv().is_ok() {}
    }
}
