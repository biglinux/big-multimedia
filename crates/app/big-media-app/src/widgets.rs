// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! File drag-and-drop helpers for app widgets.

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use relm4::gtk;
use std::path::PathBuf;

/// Parse a `text/uri-list` payload into one entry per line.
///
/// Strips blank lines and `#`-prefixed comments per RFC 2483. `max_items`
/// caps the resulting vector; `None` means unbounded. Callers typically
/// feed the result into [`drop_paths_from_text`] to resolve `file://` URIs.
fn parse_uri_list(text: &str, max_items: Option<usize>) -> Vec<String> {
    let limit = max_items.unwrap_or(usize::MAX);
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .take(limit)
        .map(ToOwned::to_owned)
        .collect()
}

/// Resolve a `text/uri-list` drop payload to local filesystem paths.
///
/// Each entry is parsed by [`parse_uri_list`] and kept when
/// [`big_media_engines::url::local_path`] reads it as a path on this computer.
fn drop_paths_from_text(text: &str, max_items: Option<usize>) -> Vec<PathBuf> {
    parse_uri_list(text, max_items)
        .into_iter()
        .filter_map(|entry| big_media_engines::url::local_path(&entry))
        .collect()
}

/// Extract dropped paths from a `gtk::DropTarget` signal value.
///
/// Recognizes [`gio::File`], [`gdk::FileList`], and plain `String`
/// (treated as a uri-list). Returns an empty vector when the value carries
/// no recognized type.
fn drop_paths_from_value(value: &glib::Value) -> Vec<PathBuf> {
    if let Ok(file) = value.get::<gio::File>() {
        return file.path().into_iter().collect();
    }
    if let Ok(list) = value.get::<gdk::FileList>() {
        return list
            .files()
            .into_iter()
            .filter_map(|file| file.path())
            .collect();
    }
    if let Ok(text) = value.get::<String>() {
        return drop_paths_from_text(&text, None);
    }
    Vec::new()
}

/// Build a [`gtk::DropTarget`] that accepts file/path payloads.
///
/// The returned target reports the supplied [`gdk::DragAction`] and recognizes
/// `gio::File`, `gdk::FileList`, and plain string drops. Pair with
/// [`drop_paths_from_value`] to extract paths from the drop signal.
pub fn path_drop_target(action: gdk::DragAction) -> gtk::DropTarget {
    let drop_target = gtk::DropTarget::builder().actions(action).build();
    drop_target.set_types(&[
        gio::File::static_type(),
        gdk::FileList::static_type(),
        String::static_type(),
    ]);
    drop_target
}

/// The dropped files as text, the form the players open: `None` for a drop
/// with no file, or with a name that is not UTF-8, which a lossy conversion
/// would turn into another file's name.
#[must_use]
pub fn drop_text_paths(value: &glib::Value) -> Option<Vec<String>> {
    let paths = drop_paths_from_value(value);
    if paths.is_empty() {
        return None;
    }
    paths
        .into_iter()
        .map(|path| path.into_os_string().into_string().ok())
        .collect()
}

/// Attach a copy-action drop target to `widget` that forwards the dropped
/// paths as [`drop_text_paths`] reads them, refusing a drop it cannot read.
///
/// The callback returns `true` to accept the drop, `false` to refuse it.
///
/// # Examples
///
/// ```no_run
/// use big_media_app::widgets::add_file_drop_target;
/// use gtk::prelude::*;
///
/// gtk::init().unwrap();
/// let label = gtk::Label::new(Some("Drop files here"));
/// add_file_drop_target(&label, |paths| {
///     println!("got {} paths", paths.len());
///     true
/// });
/// ```
pub fn add_file_drop_target<W, F>(widget: &W, on_paths: F)
where
    W: IsA<gtk::Widget>,
    F: Fn(Vec<String>) -> bool + 'static,
{
    let drop_target = path_drop_target(gdk::DragAction::COPY);
    drop_target.connect_drop(move |_, value, _, _| drop_text_paths(value).is_some_and(&on_paths));
    widget.add_controller(drop_target);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::glib::value::ToValue;

    #[test]
    fn uri_list_parser_ignores_comments_and_limits() {
        assert_eq!(
            parse_uri_list("# comment\nfile:///a\n\nfile:///b\nfile:///c", Some(2)),
            vec!["file:///a".to_string(), "file:///b".to_string()]
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn text_drop_accepts_uris_and_paths() {
        assert_eq!(
            drop_paths_from_text("file:///tmp/a.mp3\n/home/me/b.mp3", None),
            vec![
                std::path::PathBuf::from("/tmp/a.mp3"),
                std::path::PathBuf::from("/home/me/b.mp3")
            ]
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn text_drop_refuses_name_not_utf8() {
        assert_eq!(
            drop_text_paths(&"file:///tmp/a.mp3".to_value()),
            Some(vec!["/tmp/a.mp3".to_string()])
        );
        assert_eq!(
            drop_text_paths(&"file:///tmp/a.mp3\nfile:///tmp/b%FF.mp3".to_value()),
            None
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn drop_paths_from_value_accepts_string_payload() {
        let dropped_value = "/tmp/a.mp3\n/tmp/b.mp3".to_value();

        assert_eq!(
            drop_paths_from_value(&dropped_value),
            vec![
                std::path::PathBuf::from("/tmp/a.mp3"),
                std::path::PathBuf::from("/tmp/b.mp3")
            ]
        );
    }

    #[test]
    #[cfg_attr(miri, ignore)]
    fn value_drop_accepts_gio_file() {
        let file = gio::File::for_path("/tmp/a.mp3");
        let dropped_value = file.to_value();

        assert_eq!(
            drop_paths_from_value(&dropped_value),
            vec![std::path::PathBuf::from("/tmp/a.mp3")]
        );
    }
}
