//! Pictures of files, videos and photos alike.

use std::path::PathBuf;

use big_media_convert::{Cancel, VideoSource};
use big_media_engines::url::path_text;
use big_media_runtime::media::thumbnail::load_texture;
use gtk::{gdk, gio, glib};

/// The longer side of a thumbnail, in pixels.
const LONGEST: u16 = 256;

/// A picture of `source` whose longer side has at most `longest` pixels.
///
/// # Errors
/// Why there is none.
pub fn still_of(
    source: &VideoSource,
    longest: u16,
    cancel: &Cancel,
) -> Result<gdk::Texture, String> {
    let still = source.still(longest, cancel);
    let still = still.map_err(|error| error.to_string())?;
    let bytes = glib::Bytes::from_owned(still);
    gdk::Texture::from_bytes(&bytes).map_err(|error| error.to_string())
}

/// The thumbnail of the file at `path`, kept on the disk where that can be.
pub async fn thumbnail(path: PathBuf) -> Option<gdk::Texture> {
    let kept = load_texture(path_text(&path).into_owned()).await;
    if kept.is_some() {
        return kept;
    }
    // Phones store photos in tiles, which only a source puts together.
    let read = move || {
        let cancel = Cancel::default();
        let source = VideoSource::open(&path, &cancel).ok()?;
        still_of(&source, LONGEST, &cancel).ok()
    };
    gio::spawn_blocking(read).await.ok().flatten()
}
