//! What can be said of the chosen photo or video as part of the whole: how long
//! a photo is shown, how it fills the picture, and its place in the row.

use adw::prelude::*;
use big_media_convert::Fill;
use gtk::glib;

use super::Input;
use super::side::{boxed_list, column, foot_box, heading};
use crate::i18n::i18n;

/// How long a photo may be shown, by the name the choice has.
const SECONDS: [(&str, f64); 3] = [("short", 3.0), ("usual", 5.0), ("long", LONGEST_PHOTO)];
pub(super) const LONGEST_PHOTO: f64 = 10.0;

/// The chosen clip, as part of the video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ClipShown {
    pub(super) id: u64,
    pub(super) place: usize,
    pub(super) count: usize,
    /// Its file was read.
    pub(super) is_known: bool,
    /// How long it is shown, for a photo.
    pub(super) seconds: Option<f64>,
    /// There are other photos.
    pub(super) has_photos: bool,
    /// How it fills the picture, where it is of another shape.
    pub(super) fill: Option<Fill>,
}

pub(super) struct ClipPane {
    pub(super) root: gtk::Box,
    pub(super) foot: gtk::Box,
    time: gtk::Box,
    seconds: (adw::ToggleGroup, glib::SignalHandlerId),
    all: gtk::Button,
    fill: gtk::Box,
    fills: [(Fill, gtk::CheckButton); 2],
    before: gtk::Button,
    after: gtk::Button,
}

impl ClipPane {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let seconds = adw::ToggleGroup::builder().homogeneous(true).build();
        for ((name, _), label) in
            SECONDS
                .iter()
                .zip([i18n("Short, 3 s"), i18n("Normal, 5 s"), i18n("Long, 10 s")])
        {
            seconds.add(adw::Toggle::builder().name(*name).label(label).build());
        }
        let title = i18n("Time on the screen");
        seconds.update_property(&[gtk::accessible::Property::Label(&title)]);
        let chosen = seconds.connect_active_name_notify({
            let input = input.clone();
            move |group| {
                let name = group.active_name();
                let chosen = SECONDS.iter().find(|(of, _)| name.as_deref() == Some(*of));
                if let Some((_, seconds)) = chosen {
                    let _ = input.send(Input::ShowFor(*seconds));
                }
            }
        });
        let all = gtk::Button::with_label(&i18n("Use This Time for All Photos"));
        all.connect_clicked({
            let input = input.clone();
            move |_| _ = input.send(Input::ShowAllFor)
        });
        let time = column(&[
            heading(&title).upcast_ref(),
            seconds.upcast_ref(),
            all.upcast_ref(),
        ]);

        let fills = [
            (
                Fill::Whole,
                i18n("Whole, over a Blurred Copy"),
                i18n("Nothing is cut"),
            ),
            (
                Fill::Covering,
                i18n("Fill the Screen"),
                i18n("Cuts the edges"),
            ),
        ]
        .map(|(fill, title, subtitle)| {
            let check = gtk::CheckButton::builder()
                .valign(gtk::Align::Center)
                .build();
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(subtitle)
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            (fill, check, row)
        });
        fills[1].1.set_group(Some(&fills[0].1));
        let list = boxed_list(&fills.each_ref().map(|(_, _, row)| row.upcast_ref()));
        let fill = column(&[
            heading(&i18n("How to fill the screen")).upcast_ref(),
            list.upcast_ref(),
        ]);
        let fills = fills.map(|(fill, check, _)| {
            let input = input.clone();
            check.connect_toggled(move |check| {
                if check.is_active() {
                    let _ = input.send(Input::Fill(fill));
                }
            });
            (fill, check)
        });

        let foot = foot_box();
        let place = |icon: &str, label: String, name: String, act: fn() -> Input| {
            let content = adw::ButtonContent::builder()
                .icon_name(icon)
                .label(label)
                .can_shrink(true)
                .build();
            let button = gtk::Button::builder().child(&content).hexpand(true).build();
            big_gtk_kit::tooltip::name_control(&button, &name);
            let input = input.clone();
            button.connect_clicked(move |_| _ = input.send(act()));
            foot.append(&button);
            button
        };
        let before = place(
            "go-previous-symbolic",
            i18n("Before"),
            i18n("Put one place before"),
            || Input::MoveOpen { is_after: false },
        );
        let after = place(
            "go-next-symbolic",
            i18n("After"),
            i18n("Put one place after"),
            || Input::MoveOpen { is_after: true },
        );
        place(
            "user-trash-symbolic",
            i18n("Remove"),
            i18n("Take it out of the video; the file stays"),
            || Input::RemoveOpen,
        );
        Self {
            root: column(&[time.upcast_ref(), fill.upcast_ref()]),
            foot,
            time,
            seconds: (seconds, chosen),
            all,
            fill,
            fills,
            before,
            after,
        }
    }

    pub(super) fn show(&self, clip: &ClipShown) {
        self.time.set_visible(clip.seconds.is_some());
        if let Some(shown) = clip.seconds {
            let (group, chosen) = &self.seconds;
            let name = SECONDS.iter().find(|(_, seconds)| *seconds == shown);
            group.block_signal(chosen);
            group.set_active_name(name.map(|(name, _)| *name));
            group.unblock_signal(chosen);
        }
        self.all.set_visible(clip.has_photos);
        self.fill.set_visible(clip.fill.is_some());
        let chosen = self.fills.iter().find(|(fill, _)| clip.fill == Some(*fill));
        if let Some((_, check)) = chosen {
            check.set_active(true);
        }
        self.root
            .set_visible(clip.seconds.is_some() || clip.fill.is_some());
        self.foot.set_visible(clip.count > 1);
        let places = [
            (&self.before, clip.place > 0, &self.after),
            (&self.after, clip.place + 1 < clip.count, &self.before),
        ];
        for (button, _, _) in places.iter().filter(|(_, can, _)| *can) {
            button.set_sensitive(true);
        }
        for (button, _, other) in places.iter().filter(|(_, can, _)| !*can) {
            // The window would take the keyboard to its first button.
            if button.has_focus() {
                other.grab_focus();
            }
            button.set_sensitive(false);
        }
    }
}
