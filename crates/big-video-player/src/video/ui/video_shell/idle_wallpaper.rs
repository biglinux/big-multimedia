//! Static idle background sourced from the desktop wallpaper.
//!
//! The desktop's active wallpaper is detected, blurred + darkened with ffmpeg, and
//! cached under `~/.cache/big-video-player/`; the cached image is then shown as
//! a STATIC background behind the welcome screen when no video plays. The base
//! `.idle-bg` gradient in `style.css` is the fallback when no wallpaper resolves
//! (no desktop integration, or ffmpeg missing).
//!
//! Detection + blur run off the GTK main loop; the result is applied on the
//! main thread.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use big_media_runtime::media_probe::LOCAL_INPUT_PROTOCOLS;
use big_os_kit::subprocess::{BigSubprocessOutputMode, BigSubprocessSpec};
use big_relm4_components::task::spawn_blocking_result;

use super::osd::IdleBackground;
use crate::media::thumbnail::publish_converted;

/// Image extensions accepted as wallpapers.
const IMAGE_EXTS: &[&str] = big_media_components::media::files::IMAGE_EXTENSIONS;

/// System wallpaper pool BigShell scans (mirrors `big_shell_core::paths`).
const SYSTEM_WALLPAPER_DIR: &str = "/usr/share/wallpapers";
/// BigShell's `WALLPAPER_SCAN_DEPTH`.
const WALLPAPER_SCAN_DEPTH: usize = 4;

/// Kick off desktop-wallpaper detection + blur on a worker thread, then apply
/// the cached blurred image as the idle background once it is ready. No-op on
/// any failure: the static gradient fallback stays in place.
pub(super) fn spawn_apply(idle_bg: Rc<IdleBackground>) {
    // Weak: the ffmpeg blur can outlive a quick open→close, and a strong
    // reference would pin the shell's `video_bg` box and `gl_area` until it ends.
    let idle_bg = Rc::downgrade(&idle_bg);
    spawn_blocking_result(resolve_blurred_wallpaper, move |path| {
        let (Some(path), Some(idle_bg)) = (path, idle_bg.upgrade()) else {
            return;
        };
        idle_bg.set_blurred_wallpaper(&path);
    });
}

/// Detect the active wallpaper and return the path to its blurred, cached copy.
fn resolve_blurred_wallpaper() -> Option<PathBuf> {
    let source = detect_wallpaper()?;
    ensure_blurred(&source)
}

/// The desktops whose wallpaper the idle background can show.
#[derive(Debug, PartialEq)]
enum Desktop {
    BigShell,
    Plasma,
    Gnome,
    Other,
}

/// The desktop `desktops`, a value of `XDG_CURRENT_DESKTOP`, names. One machine
/// keeps the settings of every desktop it ran, so the session decides whose
/// wallpaper is on screen, not which settings file exists.
fn running_desktop(desktops: &str) -> Desktop {
    let named = |desktop: &str| desktops.split(':').any(|name| name == desktop);
    if big_os_kit::compositor_session::names_big_compositor(desktops) {
        Desktop::BigShell
    } else if named("KDE") {
        Desktop::Plasma
    } else if named("GNOME") {
        Desktop::Gnome
    } else {
        Desktop::Other
    }
}

/// The running desktop's wallpaper; on another desktop, Plasma's or GNOME's
/// if either is set.
fn detect_wallpaper() -> Option<PathBuf> {
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    match running_desktop(&desktops) {
        Desktop::BigShell => detect_bigshell_wallpaper(),
        Desktop::Plasma => detect_plasma_wallpaper(),
        Desktop::Gnome => detect_gnome_wallpaper(),
        Desktop::Other => detect_plasma_wallpaper().or_else(detect_gnome_wallpaper),
    }
}

/// BigShell's own wallpaper, mirroring `big_shell_core::config::resolve_wallpaper`
/// so the idle background matches what the desktop draws: the chosen
/// `image_path` when it exists, else BigShell's system-wallpaper default.
/// `None` when the desktop draws no picture (a color or a gradient backdrop).
/// The wallpaper is under `/settings/shell_config/wallpaper` of
/// `~/.config/big-shell/settings.json`; an older BigShell kept it at
/// `/wallpaper` of `shell.json`, read when `settings.json` is absent.
fn detect_bigshell_wallpaper() -> Option<PathBuf> {
    bigshell_wallpaper_in(&big_os_kit::settings::config_home_checked()?.join("big-shell"))
}

/// [`detect_bigshell_wallpaper`] over BigShell's configuration folder `dir`.
fn bigshell_wallpaper_in(dir: &Path) -> Option<PathBuf> {
    let (file, pointer) = if dir.join("settings.json").is_file() {
        ("settings.json", "/settings/shell_config/wallpaper")
    } else {
        ("shell.json", "/wallpaper")
    };
    let wallpaper = std::fs::read_to_string(dir.join(file))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.pointer(pointer).cloned());
    let field = |name: &str| {
        wallpaper
            .as_ref()
            .and_then(|wallpaper| wallpaper.get(name))
            .and_then(serde_json::Value::as_str)
    };
    if matches!(field("backdrop"), Some("color" | "colour" | "gradient")) {
        return None;
    }
    if let Some(path) = field("image_path").map(PathBuf::from)
        && path.is_file()
    {
        return Some(path);
    }
    default_bigshell_wallpaper()
}

/// BigShell's system-wallpaper default: the "biglinux"-named image under
/// `/usr/share/wallpapers` if present, else the first sorted image. Mirrors
/// `big_shell_core::config::default_system_wallpaper`.
fn default_bigshell_wallpaper() -> Option<PathBuf> {
    let mut images = Vec::new();
    collect_images_recursive(
        Path::new(SYSTEM_WALLPAPER_DIR),
        WALLPAPER_SCAN_DEPTH,
        &mut images,
    );
    images.sort();
    images
        .iter()
        .find(|path| {
            path.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| name.to_ascii_lowercase().contains("biglinux"))
        })
        .cloned()
        .or_else(|| images.into_iter().next())
}

/// Collect image files under `dir` up to `depth` levels (depth 0 = stop), by
/// extension. Mirrors BigShell's recursive wallpaper scan.
fn collect_images_recursive(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.filter_map(Result::ok).map(|entry| entry.path()) {
        if path.is_dir() {
            collect_images_recursive(&path, depth - 1, out);
        } else if is_image_path(&path) {
            out.push(path);
        }
    }
}

/// Parse the active Plasma wallpaper from `plasma-org.kde.plasma.desktop-appletsrc`
/// (KConfig INI): the first `Image=` under a `[…][Wallpaper][org.kde.image][General]`
/// group that resolves to an existing image file.
fn detect_plasma_wallpaper() -> Option<PathBuf> {
    let config = big_os_kit::settings::config_home_checked()?
        .join("plasma-org.kde.plasma.desktop-appletsrc");
    let text = std::fs::read_to_string(&config).ok()?;

    let mut in_wallpaper_image = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            // KConfig group header: `[A][B][C]`. The image wallpaper plugin's
            // settings live under a header containing both these segments.
            in_wallpaper_image =
                line.contains("[Wallpaper][org.kde.image]") && line.ends_with("[General]");
            continue;
        }
        if in_wallpaper_image
            && let Some(value) = line.strip_prefix("Image=")
            && let Some(image) = resolve_plasma_image(value.trim())
        {
            return Some(image);
        }
    }
    None
}

/// Resolve a Plasma `Image=` value to a concrete file. The value may be a direct
/// `file://` URI / path, or a KPackage wallpaper directory whose actual images
/// live under `contents/images/`.
fn resolve_plasma_image(value: &str) -> Option<PathBuf> {
    let path = big_media_engines::url::local_path(value)?;
    if path.is_file() {
        return Some(path);
    }
    if path.is_dir() {
        for sub in ["contents/images_dark", "contents/images"] {
            if let Some(image) = largest_image_in(&path.join(sub)) {
                return Some(image);
            }
        }
    }
    None
}

/// Query the GNOME wallpaper via `gsettings`. `None` if gsettings is missing or
/// the value does not resolve to an existing file.
fn detect_gnome_wallpaper() -> Option<PathBuf> {
    let output = BigSubprocessSpec::builder()
        .program("gsettings")
        .args(["get", "org.gnome.desktop.background", "picture-uri"])
        .stderr(BigSubprocessOutputMode::Null)
        .build()
        .run()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = output.stdout_lossy();
    let path = big_media_engines::url::local_path(value.trim().trim_matches(['\'', '"']))?;
    path.is_file().then_some(path)
}

/// Largest image file (by byte size) directly under `dir`, if any. Picks the
/// highest-resolution variant of a KPackage wallpaper.
fn largest_image_in(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_image_path(path))
        .max_by_key(|path| std::fs::metadata(path).map_or(0, |m| m.len()))
}

/// True when `path`'s extension is a known image type (case-insensitive).
fn is_image_path(path: &Path) -> bool {
    big_media_components::media::files::extension(path)
        .is_some_and(|ext| IMAGE_EXTS.contains(&ext.as_str()))
}

/// Return the cached blurred copy of `source`, blurring it with ffmpeg on a
/// cache miss. The cache key folds in the source path and mtime so a changed
/// wallpaper (re)blurs. `None` if ffmpeg is unavailable or fails.
fn ensure_blurred(source: &Path) -> Option<PathBuf> {
    let cache_dir =
        big_os_kit::settings::cache_home_checked()?.join(crate::config::video::CONFIG_DIR);
    std::fs::create_dir_all(&cache_dir).ok()?;

    let mtime = big_os_kit::file_io::modified_secs(source).unwrap_or(0);
    let key = big_os_kit::stable_hash::hash(&[
        source.as_os_str().as_encoded_bytes(),
        &mtime.to_le_bytes(),
    ]);
    // A prefix apart from the older `wallpaper-blur-`, `wallpaper-colours-`,
    // `wallpaper-colors-` and `wallpaper-soft-` files, which are swept below.
    // PNG: JPEG's 8x8 blocks show once the window stretches the picture.
    let name = format!("wallpaper-soft2-{key:016x}.png");
    if let Ok(entries) = std::fs::read_dir(&cache_dir) {
        for entry in entries.flatten() {
            let old = entry.file_name();
            let old = old.to_string_lossy();
            if old.starts_with("wallpaper-blur-")
                || old.starts_with("wallpaper-colours-")
                || old.starts_with("wallpaper-colors-")
                || old.starts_with("wallpaper-soft-")
                || (old.starts_with("wallpaper-soft2-") && *old != name)
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let cache = cache_dir.join(name);

    if std::fs::metadata(&cache).is_ok_and(|m| m.len() > 0) {
        return Some(cache);
    }
    blur_to(source, &cache)
}

/// The frame of `video` at `seconds`, softly blurred: what stands for the
/// video while only a TV shows it. The previous one is removed, as there is
/// one TV session at a time. `None` if ffmpeg is unavailable or fails.
pub(super) fn tv_backdrop(video: &str, seconds: f64) -> Option<PathBuf> {
    // Reaches ffmpeg as an argument: only an absolute path cannot read as an
    // option or a protocol prefix.
    let video_path = big_media_engines::url::media_path(video);
    if !video_path.is_absolute() {
        return None;
    }
    let cache_dir =
        big_os_kit::settings::cache_home_checked()?.join(crate::config::video::CONFIG_DIR);
    std::fs::create_dir_all(&cache_dir).ok()?;
    let key = big_os_kit::stable_hash::hash(&[video.as_bytes()]);
    let name = format!("tv-backdrop-{key:016x}.jpg");
    if let Ok(entries) = std::fs::read_dir(&cache_dir) {
        for entry in entries.flatten() {
            let old = entry.file_name();
            if old.to_string_lossy().starts_with("tv-backdrop-") && old != name.as_str() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    let dest = cache_dir.join(name);
    publish_converted(&dest, |partial| {
        backdrop_spec(&video_path, seconds, partial)
    })
    .then_some(dest)
}

fn backdrop_spec(video: &Path, seconds: f64, dest: &Path) -> BigSubprocessSpec {
    BigSubprocessSpec::builder()
        .program("ffmpeg")
        .arg("-y")
        .arg("-ss")
        .arg(format!("{:.1}", seconds.max(0.0)))
        .args(LOCAL_INPUT_PROTOCOLS)
        .arg("-i")
        .arg(video)
        .args([
            "-vf",
            "scale=960:-2:flags=bilinear,gblur=sigma=8,eq=saturation=0.85",
            "-frames:v",
            "1",
        ])
        .arg(dest)
        .stdout(BigSubprocessOutputMode::Null)
        .stderr(BigSubprocessOutputMode::Null)
        .build()
}

/// Blur + darken `source` into `dest`. Tries ffmpeg directly; if that fails
/// because ffmpeg lacks the decoder (always for SVG; often for HEIC/AVIF, and
/// BigShell's default wallpapers are HEIC), rasterizes to PNG first (rsvg for
/// SVG, ImageMagick otherwise) then blurs the raster.
fn blur_to(source: &Path, dest: &Path) -> Option<PathBuf> {
    // The path comes from the desktop config and reaches ffmpeg/ImageMagick as
    // an argument: only an absolute path can't read as an option (`-…`) or a
    // protocol/coder prefix (`xyz:…`).
    if !source.is_absolute() {
        return None;
    }
    if run_blur(source, dest) {
        return Some(dest.to_path_buf());
    }
    let raster = dest.with_extension("src.png");
    let rasterized =
        (is_svg(source) && rasterize_svg(source, &raster)) || rasterize_magick(source, &raster);
    let ok = rasterized && run_blur(&raster, dest);
    let _ = std::fs::remove_file(&raster);
    ok.then(|| dest.to_path_buf())
}

/// Rasterize `source` (HEIC/AVIF/anything ImageMagick decodes) to PNG `dest` via
/// ImageMagick: `magick` (IM7) or `convert` (IM6). `true` on a non-empty result.
fn rasterize_magick(source: &Path, dest: &Path) -> bool {
    ["magick", "convert"].into_iter().any(|binary| {
        produced(
            BigSubprocessSpec::builder()
                .program(binary)
                .arg(source)
                .args(["-resize", "1920x"])
                .arg(dest)
                .stdout(BigSubprocessOutputMode::Null)
                .stderr(BigSubprocessOutputMode::Null)
                .build(),
            dest,
        )
    })
}

/// Run the ffmpeg blur on `source` → `dest`; `true` once a non-empty result is
/// published. Argv array, no shell.
fn run_blur(source: &Path, dest: &Path) -> bool {
    publish_converted(dest, |partial| blur_spec(source, partial))
}

fn blur_spec(source: &Path, dest: &Path) -> BigSubprocessSpec {
    BigSubprocessSpec::builder()
        .program("ffmpeg")
        .arg("-y")
        .args(LOCAL_INPUT_PROTOCOLS)
        .arg("-i")
        .arg(source)
        .args([
            "-vf",
            // The wallpaper out of focus, its shapes still there. Small, as a
            // blurred picture loses nothing when the background stretches it
            // to the window: about 0.9 MB once decoded, against 8 MB for a
            // sharp 1080p one. Light tones are pressed down above a knee, so
            // white text reads over a light wallpaper (about 5:1 over white)
            // while a dark one keeps its tones.
            "scale=640:360:force_original_aspect_ratio=increase:flags=area,crop=640:360,gblur=sigma=12,\
             format=yuv444p,lutyuv=y='if(gt(val,72),72+(val-72)*0.22,val)',eq=saturation=0.95,format=rgb24",
            "-frames:v",
            "1",
        ])
        .arg(dest)
        .stdout(BigSubprocessOutputMode::Null)
        .stderr(BigSubprocessOutputMode::Null)
        .build()
}

/// Rasterize an SVG `source` to PNG `dest` via `rsvg-convert`; `true` on success.
fn rasterize_svg(source: &Path, dest: &Path) -> bool {
    produced(
        BigSubprocessSpec::builder()
            .program("rsvg-convert")
            .args(["-w", "1920", "-o"])
            .arg(dest)
            .arg(source)
            .stdout(BigSubprocessOutputMode::Null)
            .stderr(BigSubprocessOutputMode::Null)
            .build(),
        dest,
    )
}

/// Run a converter; `true` when it succeeded and wrote a non-empty `dest`.
fn produced(converter: BigSubprocessSpec, dest: &Path) -> bool {
    converter.run().is_ok_and(|output| output.status.success())
        && std::fs::metadata(dest).is_ok_and(|m| m.len() > 0)
}

/// True when `path` has an `.svg` extension (case-insensitive).
fn is_svg(path: &Path) -> bool {
    big_media_components::media::files::extension(path).is_some_and(|ext| ext == "svg")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Guards: regression: the wallpaper chosen in BigShell's settings.json
    /// was ignored for shell.json's, so the idle background showed BigShell's
    /// default picture whatever the desktop drew.
    #[test]
    fn bigshell_wallpaper_from_its_settings() {
        let dir = tempfile::tempdir().expect("config folder");
        let chosen = dir.path().join("chosen.jpg");
        std::fs::write(&chosen, b"").expect("write a picture");
        let settings = |backdrop: &str| {
            serde_json::json!({ "settings": { "shell_config": { "wallpaper": {
                "image_path": chosen, "backdrop": backdrop,
            }}}})
            .to_string()
        };
        let legacy = dir.path().join("legacy.jpg");
        std::fs::write(&legacy, b"").expect("write a picture");
        let shell = serde_json::json!({ "wallpaper": { "image_path": legacy } }).to_string();
        std::fs::write(dir.path().join("shell.json"), shell).expect("write shell.json");
        assert_eq!(bigshell_wallpaper_in(dir.path()), Some(legacy));
        std::fs::write(dir.path().join("settings.json"), settings("picture"))
            .expect("write settings.json");
        assert_eq!(bigshell_wallpaper_in(dir.path()), Some(chosen.clone()));
        for backdrop in ["color", "gradient"] {
            std::fs::write(dir.path().join("settings.json"), settings(backdrop))
                .expect("write settings.json");
            assert_eq!(bigshell_wallpaper_in(dir.path()), None, "{backdrop}");
        }
    }

    #[test]
    fn backdrop_inputs_open_only_files() {
        let input = "/videos/concat:a|b.mp4";
        let dest = Path::new("/cache/out.jpg");
        for spec in [
            backdrop_spec(Path::new(input), 1.0, dest),
            blur_spec(Path::new(input), dest),
        ] {
            let argv = spec.try_resolved().unwrap().argv;
            let input_at = argv.iter().position(|arg| arg == input).unwrap();
            assert_eq!(
                argv[input_at - 3..input_at],
                ["-protocol_whitelist", "file,pipe", "-i"],
                "{argv:?}"
            );
        }
    }

    /// Values as the sessions set them: big-compositor's session file, Plasma's,
    /// Ubuntu's GNOME and Cinnamon's.
    #[test]
    fn session_picks_wallpaper_desktop() {
        for (desktops, desktop) in [
            ("big-compositor:big", Desktop::BigShell),
            ("KDE", Desktop::Plasma),
            ("ubuntu:GNOME", Desktop::Gnome),
            ("X-Cinnamon", Desktop::Other),
            ("", Desktop::Other),
        ] {
            assert_eq!(running_desktop(desktops), desktop, "{desktops:?}");
        }
    }

    #[test]
    fn image_extensions_ignore_case() {
        assert!(is_image_path(Path::new("/x/a.JPG")));
        assert!(is_image_path(Path::new("/x/b.png")));
        assert!(!is_image_path(Path::new("/x/c.txt")));
        assert!(!is_image_path(Path::new("/x/noext")));
    }
}
