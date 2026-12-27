//! Thumbnail extraction (ffmpeg) with Freedesktop file-manager cache reuse.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use big_media_data::disk_cache;
use big_media_data::media_probe::input_protocols;
use big_media_engines::media_files::{IMAGE_EXTENSIONS, extension};
use big_os_kit::subprocess::{BigSubprocessOutputMode, BigSubprocessSpec};
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;

use big_image::{BigRgbaImage, pixbuf_to_rgba, rgba_to_texture};

use super::metadata_cache::{acquire_slot, meta_cache, release_slot};

const MAX_THUMBS: u32 = 6;

/// Most bytes of thumbnails kept from one run to the next, some thousands.
const MAX_CACHE_BYTES: u64 = 128 * 1024 * 1024;

static ACTIVE_THUMBS: AtomicU32 = AtomicU32::new(0);
static PARTIAL_SEQ: AtomicU64 = AtomicU64::new(0);

fn thumbnail_cache_dir(cache_root: &Path) -> Option<PathBuf> {
    let dir = cache_root.join("big-video-player/thumbnails");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

/// Changes with what [`card_frame_spec`] draws, or caches keep serving pictures
/// drawn otherwise.
pub const CARD_FRAME_REVISION: &[u8] = b"2";

/// `path + mtime` so renames or edits invalidate the cached thumb.
fn thumb_hash(path: &str) -> String {
    let mtime =
        big_os_kit::file_io::modified_secs(&big_media_engines::url::media_path(path)).unwrap_or(0);
    format!(
        "{:016x}",
        big_os_kit::stable_hash::hash(&[
            CARD_FRAME_REVISION,
            path.as_bytes(),
            &mtime.to_le_bytes(),
        ])
    )
}

/// Reuses thumbs from Dolphin / Nautilus / Nemo / Thunar.
/// Spec: `$XDG_CACHE_HOME/thumbnails/{size}/{md5(file URI)}.png`, the URI
/// percent-encoded.
fn find_freedesktop_thumbnail(cache_root: &Path, video_path: &str) -> Option<PathBuf> {
    let video = big_media_engines::url::media_path(video_path);
    let uri = glib::filename_to_uri(&video, None).ok()?;
    let checksum = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &uri)?;
    let filename = format!("{checksum}.png");
    let base = cache_root.join("thumbnails");

    let modified = big_os_kit::file_io::modified_secs(&video).unwrap_or(0);
    // `large` (256 px) covers the 240 px cards; bigger ones are only scaled
    // down, and `normal` (128 px) is the last resort.
    for subdir in ["large", "x-large", "xx-large", "normal"] {
        let path = base.join(subdir).join(&filename);
        if path.is_file() && pictured_time(&path) == Some(modified) {
            return Some(path);
        }
    }
    None
}

/// The modification time, in seconds, of the file a file manager's thumbnail
/// was made from. A video replaced under the same name has another.
fn pictured_time(thumbnail: &Path) -> Option<u64> {
    Pixbuf::from_file(thumbnail)
        .ok()?
        .option("tEXt::Thumb::MTime")?
        .parse()
        .ok()
}

fn duration_probe_spec(video_path: &str) -> BigSubprocessSpec {
    BigSubprocessSpec::builder()
        .program("ffprobe")
        .args(input_protocols(video_path))
        .args([
            "-v",
            "quiet",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
            // A file name starting with `-` must not read as a flag.
            "--",
        ])
        .arg(big_media_engines::url::media_path(video_path).as_os_str())
        .build()
}

/// One frame of `video_path` at `seek_secs`, no smaller than a card, into `output`.
fn card_frame_spec(video_path: &str, seek_secs: f64, output: &Path) -> BigSubprocessSpec {
    let second = format!("{seek_secs:.2}");
    // A photo has no place to seek to.
    let seek: &[&str] = if seek_secs > 0.0 {
        &["-ss", &second]
    } else {
        &[]
    };
    BigSubprocessSpec::builder()
        .program("ffmpeg")
        .args(seek)
        .args(input_protocols(video_path))
        .arg("-i")
        .arg(big_media_engines::url::media_path(video_path).as_os_str())
        .args([
            "-frames:v",
            "1",
            "-update",
            "1",
            "-vf",
            // Square pixels for anamorphic sources.
            "scale=240:136:force_original_aspect_ratio=increase:force_divisible_by=2:reset_sar=1",
            "-y",
            "--",
        ])
        .arg(output)
        .stdout(BigSubprocessOutputMode::Null)
        .stderr(BigSubprocessOutputMode::Null)
        .build()
}

/// Renders one frame of `video_path` at `seek_secs`, whole and covering a 240x136
/// card, into `target` through [`publish_converted`]. Blocking; returns whether
/// `target` was written. A network stream is never opened: an IPTV panel counts
/// each card against the account.
pub fn render_card_frame(video_path: &str, seek_secs: f64, target: &Path) -> bool {
    if big_media_engines::url::is_stream_uri(video_path) {
        return false;
    }
    publish_converted(target, |partial| {
        card_frame_spec(video_path, seek_secs, partial)
    })
}

/// Runs the converter built for a staging file beside `target`, whose extension
/// it keeps, and renames that file over `target` only after a clean exit with a
/// non-empty file, so a killed or failed run never leaves a file that an
/// `exists()` cache check would serve. Blocking; returns whether `target` was written.
pub fn publish_converted(
    target: &Path,
    converter: impl FnOnce(&Path) -> BigSubprocessSpec,
) -> bool {
    let (Some(directory), Some(extension)) = (target.parent(), target.extension()) else {
        return false;
    };
    big_media_data::staging::remove_stale_staging(directory);
    let mut partial_name = OsString::from(format!(
        "{}{}.",
        big_media_data::staging::staging_prefix(),
        PARTIAL_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    partial_name.push(extension);
    let partial = directory.join(partial_name);
    let rendered = converter(&partial)
        .run()
        .is_ok_and(|output| output.status.success());
    publish_frame(rendered, &partial, target)
}

fn publish_frame(rendered: bool, partial: &Path, target: &Path) -> bool {
    let whole = rendered && partial.metadata().is_ok_and(|m| m.len() > 0);
    if whole && big_os_kit::file_io::rename(partial, target).is_ok() {
        return true;
    }
    let _ = std::fs::remove_file(partial);
    false
}

/// 30 % into the video; a duration known or read natively saves an ffprobe.
fn seek_position(video_path: &str) -> f64 {
    let is_photo = extension(video_path)
        .is_some_and(|extension| IMAGE_EXTENSIONS.contains(&extension.as_str()));
    if is_photo {
        return 0.0;
    }
    let cached = meta_cache()
        .lock()
        .ok()
        .and_then(|c| c.get(video_path).and_then(|e| e.meta.duration_secs));
    let read = || super::native_duration::fast_read_duration(video_path);
    let duration = cached.or_else(read).or_else(|| {
        let output = duration_probe_spec(video_path).run().ok()?;
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse::<f64>()
            .ok()
    });
    duration.map_or(10.0, |dur| dur * 0.3)
}

/// Synchronous; semaphore-gated to cap concurrent ffmpeg children. `None`
/// without a private cache directory, and for a network stream, which
/// [`render_card_frame`] does not open.
fn get_or_generate_thumbnail(video_path: &str, hash: &str) -> Option<PathBuf> {
    /// Videos ffmpeg could not picture, not tried again while unchanged.
    static REFUSED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let refused = || REFUSED.lock().unwrap_or_else(PoisonError::into_inner);

    if big_media_engines::url::is_stream_uri(video_path) {
        return None;
    }
    let cache_root = big_os_kit::settings::cache_home_checked()?;
    let cache = thumbnail_cache_dir(&cache_root)?;
    let thumb_path = cache.join(format!("{hash}.png"));

    if disk_cache::mark_used(&thumb_path) {
        return Some(thumb_path);
    }

    if let Some(fd_thumb) = find_freedesktop_thumbnail(&cache_root, video_path) {
        return Some(fd_thumb);
    }

    if refused().contains(hash) {
        return None;
    }
    disk_cache::trim_once(&cache, MAX_CACHE_BYTES);
    acquire_slot(&ACTIVE_THUMBS, MAX_THUMBS);
    let position = seek_position(video_path);
    // A video that does not tell how long it is may be over before.
    let published = render_card_frame(video_path, position, &thumb_path)
        || (position > 0.0 && render_card_frame(video_path, 0.0, &thumb_path));
    release_slot(&ACTIVE_THUMBS);
    if !published {
        log::debug!("no thumbnail: ffmpeg made no picture of the video");
        refused().insert(hash.to_owned());
    }
    published.then_some(thumb_path)
}

const MAX_TEXTURE_CACHE: usize = 96;

/// Longest edge a thumbnail is decoded to: the cards draw it 240 px wide, a
/// vertical one twice as high, and a file-manager `xx-large` thumbnail decoded
/// whole is 1024 px, ~2.4 MiB a card.
const THUMB_DECODE_EDGE: i32 = 480;

/// The thumbnail of `video_path` as a texture, made and decoded off the main
/// loop; `None` when the video has none and ffmpeg cannot make one.
pub async fn load_texture(video_path: String) -> Option<gtk::gdk::Texture> {
    let (key, image) = gtk::gio::spawn_blocking(move || load_thumbnail(&video_path))
        .await
        .ok()
        .flatten()?;
    thumbnail_texture(key, image)
}

/// Worker side: the thumbnail of `video_path`, decoded no larger than the cards
/// show it, and its [`thumb_hash`].
fn load_thumbnail(video_path: &str) -> Option<(String, BigRgbaImage)> {
    let hash = thumb_hash(video_path);
    let thumb = get_or_generate_thumbnail(video_path, &hash)?;
    let (_, width, height) = Pixbuf::file_info(&thumb)?;
    let pixbuf = if width.max(height) > THUMB_DECODE_EDGE {
        Pixbuf::from_file_at_scale(&thumb, THUMB_DECODE_EDGE, THUMB_DECODE_EDGE, true)
    } else {
        Pixbuf::from_file(&thumb)
    };
    let pixbuf = pixbuf.ok()?;
    let image = pixbuf_to_rgba(&pixbuf)?;
    Some((hash, image))
}

thread_local! {
    /// Main-thread cache of decoded thumbnail textures, keyed by
    /// [`thumb_hash`], so an edit or a rename leaves the old one behind. The playlist grid and queue views
    /// rebuild on every file-open and re-bind the same handful of videos. Every
    /// distinct `GdkTexture` costs a GSK GL-texture upload the renderer never
    /// reclaims, so one canonical texture per thumb lets the renderer reuse its
    /// cached GL texture and keeps memory flat across file-opens.
    static TEXTURE_CACHE: std::cell::RefCell<(
        std::collections::HashMap<String, gtk::gdk::Texture>,
        std::collections::VecDeque<String>,
    )> = std::cell::RefCell::new((
        std::collections::HashMap::new(),
        std::collections::VecDeque::new(),
    ));
}

/// Main-loop side of [`load_thumbnail`]: the one cached texture for
/// `key`, built from `image` only on a miss. Every card showing the same
/// thumb then feeds the renderer one identical `GdkTexture` (one GL upload, not
/// one per bind). Bounded LRU so a long browse session cannot grow it without
/// limit.
fn thumbnail_texture(key: String, image: BigRgbaImage) -> Option<gtk::gdk::Texture> {
    TEXTURE_CACHE.with(|cell| {
        let (map, order) = &mut *cell.borrow_mut();
        if let Some(existing) = map.get(&key) {
            return Some(existing.clone());
        }
        let texture = rgba_to_texture(&image)?;
        map.insert(key.clone(), texture.clone());
        order.push_back(key);
        while order.len() > MAX_TEXTURE_CACHE {
            if let Some(evicted) = order.pop_front() {
                map.remove(&evicted);
            }
        }
        Some(texture)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_videos_open_only_files() {
        for (input, opened) in [
            ("/videos/concat:a|b.mp4", "/videos/concat:a|b.mp4"),
            ("file:///videos/B%E4.mp4", "/videos/B\u{fffd}.mp4"),
        ] {
            for spec in [
                duration_probe_spec(input),
                card_frame_spec(input, 1.0, Path::new("/cache/.x.png")),
            ] {
                let argv = spec.try_resolved().unwrap().argv;
                let whitelist_at = argv
                    .windows(2)
                    .position(|pair| pair == ["-protocol_whitelist", "file,pipe"])
                    .unwrap_or(usize::MAX);
                let input_at = argv.iter().position(|arg| arg == opened).unwrap();
                assert!(whitelist_at < input_at, "{argv:?}");
            }
        }
    }

    /// A run that failed or timed out may have written part of the image; only
    /// a clean exit with bytes publishes it.
    #[test]
    fn frame_published_only_when_whole() {
        let dir = tempfile::tempdir().unwrap();
        let (partial, frame) = (dir.path().join("partial.jpg"), dir.path().join("0.jpg"));
        std::fs::write(&partial, b"truncated").unwrap();
        assert!(!publish_frame(false, &partial, &frame));
        assert!(!frame.exists() && !partial.exists());
        std::fs::write(&partial, b"").unwrap();
        assert!(!publish_frame(true, &partial, &frame));
        assert!(!frame.exists() && !partial.exists());
        std::fs::write(&partial, b"whole").unwrap();
        assert!(publish_frame(true, &partial, &frame));
        assert_eq!(std::fs::read(&frame).unwrap(), b"whole");
    }

    /// Cards crop what is outside them, so no bars are drawn beside a picture.
    #[test]
    fn vertical_video_covers_its_card() {
        let dir = tempfile::tempdir().unwrap();
        let (video, frame) = (dir.path().join("v.mkv"), dir.path().join("0.png"));
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .args(["color=red:size=90x160:duration=1", "-c:v", "ffv1"])
            .arg(&video)
            .status();
        assert!(made.unwrap().success());
        assert!(render_card_frame(video.to_str().unwrap(), 0.0, &frame));
        let frame = pixbuf_to_rgba(&Pixbuf::from_file(&frame).unwrap()).unwrap();
        assert_eq!((frame.width, frame.height), (240, 426));
        assert!(
            frame
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[0] > 200)
        );
    }

    /// The converters stand in for an ffmpeg run that writes part of its output
    /// and fails, and for one that exits cleanly without writing.
    #[test]
    fn failed_or_empty_conversion_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("wallpaper.png");
        for script in ["printf part > \"$1\"; exit 1", ": > \"$1\""] {
            assert!(!publish_converted(&target, |partial| {
                BigSubprocessSpec::builder()
                    .program("sh")
                    .args(["-c", script, "sh"])
                    .arg(partial)
                    .build()
            }));
            assert_eq!(
                std::fs::read_dir(dir.path()).unwrap().count(),
                0,
                "{script}"
            );
        }
    }

    #[test]
    fn cards_never_open_streams() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/live/1.ts", listener.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        assert!(crate::media::playlist::probe_metadata_cached(&url).is_none());
        assert!(get_or_generate_thumbnail(&url, &thumb_hash(&url)).is_none());
        assert!(!render_card_frame(&url, 1.0, &dir.path().join("0.jpg")));
        let connection = listener.accept().map(|_| ()).map_err(|error| error.kind());
        assert_eq!(connection, Err(std::io::ErrorKind::WouldBlock));
    }

    #[test]
    fn thumb_hash_is_stable() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("video.mp4");
        std::fs::write(&file, b"data").unwrap();
        let file = file.to_str().unwrap();
        assert_eq!(thumb_hash(file), thumb_hash(file));
        assert_eq!(thumb_hash(file).len(), 16);
    }

    #[test]
    fn thumb_hash_differs_by_path() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("a.mp4");
        let second = dir.path().join("b.mp4");
        std::fs::write(&first, b"data").unwrap();
        std::fs::write(&second, b"data").unwrap();
        assert_ne!(
            thumb_hash(first.to_str().unwrap()),
            thumb_hash(second.to_str().unwrap())
        );
    }

    #[test]
    fn freedesktop_thumbnail_pictures_this_file() {
        let cache = tempfile::tempdir().unwrap();
        let videos = tempfile::tempdir().unwrap();
        let video = videos.path().join("My Film ç.mkv");
        std::fs::write(&video, b"video").unwrap();
        let uri = format!("file://{}/My%20Film%20%C3%A7.mkv", videos.path().display());
        let checksum = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &uri).unwrap();
        let large = cache.path().join("thumbnails/large");
        std::fs::create_dir_all(&large).unwrap();
        let thumbnail = large.join(format!("{checksum}.png"));
        let modified = big_os_kit::file_io::modified_secs(&video).unwrap();
        let picture =
            gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, false, 8, 1, 1).unwrap();
        for (pictured, found) in [(modified, true), (modified - 60, false)] {
            picture
                .savev(
                    &thumbnail,
                    "png",
                    &[("tEXt::Thumb::MTime", pictured.to_string().as_str())],
                )
                .unwrap();
            assert_eq!(
                find_freedesktop_thumbnail(cache.path(), video.to_str().unwrap()),
                found.then(|| thumbnail.clone())
            );
        }
    }

    #[test]
    fn freedesktop_thumbnail_needs_absolute_path() {
        let cache = tempfile::tempdir().unwrap();
        assert!(find_freedesktop_thumbnail(cache.path(), "relative/path.mp4").is_none());
    }
}
