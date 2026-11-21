//! Interactive trim mode: enter a non-modal editing state over the playing
//! video, mark one or more cut segments with the shared
//! [`big_player_ui::trim_bar::TrimBar`], then hand them to the video converter
//! GUI, which does the export. [`run`] is the shell-side glue: enter/exit,
//! marking from the live mpv position, and the hand-off.

mod run;

use big_player_ui::trim_bar::TrimBarLabels;

use crate::i18n::i18n;

/// The trim bar's words in the video player: its M key marks.
pub(super) fn trim_labels() -> TrimBarLabels {
    TrimBarLabels {
        mark: i18n("Mark"),
        mark_tooltip: i18n("Mark a cut point at the current position (M)"),
        clear_cuts: i18n("Clear all cuts"),
        play_only_marked_cuts: i18n("Play only the marked cuts"),
        cut_start_template: i18n("Cut start: {t}. Mark the other end"),
        mark_more_cuts_or_export: i18n("Mark more cuts or export"),
        mark_hint: i18n("Press M (or Mark) at the start and end of a cut"),
        export: i18n("Export"),
        export_tooltip: i18n("Export the marked cuts"),
        exit_trim_mode: i18n("Exit trim mode"),
        edit_cut_times: i18n("Edit cut times"),
        edit_cut: i18n("Edit cut"),
        remove_this_cut: i18n("Remove this cut"),
    }
}
