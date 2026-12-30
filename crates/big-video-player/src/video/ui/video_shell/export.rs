//! Hand the playing file to a converter GUI with the parts edit mode keeps.
//! The player converts nothing itself.

use super::*;

impl VideoShell {
    /// Open the playing local file in `program`, keeping only `cuts` when any.
    pub(in crate::video::ui::video_shell) fn open_in_converter(
        &self,
        program: &str,
        cuts: &[(f64, f64)],
    ) {
        if self.current_file().is_none() {
            self.notify(&i18n("No file is playing"));
            return;
        }
        let Some(input) = self.current_local_input() else {
            self.notify(&i18n("Cannot export a network stream"));
            return;
        };
        // The converter reads the colors as the player was told to.
        let colors = self.video_transform.source_colors();
        let source_hdr =
            (program == converter_handoff::VIDEO_CONVERTER && colors != "auto").then_some(colors);
        let input = big_media_engines::url::path_text(&input).into_owned();
        if let Some(failure) = converter_handoff::open(program, &[input], cuts, source_hdr) {
            self.notify(&failure);
        }
    }

    pub(in crate::video::ui::video_shell) fn current_file(&self) -> Option<String> {
        self.mpv
            .borrow()
            .as_ref()
            .and_then(|mpv| mpv.get_current_file())
    }

    /// The playing file as a path on this computer; `None` for a stream or disc.
    pub(in crate::video::ui::video_shell) fn current_local_input(
        &self,
    ) -> Option<std::path::PathBuf> {
        big_media_engines::url::local_path(&self.current_file()?)
    }
}
