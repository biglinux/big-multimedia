//! Pictures of files, videos and photos alike.

use std::path::PathBuf;

use big_media_convert::{Cancel, Cut, VideoSource};
use big_media_engines::url::path_text;
use big_media_runtime::media::thumbnail::load_texture;
use gtk::{gdk, gio, glib};

use crate::edits::Edits;
use crate::one_video::still;

/// The longer side of a thumbnail, in pixels.
pub const LONGEST: u16 = 256;

/// A picture of `source` whose longer side has at most `longest` pixels, from
/// the parts in `kept`, or from anywhere where it is empty.
///
/// # Errors
/// Why there is none.
pub fn still_of(
    source: &VideoSource,
    longest: u16,
    kept: &[Cut],
    cancel: &Cancel,
) -> Result<gdk::Texture, String> {
    let still = source.still(longest, kept, cancel);
    let still = still.map_err(|error| error.to_string())?;
    let bytes = glib::Bytes::from_owned(still);
    gdk::Texture::from_bytes(&bytes).map_err(|error| error.to_string())
}

/// A picture of the file at `path` as `edits` leave it, whose longer side had
/// at most `longest` pixels before.
pub async fn edited_still(path: PathBuf, edits: &Edits, longest: u16) -> Option<gdk::Paintable> {
    let cuts = edits.cuts.clone();
    let read = move || {
        let cancel = Cancel::default();
        let source = VideoSource::open(&path, &cancel).ok()?;
        let texture = still_of(&source, longest, &cuts, &cancel).ok()?;
        Some((texture, source.size()))
    };
    let (texture, size) = gio::spawn_blocking(read).await.ok().flatten()?;
    still(&texture, size, edits.crop, (edits.turn, edits.is_mirrored))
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
        still_of(&source, LONGEST, &[], &cancel).ok()
    };
    gio::spawn_blocking(read).await.ok().flatten()
}
