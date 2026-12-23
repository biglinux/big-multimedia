//! Hand the playing file to a converter GUI with the parts edit mode keeps.
//! The player converts nothing itself.

use super::*;

impl VideoShell {
    /// Open the sound of the playing local file in the audio converter: `cuts`
    /// joined in one file, or all of it when there are none.
    pub(in crate::video::ui::video_shell) fn hand_sound(
        &self,
        cuts: &[(f64, f64)],
        sender: &ComponentSender<Self>,
    ) {
        if self.current_file().is_none() {
            self.notify(&i18n("No file is playing"));
            return;
        }
        let Some(input) = self.current_local_input() else {
            self.notify(&i18n("Cannot export a network stream"));
            return;
        };
        let input = big_media_engines::url::path_text(&input).into_owned();
        if cuts.len() > 1 {
            let shell = sender.input_sender().clone();
            converter_handoff::open_joined(&input, cuts, move |message| {
                let _ = shell.send(VideoShellInput::Notify(message));
            });
        } else if let Some(failure) =
            converter_handoff::open(converter_handoff::AUDIO_CONVERTER, &[input], cuts)
        {
            self.notify(&failure);
        }
    }

    pub(in crate::video::ui::video_shell) fn current_file(&self) -> Option<String> {
        let path = self.mpv.borrow().as_ref()?.get_current_file()?;
        Some(self.name_on_disk(path))
    }

    /// What a file mpv opened as `path` is called on disk; an address stays
    /// the one that plays.
    pub(in crate::video::ui::video_shell) fn name_on_disk(&self, path: String) -> String {
        if is_remote_uri(&path) {
            path
        } else {
            self.stored_urls.stored_url(&path).to_owned()
        }
    }

    /// The playing file as a path on this computer; `None` for a stream or disc.
    pub(in crate::video::ui::video_shell) fn current_local_input(
        &self,
    ) -> Option<std::path::PathBuf> {
        big_media_engines::url::local_path(&self.current_file()?)
    }
}
