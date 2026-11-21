//! Interactive trim mode: enter a non-modal editing state over the playing
//! video, mark one or more cut segments with the shared
//! [`big_player_ui::trim_bar::TrimBar`], then hand them to the video converter
//! GUI, which does the export. [`run`] is the shell-side glue: enter/exit,
//! marking from the live mpv position, and the hand-off.

mod run;

/// The trim bar's words in the video player: its M key marks.
pub(super) fn trim_labels() -> big_player_ui::trim_bar::TrimBarLabels {
    big_player_ui::trim_bar::TrimBarLabels::new(
        crate::i18n::i18n("Mark a cut point at the current position (M)"),
        crate::i18n::i18n("Press M (or Mark) at the start and end of a cut"),
    )
}
