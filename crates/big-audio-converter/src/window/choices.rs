//! The options, and where the new files go.

use adw::prelude::*;
use big_converter_ui::choose_output_folder;
use big_media_app::files::abbreviate_home;
use big_media_convert::Effects;
use big_media_data::i18n::{i18n, ni18n};
use big_media_engines::url::path_text;
use relm4::ComponentSender;

use super::{Input, Window};
use crate::choices::Choices;
use crate::sidebar::Change;

impl Window {
    /// The choices as they apply now.
    pub(super) fn applied(&self) -> Choices {
        let mut choices = self.choices.clone();
        if self.is_one_piece {
            choices.in_marked_order = false;
            choices.joins_cuts = true;
        }
        choices
    }

    pub(super) fn save(&mut self) {
        self.file.save(|values| self.choices.write(values));
    }

    pub(super) fn choose_folder(&self, sender: &ComponentSender<Self>) {
        let input = sender.input_sender().clone();
        // Without an answer the files go where they went.
        let folder = self.choices.folder.clone();
        choose_output_folder(&self.root, self.choices.folder.as_deref(), move |chosen| {
            let _ = input.send(Input::Folder(chosen.or(folder)));
        });
    }

    pub(super) fn change(&mut self, change: Change) {
        if self.is_one_piece && matches!(change, Change::MarkedOrder(_) | Change::JoinsCuts(_)) {
            // What shows stays, but for what the person changes.
            let applied = self.applied();
            let is_same = match change {
                Change::MarkedOrder(marked) => marked == applied.in_marked_order,
                Change::JoinsCuts(joins) => joins == applied.joins_cuts,
                _ => true,
            };
            if is_same {
                return;
            }
            self.choices = applied;
            self.is_one_piece = false;
        }
        let before = (self.choices.clone(), self.removes_cuts, self.joins_files);
        let choices = &mut self.choices;
        match change {
            Change::Format(format) => choices.format = format,
            Change::Bitrate(bitrate) => {
                // Shown in place of a saved one this format lacks, it is no choice.
                if choices.usable_bitrate() != Some(bitrate) {
                    choices.bitrate = bitrate;
                }
            }
            Change::BitrateFollowsChannels(follows) => choices.bitrate_follows_channels = follows,
            Change::Channels(channels) => choices.channels = channels,
            Change::SampleRate(rate) => {
                if choices.usable_sample_rate() != rate {
                    choices.sample_rate = rate;
                }
            }
            Change::PrecisionLoss(allowed) => choices.allow_precision_loss = allowed,
            Change::StandardVolume(standard) => choices.standard_volume = standard,
            Change::Compressor(step) => choices.compressor = step,
            Change::MarkedOrder(marked) => choices.in_marked_order = marked,
            Change::JoinsCuts(joins) => choices.joins_cuts = joins,
            Change::RemovesCuts(removes) => self.removes_cuts = removes,
            Change::JoinsFiles(joins) => self.joins_files = joins,
        }
        // Showing a choice reports it too.
        let is_saved = before.0 != self.choices;
        if is_saved {
            self.save();
        }
        if is_saved || (before.1, before.2) != (self.removes_cuts, self.joins_files) {
            self.show_choices();
        }
    }

    pub(super) fn reset(&mut self) {
        self.choices = Choices {
            skips_trash: self.choices.skips_trash,
            window_size: self.choices.window_size,
            is_maximized: self.choices.is_maximized,
            waveform_height: self.choices.waveform_height,
            plays_next: self.choices.plays_next,
            ..Choices::default()
        };
        self.removes_cuts = false;
        self.joins_files = false;
        self.is_one_piece = false;
        self.pauses.forget();
        self.close_equalizer();
        self.save();
        self.show_choices();
    }

    /// Change what is saved, and hear it.
    pub(super) fn choose(&mut self, change: impl FnOnce(&mut Choices)) {
        let before = self.choices.clone();
        change(&mut self.choices);
        if self.choices != before {
            self.save();
            self.show_choices();
        }
    }

    pub(super) fn show_choices(&mut self) {
        let choices = self.applied();
        self.widgets.sidebar.show(&choices, self.session());
        self.show_pauses();
        self.show_heard(&choices);
        let effects = choices.effects();
        let count = [
            effects.standard_volume,
            effects.compressor.is_some(),
            effects.noise.is_some(),
            effects.equalizer != Effects::NONE.equalizer,
            effects.volume != 1.0,
            effects.speed != 1.0,
        ];
        let count = count.into_iter().filter(|is_applied| *is_applied).count();
        let adjustments = ni18n("{count} adjustment", "{count} adjustments", count as u64)
            .replace("{count}", &count.to_string());
        self.widgets.adjustments.set_label(&adjustments);
        self.widgets.adjustments.set_visible(count > 0);
        let sidebar_button = &self.widgets.sidebar_button;
        if count > 0 {
            sidebar_button.update_property(&[gtk::accessible::Property::Description(&adjustments)]);
        } else {
            sidebar_button.reset_property(gtk::AccessibleProperty::Description);
        }
        self.show_folder();
        big_gtk_kit::switch::set_active(
            &self.widgets.removes_originals,
            self.choices.removes_originals,
        );
        self.show_removal();
        self.show_convert();
    }

    pub(super) fn show_folder(&self) {
        let folder = self.choices.folder.as_ref();
        // A folder chosen with its button hidden is a person asking for one.
        if folder.is_some() {
            self.widgets.folder.set_visible(true);
        }
        self.widgets.place.set_selected(u32::from(folder.is_some()));
        self.widgets.folder.set_visible(folder.is_some());
        let shown = folder.map(|folder| abbreviate_home(&path_text(folder)));
        let shown = shown.as_deref().unwrap_or_default();
        self.widgets.folder_name.set_label(shown);
        let button = &self.widgets.folder;
        button.set_tooltip_text(Some(shown).filter(|shown| !shown.is_empty()));
        button.update_property(&[gtk::accessible::Property::Description(shown)]);
    }

    /// Say where originals go: the Trash, or deleted outright.
    pub(super) fn show_removal(&self) {
        let skips = self.choices.skips_trash;
        let told = if skips {
            i18n(
                "Originals are deleted permanently, without the Trash, only after every file converted from them is checked",
            )
        } else {
            i18n("Originals go to the Trash only after every file converted from them is checked")
        };
        self.widgets.removal.set_tooltip_text(Some(&told));
        if self.shared.skips_trash.replace(skips) != skips {
            for entry in self.queue.iter() {
                entry.update(|_| {});
            }
        }
    }

    pub(super) fn close_equalizer(&self) {
        if let Some(window) = self.equalizer.upgrade() {
            window.close();
        }
    }
}
