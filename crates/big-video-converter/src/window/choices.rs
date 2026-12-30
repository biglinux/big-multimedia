//! The options, for all videos and for one, and where the new ones go.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::choose_output_folder;
use big_converter_ui::settings_file::text;
use big_media_app::files::{abbreviate_home, mounted_drives};
use big_media_convert::VideoCard;
use big_media_data::i18n::i18n;
use big_media_engines::url::path_text;
use big_media_runtime::audio_effects::present_equalizer;
use big_os_kit::filesystem_capacity::filesystem_capacity;
use big_relm4_components::text::file_size;
use gtk::gio;
use relm4::ComponentSender;

use super::{Heard, Input, Window};
use crate::choices::Choices;
use crate::layout::SAVE_TO;
use crate::one_video;
use crate::own_choices::OwnChoices;
use crate::pages::{OpenPage, Place};
use crate::presets::Listed;
use crate::queue::QueueEntry;
use crate::sidebar::Page;

impl Window {
    pub(super) fn save(&mut self) {
        let (choices, cards) = (&self.choices, &self.cards);
        self.file.save(|values| choices.write(values, cards));
    }

    /// Change what the new videos are like.
    pub(super) fn choose(&mut self, change: impl FnOnce(&mut Choices)) {
        let before = self.choices.clone();
        change(&mut self.choices);
        // Showing a choice reports it too.
        if self.choices != before {
            self.save();
            self.queue.plan(&self.choices);
            self.show_choices();
            self.queue_changed();
        }
    }

    pub(super) fn reset(&mut self) {
        self.close_equalizer();
        let (skips_trash, greets, window_size, is_maximized) = (
            self.choices.skips_trash,
            self.choices.greets,
            self.choices.window_size,
            self.choices.is_maximized,
        );
        self.choose(|choices| {
            *choices = Choices {
                skips_trash,
                greets,
                window_size,
                is_maximized,
                ..Choices::default()
            };
        });
    }

    pub(super) fn open_page(&mut self, page: Page, cards: &[(VideoCard, String)]) {
        let input = self.input.clone();
        let place = Place::Over(self.root.upcast_ref());
        let page = OpenPage::new(page, &place, &self.choices, cards, move |event| {
            let _ = input.send(Input::Sidebar(event));
        });
        self.page = Some(page);
    }

    /// Find what the video cards are called, which a large file tells.
    pub(super) fn name_cards(
        &self,
        sender: &ComponentSender<Self>,
        heard: fn(Vec<(VideoCard, String)>) -> Heard,
    ) {
        let cards = self.cards.clone();
        sender.spawn_oneshot_command(move || {
            let named = cards.into_iter().map(|card| {
                let name = card.name();
                (card, name)
            });
            heard(named.collect())
        });
    }

    pub(super) fn open_equalizer(&self) {
        let input = self.input.clone();
        let gains = self.choices.equalizer.value;
        let window = present_equalizer(&self.front(), gains, move |gains| {
            let _ = input.send(Input::Equalizer(gains));
        });
        if let Some(window) = window {
            self.equalizer.set(Some(&window));
        }
    }

    pub(super) fn close_equalizer(&self) {
        if let Some(window) = self.equalizer.upgrade() {
            window.close();
        }
    }

    /// Ask for a folder to save in, and act on it as `input` says.
    pub(super) fn choose_folder(&self, act: impl FnOnce(PathBuf) -> Input + 'static) {
        let input = self.input.clone();
        choose_output_folder(
            &self.front(),
            self.choices.folder.as_deref(),
            move |chosen| {
                // Without an answer the files go where they went.
                if let Some(folder) = chosen {
                    let _ = input.send(act(folder));
                }
            },
        );
    }

    pub(super) fn show_choices(&mut self) {
        self.widgets.sidebar.show(&self.choices);
        self.page = self.page.take().filter(|page| page.show(&self.choices));
        if let Some(dialog) = &mut self.saving.dialog {
            dialog.asking.show_choices(&self.choices);
        }
        self.show_folder();
        self.show_removal();
    }

    /// The place of `folder` for a person, with the room left when it is a
    /// drive.
    pub(super) fn place_told(&self, folder: &Path) -> String {
        let drive = self.drives.iter().find(|(drive, _)| drive == folder);
        let name = folder.file_name().map(|name| name.to_string_lossy());
        match (drive, name) {
            (Some((_, Some(room))), Some(name)) => i18n("{drive}, {size} free")
                .replace("{drive}", &name)
                .replace("{size}", &file_size(*room)),
            (Some(_), Some(name)) => name.into_owned(),
            _ => abbreviate_home(&path_text(folder)),
        }
    }

    pub(super) fn show_folder(&self) {
        let foot = &self.widgets.foot;
        let folder = self.choices.folder.as_deref();
        let label = folder.map_or_else(
            || i18n("Save in the same folder as the original"),
            |folder| i18n("Save to {place}").replace("{place}", &self.place_told(folder)),
        );
        let tooltip = folder.map(Path::to_string_lossy);
        let to_save = self.saving.dialog.as_ref();
        for place in std::iter::once(&foot.place).chain(to_save.map(|it| &it.asking.place)) {
            place.set_label(&label);
            place.set_tooltip_text(tooltip.as_deref());
        }
        let chosen = folder.map_or_default(path_text);
        if let Some(action) = self.root.lookup_action(SAVE_TO)
            && let Ok(action) = action.downcast::<gio::SimpleAction>()
        {
            action.set_state(&chosen.to_variant());
        }

        let last = PathBuf::from(text(self.file.values(), "output-folder"));
        let mut folders: Vec<_> = folder.map(Path::to_owned).into_iter().collect();
        if last.is_absolute() {
            folders.push(last);
        }
        folders.extend(self.drives.iter().map(|(drive, _)| drive.clone()));
        let mut offered: Vec<PathBuf> = Vec::new();
        for folder in folders {
            if !offered.contains(&folder) {
                offered.push(folder);
            }
        }
        foot.places.remove_all();
        let keys = ["converter-places", "converter-other-place"];
        big_gtk_kit::menu::append_refilled_section(&foot.places, None, keys[0], |section| {
            let same = (i18n("In the same folder as the original"), String::new());
            let others = offered
                .iter()
                .map(|folder| (self.place_told(folder), path_text(folder).into_owned()));
            for (label, place) in std::iter::once(same).chain(others) {
                let item = gio::MenuItem::new(Some(&label), None);
                let action = format!("win.{SAVE_TO}");
                item.set_action_and_target_value(Some(&action), Some(&place.to_variant()));
                section.append_item(&item);
            }
        });
        big_gtk_kit::menu::append_refilled_section(&foot.places, None, keys[1], |section| {
            section.append(Some(&i18n("Other Folder…")), Some("win.choose-folder"));
        });
    }

    /// Say when originals leave, while they do, and for where.
    pub(super) fn show_removal(&self) {
        let foot = &self.widgets.foot;
        let removes = self.choices.removes_originals;
        big_gtk_kit::switch::set_active(&foot.removes_originals, removes);
        foot.removal.set_visible(removes);
        let told = if self.choices.skips_trash {
            i18n("Without the Trash, only after checking each new video")
        } else {
            i18n("Only after checking each new video")
        };
        foot.removal.set_label(&told);
        self.show_spare();
    }

    pub(super) fn show_options(&self, id: u64, presets: Vec<Listed>) {
        let entry = self.queue.find(id).filter(|_| self.batch.is_none());
        let Some(entry) = entry.filter(|entry| entry.state().source().is_some()) else {
            return;
        };
        self.look_for_borders(&entry);
        let choose = {
            let (input, entry) = (self.input.clone(), entry.clone());
            move |change| _ = input.send(Input::ChooseFor(entry.clone(), change))
        };
        let share = {
            let (input, entry) = (self.input.clone(), entry.clone());
            move || _ = input.send(Input::ShareChoices(entry.clone()))
        };
        let presets = presets.into_iter().map(Rc::new).collect();
        let others = self.queue.others_to_convert(&entry).len();
        one_video::show(
            &self.root,
            &entry,
            &self.choices,
            presets,
            others,
            choose,
            share,
        );
    }

    /// Choose `own` for `entry` alone.
    pub(super) fn give(&self, entry: &QueueEntry, own: OwnChoices) {
        entry.update(|state| {
            state.own = own;
            state.plan(&self.choices);
        });
        if entry.state().own.is_trimmed {
            self.look_for_borders(entry);
        }
    }
}

pub(super) fn settings_path() -> PathBuf {
    big_os_kit::settings::config_home().join("big-video-converter/settings.json")
}

/// The drives there are, with the room left in each.
pub(super) fn drives() -> Vec<(PathBuf, Option<u64>)> {
    let with_room = |drive: PathBuf| {
        let room = filesystem_capacity(&drive).ok();
        (drive, room.map(|room| room.available_bytes))
    };
    mounted_drives().into_iter().map(with_room).collect()
}
