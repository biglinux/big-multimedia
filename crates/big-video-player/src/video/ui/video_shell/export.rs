//! Open videos in the converter's window, and the playing file with the parts
//! to keep. The player converts nothing itself.

use big_media_components::media::files::is_audio_file;
use big_media_convert::Cut;
use big_video_converter::Edits;

use super::edits::Frame;
use super::*;
use crate::video::ui::editor;

/// Add the files at `paths` to the converter's list.
pub(super) fn add_to_converter(paths: &[String]) {
    let files: Vec<_> = paths.iter().map(gio::File::for_commandline_arg).collect();
    if let Some(app) = application().filter(|_| !files.is_empty()) {
        big_video_converter::open(&app, editor::EDITOR, &files);
    }
}

fn application() -> Option<gtk::Application> {
    gio::Application::default().and_downcast()
}

impl VideoShell {
    /// Open the playing file in the converter, changed as `edits` say and
    /// keeping `ranges`, all when empty.
    pub(in crate::video::ui::video_shell) fn open_in_converter(
        &self,
        ranges: &[(f64, f64)],
        mut edits: Edits,
    ) {
        let Some(path) = self.playing_file() else {
            return;
        };
        let cuts = ranges.iter().map(|&(start, stop)| Cut { start, stop });
        edits.cuts = cuts.collect();
        if let Some(app) = application() {
            big_video_converter::open_edited(&app, editor::EDITOR, path, edits);
        }
    }

    /// Open the playing file in the editor where it is, keeping what the open
    /// cutting screen keeps. Without one, open what was edited before.
    pub(in crate::video::ui::video_shell) fn edit_playing(&self) {
        let Some(app) = application() else {
            return;
        };
        if self.current_file().is_none() {
            big_video_converter::start(&app, editor::EDITOR);
            return;
        }
        let Some(path) = self.playing_video() else {
            return;
        };
        let position = self.mpv.borrow().as_ref().map_or(0.0, |mpv| {
            mpv.pause();
            mpv.get_position()
        });
        let edits = Edits {
            cuts: self.marked_parts(),
            ..Edits::NONE
        };
        big_video_converter::edit(&app, editor::EDITOR, path, edits, position);
    }

    /// What the open cutting screen keeps; empty for all of the video.
    fn marked_parts(&self) -> Vec<Cut> {
        if self.cut.active.get() {
            self.cut.marking.marks.edits().cuts
        } else {
            Vec::new()
        }
    }

    /// Open the sound of the playing file in the audio converter, only what the
    /// open cutting screen keeps.
    pub(in crate::video::ui::video_shell) fn save_sound(&self, sender: &ComponentSender<Self>) {
        let parts = self.marked_parts();
        let parts: Vec<_> = parts.iter().map(|part| (part.start, part.stop)).collect();
        self.hand_sound(&parts, sender);
    }

    /// Add the playing file to the converter's list as it is.
    pub(in crate::video::ui::video_shell) fn convert_playing(&self) {
        if let (Some(path), Some(app)) = (self.playing_video(), application()) {
            big_video_converter::open(&app, editor::EDITOR, &[gio::File::for_path(path)]);
        }
    }

    /// The playing file of this computer. Without one the person is told why.
    fn playing_file(&self) -> Option<std::path::PathBuf> {
        let path = self.current_local_input();
        if path.is_none() {
            self.notify(&if self.current_file().is_none() {
                i18n("No file is playing")
            } else {
                i18n("Cannot export a network stream")
            });
        }
        path
    }

    /// [`Self::playing_file`], unless it is only sound.
    pub(in crate::video::ui::video_shell) fn playing_video(&self) -> Option<std::path::PathBuf> {
        let is_sound =
            |path: &std::path::PathBuf| is_audio_file(&big_media_engines::url::path_text(path));
        let path = self.playing_file()?;
        if is_sound(&path) {
            self.notify(&i18n(
                "This file is only sound. Cut and convert it in Big Audio Converter.",
            ));
            return None;
        }
        Some(path)
    }

    /// How the playing file is coded; upright and without a size when no
    /// picture plays.
    pub(in crate::video::ui::video_shell) fn source_frame(&self) -> Frame {
        let mpv = self.mpv.borrow();
        mpv.as_ref()
            .and_then(|mpv| mpv.source_frame())
            .unwrap_or_default()
    }

    /// Open the sound of the playing local file in the audio converter: `cuts`
    /// joined in one file, or all of it when there are none.
    fn hand_sound(&self, cuts: &[(f64, f64)], sender: &ComponentSender<Self>) {
        let Some(input) = self.playing_file() else {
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
