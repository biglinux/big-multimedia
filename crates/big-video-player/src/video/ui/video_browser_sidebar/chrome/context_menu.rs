//! The context menu of a file in the list.

use std::rc::Rc;

use big_media_data::i18n::i18n;
use big_media_widgets::feedback::context_popover::BigContextPopover;

use super::super::{BrowserState, Refocus, SidebarMode, VideoBrowserSidebarOutput, fileops};

/// Per-row right-click menu (Play / Remove / Open containing folder). Keyed by
/// `path` (not a row index) so a position shift between bind and click can never
/// target the wrong entry.
pub(crate) fn show_row_context_menu(
    state: &Rc<BrowserState>,
    anchor: &gtk::Widget,
    path: &str,
    x: f64,
    y: f64,
) {
    let menu = BigContextPopover::new(false);
    let on_path = |action: fn(&Rc<BrowserState>, String)| {
        let state = state.clone();
        let path = path.to_string();
        move || action(&state, path.clone())
    };

    menu.append_button(
        i18n("Play"),
        &[],
        on_path(|state, path| {
            let paths = state.active_items();
            let Some(start) = paths.iter().position(|p| *p == path) else {
                return;
            };
            state.current_path.replace(Some(path));
            state.recompute_pos();
            state.update_highlight();
            let _ = state
                .sender
                .output(VideoBrowserSidebarOutput::PlayFromList { paths, start });
        }),
    );

    // Right after the playing one, in either tab: the list is kept.
    menu.append_button(
        i18n("Play Next"),
        &[],
        on_path(|state, path| {
            let _ = state
                .sender
                .output(VideoBrowserSidebarOutput::PlayNext { path, now: false });
        }),
    );

    // Files mode → everyday per-item actions (bulk org lives in the batch bar);
    // Playlist mode → just Remove.
    if state.mode.get() == SidebarMode::Files {
        menu.append_button(
            i18n("Add to Playlist"),
            &[],
            on_path(|state, path| {
                let _ = state
                    .sender
                    .output(VideoBrowserSidebarOutput::Enqueue(vec![path]));
            }),
        );
        menu.append_button(
            i18n("Convert Video"),
            &[],
            on_path(|state, path| {
                let _ = state
                    .sender
                    .output(VideoBrowserSidebarOutput::SendToConverter(vec![path]));
            }),
        );
        menu.append_button(
            i18n("Rename…"),
            &[],
            on_path(|state, path| fileops::rename_file(state, &path)),
        );
        menu.append_button(
            i18n("Move to Trash"),
            &[],
            on_path(|state, path| {
                let _ = state
                    .sender
                    .output(VideoBrowserSidebarOutput::TrashFiles(vec![path]));
            }),
        );
    } else {
        menu.append_button(
            i18n("Remove From Playlist"),
            &[],
            on_path(|state, path| remove_from_queue(state, &path)),
        );
    }

    menu.append_button(
        i18n("Open Containing Folder"),
        &[],
        on_path(|_, path| {
            big_media_app::desktop::reveal_in_file_manager(&big_media_engines::url::media_path(
                &path,
            ));
        }),
    );

    menu.popup_at(anchor, x, y);
}

/// Remove `path` from the play queue and the shell's mpv playlist. Path-keyed so
/// a concurrent removal that shifted positions cannot drop the wrong entry.
pub(crate) fn remove_from_queue(state: &Rc<BrowserState>, path: &str) {
    let removed = {
        let mut queue = state.queue.borrow_mut();
        let Some(pos) = queue.iter().position(|p| p == path) else {
            return;
        };
        if state.focus_in_view() {
            state
                .refocus
                .replace(u32::try_from(pos).ok().map(Refocus::Row));
        }
        queue.remove(pos)
    };
    state.rebuild();
    let _ = state
        .sender
        .output(VideoBrowserSidebarOutput::RemoveEntry(removed));
}
