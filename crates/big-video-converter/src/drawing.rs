//! Pictures drawn here to go over a video, kept on the disk for as long as they
//! are used.

use std::path::PathBuf;

use big_media_data::disk_cache;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib, gsk};

/// The shorter side of a picture, in the unit that what goes over it is laid
/// out in.
pub(crate) const SHORT: f64 = 1000.0;
/// The lines that make a soft edge.
const SOFT_STEPS: u8 = 8;
/// Most bytes of drawn pictures kept from one run to the next.
const MOST_KEPT: u64 = 64 * 1024 * 1024;

/// `node` in a picture of `across` by `down` pixels, `scale` of them to a unit.
pub(crate) fn drawn(
    node: &gsk::RenderNode,
    (across, down): (i32, i32),
    scale: f64,
) -> Option<gdk::Texture> {
    let draw = || -> Result<_, cairo::Error> {
        let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, across, down)?;
        let cairo = cairo::Context::new(&surface)?;
        cairo.scale(scale, scale);
        node.draw(&cairo);
        cairo.status()?;
        drop(cairo);
        surface.flush();
        let row = surface.stride().unsigned_abs() as usize;
        let data = surface
            .take_data()
            .map_err(|_| cairo::Error::SurfaceFinished)?;
        Ok((glib::Bytes::from_owned(data), row))
    };
    let drawn = draw().inspect_err(|error| log::warn!("nothing goes over the picture: {error}"));
    let (data, row) = drawn.ok()?;
    let format = gdk::MemoryFormat::B8g8r8a8Premultiplied;
    Some(gdk::MemoryTexture::new(across, down, format, &data, row).upcast())
}

/// The file with what `draw` makes, which looks as `look` says: drawn where it
/// is not kept from before.
pub(crate) fn kept(look: &[&[u8]], draw: impl FnOnce() -> Option<gdk::Texture>) -> Option<PathBuf> {
    let name = big_os_kit::stable_hash::hash(look);
    let cache = big_os_kit::settings::cache_home();
    let folder = cache.join("big-video-converter").join("drawn");
    let path = folder.join(format!("{name:016x}.png"));
    if !disk_cache::mark_used(&path) {
        disk_cache::trim_once(&folder, MOST_KEPT);
        let bytes = draw()?.save_to_png_bytes();
        let kept = std::fs::create_dir_all(&folder)
            .and_then(|()| big_os_kit::storage::atomic_write(&path, &bytes));
        // The conversion tells the person that the file is missing.
        if let Err(error) = kept {
            log::warn!("what goes over the picture was not written: {error}");
        }
    }
    Some(path)
}

pub(crate) fn rgba([red, green, blue]: [u8; 3]) -> gdk::RGBA {
    let part = |part: u8| f32::from(part) / 255.0;
    gdk::RGBA::new(part(red), part(green), part(blue), 1.0)
}

/// What `color` is told from: white behind a dark one, and black behind others.
pub(crate) fn behind(color: [u8; 3], alpha: f32) -> gdk::RGBA {
    let color = rgba(color);
    let light = 0.2126 * color.red() + 0.7152 * color.green() + 0.0722 * color.blue();
    let part = if light < 0.4 { 1.0 } else { 0.0 };
    gdk::RGBA::new(part, part, part, alpha)
}

/// Draw `path` in the color `behind` that of a line that goes over it, from
/// these widths, fainter the farther from it.
pub(crate) fn soften(
    snapshot: &gtk::Snapshot,
    path: &gsk::Path,
    color: [u8; 3],
    (least, most): (f64, f64),
) {
    for step in 0..SOFT_STEPS {
        let share = f64::from(step) / f64::from(SOFT_STEPS - 1);
        let line = gsk::Stroke::new((most + (least - most) * share) as f32);
        line.set_line_join(gsk::LineJoin::Round);
        line.set_line_cap(gsk::LineCap::Round);
        snapshot.append_stroke(path, &line, &behind(color, 0.15));
    }
}
