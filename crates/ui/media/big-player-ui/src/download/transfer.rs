//! HTTP download worker: streamed read with cancel polling, progress counters
//! and the file name derived from the URL.

use super::DownloadProgress;
use big_media_data::staging::CommitOutcome;
use std::sync::atomic::Ordering;

/// A download fails after this long without receiving a byte; its total length is unbounded.
const STALL_TIMEOUT_SECS: u64 = 30;

/// What [`download_file`] does when `dest` already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExistingDestination {
    /// Replace it, for a destination the person confirmed in a save dialog.
    Replace,
    /// Keep it and fail with `EEXIST`; an empty body is refused too.
    Keep,
}

/// Stream `url` to `dest`, updating `progress` and polling its cancel flag.
///
/// # Errors
///
/// A message for the person: the request fails or answers with an error
/// status, the file cannot be written, `dest` exists and is kept, or the
/// download is cancelled.
pub fn download_file(
    url: &str,
    dest: &std::path::Path,
    existing: ExistingDestination,
    progress: &DownloadProgress,
) -> Result<(), String> {
    use big_os_kit::http_client::{RequestHeaders, http_get_stream};
    use std::io::{Read as _, Write as _};

    let mut download_response = http_get_stream(
        url,
        &RequestHeaders::default(),
        std::time::Duration::from_secs(STALL_TIMEOUT_SECS),
    )
    .map_err(|error| error.to_string())?;
    if !(200..300).contains(&download_response.status) {
        return Err(format!("HTTP {}", download_response.status));
    }

    if let Some(total_bytes) = download_response.content_length {
        progress.total_bytes.store(total_bytes, Ordering::Relaxed);
    }

    let stage = big_media_data::staging::StagedFile::new(dest).map_err(|e| e.to_string())?;
    let mut file = std::fs::File::create(stage.path()).map_err(|e| e.to_string())?;
    let mut chunk = vec![0_u8; 64 * 1024];
    while !progress.cancelled.load(Ordering::Relaxed) {
        let read = match download_response.reader.read(&mut chunk) {
            Ok(read) => read,
            // A signal stopped the read before any byte came: read again.
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.to_string()),
        };
        if read == 0 {
            break;
        }
        file.write_all(&chunk[..read])
            .map_err(|error| error.to_string())?;
        progress
            .bytes_downloaded
            .fetch_add(read as u64, Ordering::Relaxed);
    }
    drop(file);
    if progress.cancelled.load(Ordering::Relaxed) {
        return Err("Download cancelled".into());
    }
    match existing {
        ExistingDestination::Replace => {
            big_os_kit::file_io::rename(stage.path(), dest).map_err(|e| e.to_string())
        }
        ExistingDestination::Keep => match stage.publish(dest).map_err(|e| e.to_string())? {
            CommitOutcome::Durable => Ok(()),
            CommitOutcome::PublishedNotSynced(error) => {
                log::warn!("[download] saved, but syncing its folder failed: {error}");
                Ok(())
            }
        },
    }
}

/// Falls back to `<fallback_title>.mp3` when the URL has no recognizable filename.
pub fn filename_from_url(url: &str, fallback_title: &str) -> String {
    // The title comes from the feed: keep it a single path component.
    let title = fallback_title.replace(['/', '\0'], "_");
    let title = if title.trim_matches('.').is_empty() {
        "episode"
    } else {
        &title
    };
    big_media_engines::url::filename_from_url_path(url, &format!("{title}.mp3"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a complete body reaches `dest`; `Keep` also refuses an empty body and an existing file.
    #[test]
    fn downloads_publish_only_complete_files() {
        use std::io::{Read, Write};
        use std::sync::atomic::AtomicBool;
        let dir = std::env::temp_dir().join(format!("download-transaction-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let dest = dir.join("episode.mp3");
        let modes = ["success", "cancel", "http-error", "cut-short"];
        for existing in [ExistingDestination::Replace, ExistingDestination::Keep] {
            for previous in [false, true] {
                for (size, mode) in [0, 5, 25]
                    .into_iter()
                    .flat_map(|size| modes.map(|mode| (size, mode)))
                {
                    if previous {
                        std::fs::write(&dest, b"previous download").unwrap();
                    }
                    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                    let url = format!("http://{}/episode.mp3", listener.local_addr().unwrap());
                    let body = vec![b'x'; size];
                    let reply = body.clone();
                    let server = std::thread::spawn(move || {
                        let (mut stream, _) = listener.accept().unwrap();
                        stream
                            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                            .unwrap();
                        let mut request = [0; 2048];
                        assert!(stream.read(&mut request).unwrap() > 0);
                        let status = if mode == "http-error" {
                            "503 Unavailable"
                        } else {
                            "200 OK"
                        };
                        let header = format!(
                            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            reply.len() + usize::from(mode == "cut-short")
                        );
                        stream.write_all(header.as_bytes()).unwrap();
                        let _ = stream.write_all(&reply);
                    });
                    let progress = DownloadProgress {
                        cancelled: AtomicBool::new(mode == "cancel"),
                        ..Default::default()
                    };
                    let result = download_file(&url, &dest, existing, &progress);
                    server.join().unwrap();
                    let case = format!("{existing:?} previous={previous} size={size} {mode}");
                    let published = mode == "success"
                        && (existing == ExistingDestination::Replace || (!previous && size > 0));
                    if published {
                        assert!(result.is_ok(), "{case}: {result:?}");
                        assert_eq!(std::fs::read(&dest).unwrap(), body, "{case}");
                    } else if previous {
                        assert!(result.is_err(), "{case}");
                        assert_eq!(
                            std::fs::read(&dest).unwrap(),
                            b"previous download",
                            "{case}"
                        );
                    } else {
                        assert!(result.is_err(), "{case}");
                        assert!(!dest.exists(), "{case}");
                    }
                    let _ = std::fs::remove_file(&dest);
                    assert_eq!(
                        std::fs::read_dir(&dir).unwrap().count(),
                        0,
                        "{case}: staging survived completion"
                    );
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn filename_standard_url() {
        assert_eq!(
            filename_from_url("http://example.com/episodes/ep01.mp3", "Episode 1"),
            "ep01.mp3"
        );
    }

    #[test]
    fn filename_url_with_query_params() {
        assert_eq!(
            filename_from_url("http://example.com/ep01.mp3?token=abc&t=123", "Episode 1"),
            "ep01.mp3"
        );
    }

    #[test]
    fn filename_trailing_slash() {
        assert_eq!(
            filename_from_url("http://example.com/path/", "My Episode"),
            "My Episode.mp3"
        );
    }

    #[test]
    fn filename_no_extension() {
        assert_eq!(
            filename_from_url("http://example.com/no-ext", "Fallback Title"),
            "Fallback Title.mp3"
        );
    }

    #[test]
    fn filename_empty_url() {
        assert_eq!(filename_from_url("", "Title"), "Title.mp3");
        assert_eq!(filename_from_url("", "../../x"), ".._.._x.mp3");
        assert_eq!(filename_from_url("", ".."), "episode.mp3");
    }

    #[test]
    fn filename_deep_path() {
        assert_eq!(
            filename_from_url("http://cdn.example.com/a/b/c/d/episode.ogg", "ep"),
            "episode.ogg"
        );
    }

    #[test]
    fn filename_preserves_original_extension() {
        assert_eq!(filename_from_url("http://x.com/file.m4a", "ep"), "file.m4a");
    }
}
