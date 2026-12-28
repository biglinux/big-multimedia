//! The file with a table of colors that a video of the editor goes through.

use std::path::{Path, PathBuf};

use adw::prelude::*;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_gtk_kit::tooltip::icon_button;
use big_media_app::files::file_name;
use big_media_convert::{Cancel, Error, check_table};
use big_media_widgets::list::navigation_row::{BigNavigationRow, BigNavigationRowSpec};
use big_os_kit::settings::{UserDir, user_dir};
use big_relm4_components::task::spawn_blocking_result;

use super::{Editor, Input};
use crate::i18n::i18n;

const SUFFIXES: [&str; 2] = ["cube", "3dl"];

#[derive(Debug)]
pub(super) enum TableAct {
    /// Ask for a file.
    Choose,
    /// Whether this file can be the table.
    Read(PathBuf, Result<(), Error>),
    Remove,
}

pub(super) struct TableRow {
    pub(super) root: adw::ActionRow,
    remove: gtk::Button,
}

impl TableRow {
    pub(super) fn new(table: Option<&Path>, input: &relm4::Sender<Input>) -> Self {
        let send = |act: fn() -> TableAct| {
            let input = input.clone();
            move || _ = input.send(Input::Table(act()))
        };
        let row = BigNavigationRow::new(BigNavigationRowSpec::new(i18n("Color File")));
        let (root, arrow) = row.into_parts();
        root.set_use_markup(false);
        let choose = send(|| TableAct::Choose);
        root.connect_activated(move |_| choose());
        let remove = icon_button(
            "window-close-symbolic",
            &i18n("Remove the Color File"),
            &["flat", "circular", "image-button"],
        );
        remove.set_valign(gtk::Align::Center);
        let act = send(|| TableAct::Remove);
        remove.connect_clicked(move |_| act());
        // The arrow stays at the end.
        root.remove(&arrow);
        root.add_suffix(&remove);
        root.add_suffix(&arrow);
        let row = Self { root, remove };
        row.show(table);
        row
    }

    /// Say which table is in use.
    pub(super) fn show(&self, table: Option<&Path>) {
        let text = match table {
            None => i18n("A LUT, in .cube or .3dl"),
            Some(table) if table.is_file() => file_name(table),
            Some(table) => {
                i18n("{file} is not there any more").replace("{file}", &file_name(table))
            }
        };
        self.root.set_subtitle(&text);
        if table.is_none() && self.remove.has_focus() {
            self.root.grab_focus();
        }
        self.remove.set_visible(table.is_some());
    }
}

impl Editor {
    pub(super) fn change_table(&mut self, act: TableAct) {
        let table = match act {
            TableAct::Choose => {
                self.choose_table();
                return;
            }
            TableAct::Read(path, Err(problem)) => {
                let heading = i18n("“{file}” cannot change the colors");
                let heading = heading.replace("{file}", &file_name(&path));
                big_converter_ui::tell(&self.root, &heading, &problem.to_string());
                return;
            }
            TableAct::Read(path, Ok(())) => Some(path),
            TableAct::Remove => None,
        };
        let marks = &mut self.marking.marks;
        marks.edit(None, |edits| edits.look.table = table);
        self.show_edits();
    }

    fn choose_table(&self) {
        self.hold_clip();
        let mut request = FileRequest::open_file()
            .titled(i18n("Choose the Color File"))
            .offering_suffixes(i18n("Color Files"), &SUFFIXES);
        if let Some(table) = &self.marking.marks.changes().look.table {
            request = request.selecting(table);
        } else if let Some(downloads) = user_dir(UserDir::Downloads) {
            request = request.starting_in(downloads);
        }
        let input = self.input.clone();
        file_dialog::present(Some(self.root.upcast_ref()), request, move |answer| {
            let Some(path) = file_dialog::local_path(answer) else {
                return;
            };
            let read = path.clone();
            spawn_blocking_result(
                move || check_table(&read, &Cancel::default()),
                move |checked| _ = input.send(Input::Table(TableAct::Read(path, checked))),
            );
        });
    }
}
