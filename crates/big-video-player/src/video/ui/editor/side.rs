//! What can be changed in the video beside its picture: a list of tools, each
//! of which opens in the place of the list.

use std::sync::Arc;

use adw::prelude::*;
use big_converter_ui::PauseCard;
use big_gtk_kit::tooltip::icon_button;
use big_media_components::player_chrome::volume_readout;
use big_media_components::preference_rows::use_language_decimals;
use big_media_convert::{Brightness, Look, Music};
use big_media_runtime::audio_effects::{
    bands_text, equalizer_preset_matching, equalizer_preset_names,
};
use big_media_widgets::list::navigation_row::{BigNavigationRow, BigNavigationRowSpec};
use big_media_widgets::time::playback_time;
use big_relm4_components::input::spin_row;
use big_video_converter::{Edits, Shape};
use gtk::gdk;

use super::Input;
use super::clip_pane::{ClipPane, ClipShown};
use super::covers::{CoverAct, CoverPane};
use super::crop::Seen;
use super::crop_pane::CropPane;
use super::laid::Laid;
use super::music::{MusicPane, song_name};
use super::on_top::{OnTopAct, OnTopPane};
use super::pauses::Finder;
use super::put_on_menu;
use super::shapes::ShapeButton;
use super::titles::{TitleAct, TitlePane};
use crate::i18n::i18n;
use crate::player::mpv_backend::MpvBackend;
use crate::video::ui::filters::convertible_groups;
use crate::video::ui::media_adjust::level_row::{LevelRow, LevelSpec, level_list};
use crate::video::ui::media_adjust::{
    VideoTransformState, build_hdr_section, build_picture_section,
};
use crate::video::ui::video_shell::cutting::CutAction;
use crate::video::ui::video_shell::keyboard::undo_from_entry;

const LIST: &str = "list";
const TOOL: &str = "tool";
const MUSIC: &str = "music";
const TITLE: &str = "title";
const COVER: &str = "cover";
const ON_TOP: &str = "on-top";

/// A tool with choices of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Crop,
    Colors,
    Effects,
    Sound,
    Pauses,
}

impl Tool {
    const ALL: [Self; 5] = [
        Self::Crop,
        Self::Colors,
        Self::Effects,
        Self::Sound,
        Self::Pauses,
    ];

    fn title(self) -> String {
        match self {
            Self::Crop => i18n("Crop the Picture"),
            Self::Colors => i18n("Colors"),
            Self::Effects => i18n("Effects"),
            Self::Sound => i18n("Sound"),
            Self::Pauses => i18n("Find Pauses"),
        }
    }

    /// What it changed in the video, in words.
    fn changed(self, edits: &Edits, seen: Option<Seen>) -> Option<String> {
        let look = &edits.look;
        let is_changed = match self {
            Self::Crop => {
                let crop = edits.crop?;
                let [_, _, across, down] = seen?.shown(Some(crop));
                return Some(size_text(across, down));
            }
            Self::Colors => {
                let without_effects = Look {
                    effects: Vec::new(),
                    is_steady: false,
                    ..look.clone()
                };
                without_effects != Look::NONE || edits.brightness != Brightness::AsWritten
            }
            Self::Effects => look.is_steady || !look.effects.is_empty(),
            Self::Sound => {
                edits.equalizer.is_some() || edits.sound_delay != 0.0 || edits.volume != 1.0
            }
            // Told by the search for them.
            Self::Pauses => return None,
        };
        is_changed.then(|| i18n("Changed"))
    }

    /// Have what it changed in `from` in `to` too, all but what is of that one
    /// recording: how its colors were written, and a sound out of step.
    pub(super) fn copy(self, from: &Edits, to: &mut Edits, is_photo: bool) {
        match self {
            Self::Colors => {
                to.look = Look {
                    effects: std::mem::take(&mut to.look.effects),
                    is_steady: to.look.is_steady,
                    ..from.look.clone()
                };
            }
            Self::Effects => {
                to.look.effects.clone_from(&from.look.effects);
                to.look.is_steady = from.look.is_steady && !is_photo;
            }
            Self::Sound if !is_photo => {
                to.volume = from.volume;
                to.equalizer = from.equalizer;
            }
            Self::Sound | Self::Crop | Self::Pauses => {}
        }
    }
}

/// The size of a picture, in pixels.
pub(super) fn size_text(across: i64, down: i64) -> String {
    format!("{across} × {down}")
}

pub(super) struct Side {
    pub(super) root: gtk::Stack,
    name: gtk::Label,
    length: gtk::Label,
    tools: gtk::ListBox,
    mirror: (adw::SwitchRow, gtk::glib::SignalHandlerId),
    rows: [(Tool, adw::ActionRow); 5],
    /// The shape of a video that is alone.
    shape: (adw::ActionRow, ShapeButton),
    /// Leads to the song of a video that is alone.
    song: adw::ActionRow,
    pub(super) music: MusicPane,
    /// What lies over the picture, and what puts more there.
    laid: (gtk::ListBox, Vec<LaidRow>),
    pub(super) title: TitlePane,
    pub(super) cover: CoverPane,
    pub(super) on_top: OnTopPane,
    /// Tells of the marks, where the strip for them is in sight.
    hint: gtk::Label,
    clip: ClipPane,
    open: Option<OpenTool>,
    input: relm4::Sender<Input>,
}

/// Leads to the choices of something over the picture.
#[derive(PartialEq)]
pub(super) struct LaidRow {
    pub(super) laid: Laid,
    pub(super) name: String,
    /// The seconds between which it shows, as a person is told them.
    pub(super) time: (f64, f64),
}

/// The tool in the place of the list.
pub(super) struct OpenTool {
    pub(super) tool: Tool,
    /// Its rows. They change what mpv shows, which is not the video's while
    /// that is seen unchanged.
    content: gtk::Widget,
    crop: Option<CropPane>,
    equalizer: Option<adw::ActionRow>,
    pauses: Option<(PauseCard, [gtk::Button; 2])>,
    /// Has the other clips changed as this one.
    in_all: Option<gtk::Button>,
}

/// What a tool starts from.
pub(super) struct Shown<'video> {
    pub(super) mpv: &'video Arc<MpvBackend>,
    pub(super) transform: &'video VideoTransformState,
    pub(super) edits: &'video Edits,
    /// The picture as it is now, for the looks to be shown on.
    pub(super) still: Option<gdk::Paintable>,
    pub(super) is_photo: bool,
    /// The video is made of more than this clip.
    pub(super) has_others: bool,
}

impl Side {
    pub(super) fn new(input: &relm4::Sender<Input>) -> Self {
        let send = |message: fn() -> Input| {
            let input = input.clone();
            move || _ = input.send(message())
        };
        let turn = adw::ActionRow::builder().title(i18n("Rotate")).build();
        for (icon, name, act) in [
            (
                "object-rotate-left-symbolic",
                i18n("Rotate Left"),
                send(|| Input::Turn { is_right: false }),
            ),
            (
                "object-rotate-right-symbolic",
                i18n("Rotate Right"),
                send(|| Input::Turn { is_right: true }),
            ),
        ] {
            let button = icon_button(icon, &name, &["flat", "circular", "image-button"]);
            button.set_valign(gtk::Align::Center);
            button.connect_clicked(move |_| act());
            turn.add_suffix(&button);
        }
        let mirror = adw::SwitchRow::builder().title(i18n("Flip")).build();
        let mirrored = mirror.connect_active_notify({
            let input = input.clone();
            move |mirror| _ = input.send(Input::Mirror(mirror.is_active()))
        });
        let tools = boxed_list(&[turn.upcast_ref(), mirror.upcast_ref()]);
        tools.set_sensitive(false);
        let rows = Tool::ALL.map(|tool| {
            let row = BigNavigationRow::new(BigNavigationRowSpec::new(tool.title()));
            let row = row.root().clone();
            let input = input.clone();
            row.connect_activated(move |_| _ = input.send(Input::Use(tool)));
            tools.append(&row);
            (tool, row)
        });
        let shape_button = ShapeButton::new(true, input);
        let shape = adw::ActionRow::builder()
            .title(i18n("Shape of the Video"))
            .activatable_widget(&shape_button.root)
            .build();
        shape.add_suffix(&shape_button.root);
        let song = BigNavigationRow::new(BigNavigationRowSpec::new(i18n("Music")));
        let song = song.root().clone();
        song.connect_activated({
            let input = input.clone();
            move |_| _ = input.send(Input::Music)
        });
        let whole = boxed_list(&[shape.upcast_ref(), song.upcast_ref()]);
        shape
            .bind_property("visible", &whole, "visible")
            .sync_create()
            .build();
        let clip = ClipPane::new(input);
        let laid = boxed_list(&[put_on_row(input).upcast_ref()]);
        let hint = gtk::Label::builder()
            .label(i18n(
                "Under the picture you mark the parts that stay or that leave.",
            ))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dimmed"])
            .build();
        let content = column(&[
            clip.root.upcast_ref(),
            tools.upcast_ref(),
            laid.upcast_ref(),
            whole.upcast_ref(),
            hint.upcast_ref(),
        ]);
        let (head, name, length) = heads("", "");
        let root = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::SlideLeftRight)
            .build();
        let list = page(&head, &content, &[]);
        list.append(&clip.foot);
        root.add_named(&list, Some(LIST));
        let music = MusicPane::new(input);
        root.add_named(&music.root, Some(MUSIC));
        let title = TitlePane::new(input);
        root.add_named(&title.root, Some(TITLE));
        let cover = CoverPane::new(input);
        root.add_named(&cover.root, Some(COVER));
        let on_top = OnTopPane::new(input);
        root.add_named(&on_top.root, Some(ON_TOP));
        Self {
            root,
            name,
            length,
            tools,
            mirror: (mirror, mirrored),
            rows,
            shape: (shape, shape_button),
            song,
            music,
            laid: (laid, Vec::new()),
            title,
            cover,
            on_top,
            hint,
            clip,
            open: None,
            input: input.clone(),
        }
    }

    /// Name the video, as nothing can be changed in it until it is shown.
    pub(super) fn name(&self, title: &str, length: &str) {
        self.name.set_label(title);
        self.length.set_label(length);
    }

    /// Offer what can be done with `clip`, one of several where `is_film`, in a
    /// video of this `shape`.
    pub(super) fn show_clip(&self, clip: &ClipShown, is_film: bool, shape: Option<Shape>) {
        self.clip.show(clip);
        let (row, button) = &self.shape;
        row.set_visible(!is_film);
        row.set_sensitive(clip.is_known);
        button.show(shape);
        self.hint.set_visible(!is_film);
        let is_photo = clip.seconds.is_some();
        for (tool, row) in &self.rows {
            row.set_visible(!is_photo || !matches!(tool, Tool::Sound | Tool::Pauses));
        }
    }

    /// Say which song is heard, if any.
    pub(super) fn show_song(&self, music: Option<&Music>) {
        self.song.set_subtitle(&music.map_or_default(song_name));
        match music {
            Some(music) => self.music.show(music),
            None => self.show_music(false),
        }
    }

    fn shows(&self, page: &str) -> bool {
        let shown = self.root.visible_child_name();
        shown.is_some_and(|name| name == page)
    }

    /// Put `page` in the place of the tools, or those back.
    fn set_shown(&self, page: &str, is_shown: bool) {
        if self.shows(page) != is_shown {
            self.root
                .set_visible_child_name(if is_shown { page } else { LIST });
        }
    }

    pub(super) fn shows_music(&self) -> bool {
        self.shows(MUSIC)
    }

    pub(super) fn show_music(&self, is_shown: bool) {
        self.set_shown(MUSIC, is_shown);
    }

    /// Put the choices of what lies over the picture in the place of the tools,
    /// or those back.
    pub(super) fn show_chosen(&self, chosen: Option<Laid>) {
        let page = match chosen {
            Some(Laid::Title(_)) => TITLE,
            Some(Laid::Cover(_)) => COVER,
            Some(Laid::OnTop(_)) => ON_TOP,
            None if [TITLE, COVER, ON_TOP].iter().any(|page| self.shows(page)) => LIST,
            None => return,
        };
        if !self.shows(page) {
            self.root.set_visible_child_name(page);
        }
    }

    /// Have a row for each thing over the picture.
    pub(super) fn show_laid(&mut self, rows: Vec<LaidRow>) {
        let (list, shown) = &mut self.laid;
        if *shown == rows {
            return;
        }
        while let Some(row) = list.row_at_index(0).filter(|_| !shown.is_empty()) {
            list.remove(&row);
            shown.pop();
        }
        for (place, LaidRow { laid, name, time }) in rows.iter().enumerate() {
            let time = i18n("From {start} to {end}")
                .replace("{start}", &playback_time(time.0))
                .replace("{end}", &playback_time(time.1));
            let row = BigNavigationRow::new(BigNavigationRowSpec::new(name).subtitle(time));
            let row = row.root().clone();
            row.set_use_markup(false);
            row.set_title_lines(1);
            let (input, laid) = (self.input.clone(), *laid);
            row.connect_activated(move |_| {
                let _ = input.send(match laid {
                    Laid::Title(place) => Input::Title(TitleAct::Choose(place)),
                    Laid::Cover(place) => Input::Cover(CoverAct::Choose(place)),
                    Laid::OnTop(place) => Input::OnTop(OnTopAct::Choose(place)),
                });
            });
            list.insert(&row, i32::try_from(place).unwrap_or(-1));
        }
        *shown = rows;
    }

    /// Put the keyboard on what lies over the picture, once its list is back.
    pub(super) fn focus_laid(&self) {
        if let Some(row) = self.laid.0.row_at_index(0) {
            row.child_focus(gtk::DirectionType::TabForward);
        }
    }

    /// Say what is changed.
    pub(super) fn show(&self, edits: &Edits, seen: Option<Seen>) {
        self.tools.set_sensitive(seen.is_some());
        self.laid.0.set_sensitive(seen.is_some());
        let (mirror, mirrored) = &self.mirror;
        mirror.block_signal(mirrored);
        mirror.set_active(edits.is_mirrored);
        mirror.unblock_signal(mirrored);
        for (tool, row) in self.rows.iter().filter(|(tool, _)| *tool != Tool::Pauses) {
            row.set_subtitle(&tool.changed(edits, seen).unwrap_or_default());
        }
        if let Some(row) = self.open.as_ref().and_then(|open| open.equalizer.as_ref()) {
            row.set_subtitle(&equalizer_text(edits));
        }
    }

    /// Say whether the other clips have what the open tool changed in this one,
    /// as `is_in_all` finds for the change that would bring it to them.
    pub(super) fn show_in_all(
        &self,
        edits: &Edits,
        is_in_all: impl Fn(&dyn Fn(&mut Edits, bool)) -> bool,
    ) {
        let open = self.open.as_ref();
        let Some((tool, button)) = open.and_then(|open| Some((open.tool, open.in_all.as_ref()?)))
        else {
            return;
        };
        let is_there = is_in_all(&|other, is_photo| tool.copy(edits, other, is_photo));
        button.set_sensitive(!is_there);
        button.set_label(&if is_there && tool.changed(edits, None).is_some() {
            i18n("Used in All")
        } else {
            i18n("Use in All")
        });
    }

    /// Say where the search of `finder` for pauses stands.
    pub(super) fn show_pauses(&self, finder: &Finder, leaving: &[(f64, f64)]) {
        let stage = finder.stage(leaving);
        if let Some((_, row)) = self.rows.iter().find(|(tool, _)| *tool == Tool::Pauses) {
            row.set_subtitle(&stage.brief().unwrap_or_default());
        }
        let open = self.open.as_ref().and_then(|open| open.pauses.as_ref());
        if let Some((card, beside)) = open {
            card.show(finder.least, finder.sensitivity, &stage);
            for button in beside {
                button.set_sensitive(!leaving.is_empty());
            }
        }
    }

    pub(super) fn open(&self) -> Option<&OpenTool> {
        self.open.as_ref()
    }

    /// The crop, while its tool is open.
    pub(super) fn crop_pane(&self) -> Option<&CropPane> {
        self.open.as_ref()?.crop.as_ref()
    }

    /// Put `tool` in the place of the list, or anew where it already is.
    pub(super) fn use_tool(&mut self, tool: Tool, shown: &Shown<'_>) {
        let is_anew = self.open.is_some();
        let mut open = OpenTool {
            tool,
            content: gtk::Box::default().upcast(),
            crop: None,
            equalizer: None,
            pauses: None,
            in_all: None,
        };
        let mut foot = vec![compare_button(tool, &self.input).upcast::<gtk::Widget>()];
        let content = match tool {
            Tool::Crop => {
                let pane = CropPane::new(&self.input);
                foot = vec![pane.whole.clone().upcast()];
                let content = pane.root.clone();
                open.crop = Some(pane);
                content
            }
            Tool::Colors => column(&[
                &build_picture_section(shown.mpv, shown.still.clone()),
                &heading(&i18n("Video color")).upcast(),
                &build_hdr_section(shown.mpv, shown.transform),
            ]),
            Tool::Effects => {
                let groups = convertible_groups(shown.mpv);
                let content = column(&groups.each_ref().map(Cast::upcast_ref));
                if !shown.is_photo {
                    content.append(&steady_group(shown.edits, &self.input));
                }
                content
            }
            Tool::Sound => {
                let equalizer = BigNavigationRow::new(
                    BigNavigationRowSpec::new(i18n("Equalizer"))
                        .subtitle(equalizer_text(shown.edits)),
                );
                let equalizer = equalizer.root().clone();
                equalizer.connect_activated({
                    let input = self.input.clone();
                    move |_| _ = input.send(Input::ChooseEqualizer)
                });
                let delay = delay_row(shown.edits.sound_delay, &self.input);
                let volume = volume_row(shown.edits.volume, &self.input);
                let volume = level_list([&volume]);
                let list = boxed_list(&[equalizer.upcast_ref(), delay.upcast_ref()]);
                open.equalizer = Some(equalizer);
                column(&[volume.upcast_ref(), list.upcast_ref()])
            }
            Tool::Pauses => {
                let card = PauseCard::new({
                    let input = self.input.clone();
                    move |act| _ = input.send(Input::Pauses(act))
                });
                let beside = neighbor_buttons(&self.input);
                foot = beside.clone().map(Cast::upcast).to_vec();
                let content = column(&[card.widget().upcast_ref()]);
                open.pauses = Some((card, beside));
                content
            }
        };
        if shown.has_others && matches!(tool, Tool::Colors | Tool::Effects | Tool::Sound) {
            let in_all = in_all_button(tool, &self.input);
            foot.push(in_all.clone().upcast());
            open.in_all = Some(in_all);
        }
        open.content = content.clone().upcast();
        let line = match tool {
            Tool::Crop => i18n("Drag the corners on the picture"),
            Tool::Colors | Tool::Effects | Tool::Sound => i18n("Only in this video"),
            Tool::Pauses => i18n("They leave the new video"),
        };
        let (head, ..) = heads(&tool.title(), &line);
        let done = done_button(&self.input, || Input::Back);
        head.append(&done);
        let page = page(&head, &content, &foot);

        if is_anew {
            self.root
                .set_visible_child_full(LIST, gtk::StackTransitionType::None);
        }
        self.remove_tool();
        self.root.add_named(&page, Some(TOOL));
        if is_anew {
            self.root
                .set_visible_child_full(TOOL, gtk::StackTransitionType::None);
        } else {
            self.root.set_visible_child_name(TOOL);
            done.grab_focus();
        }
        self.open = Some(open);
    }

    /// Back to the list, where a tool is in its place.
    pub(super) fn leave_tool(&mut self) {
        let Some(OpenTool { tool, .. }) = self.open.take() else {
            return;
        };
        self.root.set_visible_child_name(LIST);
        if let Some((_, row)) = self.rows.iter().find(|(of, _)| *of == tool) {
            row.grab_focus();
        }
    }

    /// While the video is seen unchanged, its changes wait.
    pub(super) fn set_changing(&self, is_changing: bool) {
        if let Some(open) = &self.open {
            open.content.set_sensitive(is_changing);
        }
    }

    fn remove_tool(&self) {
        if let Some(page) = self.root.child_by_name(TOOL) {
            self.root.remove(&page);
        }
    }
}

/// A button that shows the video without the changes while it is pressed in.
fn compare_button(tool: Tool, input: &relm4::Sender<Input>) -> gtk::ToggleButton {
    let compare = gtk::ToggleButton::with_label(&if tool == Tool::Sound {
        i18n("Hear It Unchanged")
    } else {
        i18n("See It Unchanged")
    });
    let input = input.clone();
    compare.connect_toggled(move |compare| _ = input.send(Input::Compare(compare.is_active())));
    compare
}

/// A button that has the other clips changed as `tool` changed this one.
fn in_all_button(tool: Tool, input: &relm4::Sender<Input>) -> gtk::Button {
    let in_all = gtk::Button::with_label(&i18n("Use in All"));
    in_all.set_tooltip_text(Some(&i18n(
        "Change the other photos and videos like this one",
    )));
    let input = input.clone();
    in_all.connect_clicked(move |_| _ = input.send(Input::UseInAll(tool)));
    in_all
}

/// From one marked part to the next.
fn neighbor_buttons(input: &relm4::Sender<Input>) -> [gtk::Button; 2] {
    [(i18n("Previous Part"), false), (i18n("Next Part"), true)].map(|(name, forward)| {
        let button = gtk::Button::with_label(&name);
        let input = input.clone();
        button.connect_clicked(move |_| {
            let _ = input.send(Input::Cut(CutAction::Neighbor { forward }));
        });
        button
    })
}

/// Opens the menu with what goes on the picture.
fn put_on_row(input: &relm4::Sender<Input>) -> gtk::ListBoxRow {
    let face = gtk::Box::builder().spacing(12).margin_start(2).build();
    face.append(&gtk::Image::from_icon_name("insert-image-symbolic"));
    let name = gtk::Label::builder()
        .label(put_on_menu::name())
        .xalign(0.0)
        .hexpand(true)
        .build();
    face.append(&name);
    face.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
    let button = put_on_menu::button(face.upcast_ref(), input);
    button.add_css_class("flat");
    gtk::ListBoxRow::builder()
        .child(&button)
        .activatable(false)
        .focusable(false)
        .css_classes(["put-on-row"])
        .build()
}

fn steady_group(edits: &Edits, input: &relm4::Sender<Input>) -> gtk::ListBox {
    let steady = adw::SwitchRow::builder()
        .title(i18n("Stabilize the Picture"))
        .subtitle(i18n("Shows only in the new video"))
        .active(edits.look.is_steady)
        .build();
    let input = input.clone();
    steady.connect_active_notify(move |steady| _ = input.send(Input::Steady(steady.is_active())));
    boxed_list(&[steady.upcast_ref()])
}

fn volume_row(volume: f64, input: &relm4::Sender<Input>) -> LevelRow {
    let row = LevelRow::new(LevelSpec {
        title: i18n("Volume"),
        subtitle: None,
        range: (0.0, 200.0, 5.0),
        normal: 100.0,
        initial: volume * 100.0,
        value_text: |percent| volume_readout(percent, false),
    });
    let input = input.clone();
    row.adjustment.connect_value_changed(move |percent| {
        let _ = input.send(Input::Volume(percent.value().round() / 100.0));
    });
    row
}

fn delay_row(seconds: f64, input: &relm4::Sender<Input>) -> adw::SpinRow {
    let delay = spin_row::with_range(-10.0, 10.0, 0.05);
    delay.set_title(&i18n("Sound delay"));
    delay.set_subtitle(&i18n("In seconds; less than 0 makes it earlier"));
    use_language_decimals(&delay);
    delay.set_value(seconds);
    undo_from_number(&delay, input);
    let input = input.clone();
    delay.connect_value_notify(move |delay| _ = input.send(Input::SoundDelay(delay.value())));
    delay
}

/// The equalizer's profile, or that it is the person's own.
fn equalizer_text(edits: &Edits) -> String {
    let Some(gains) = &edits.equalizer else {
        return String::new();
    };
    let preset = equalizer_preset_matching(&bands_text(gains))
        .and_then(|index| equalizer_preset_names().get(index).copied());
    preset.map_or_else(|| i18n("Custom"), i18n)
}

/// A row of choices, one of which is made, called `title` for who hears it.
pub(super) fn choice<const N: usize>(
    title: &str,
    names: [&str; N],
    labels: [String; N],
) -> adw::ToggleGroup {
    let group = adw::ToggleGroup::builder().homogeneous(true).build();
    for (name, label) in names.into_iter().zip(labels) {
        group.add(adw::Toggle::builder().name(name).label(label).build());
    }
    group.update_property(&[gtk::accessible::Property::Label(title)]);
    group
}

/// What the choice made in `group` stands for.
pub(super) fn chosen<T: Copy, const N: usize>(
    group: &adw::ToggleGroup,
    ready: [(&str, T); N],
) -> Option<T> {
    let name = group.active_name()?;
    let found = ready.iter().find(|(of, _)| name == *of);
    found.map(|(_, value)| *value)
}

/// Change `widget` without `told` hearing of it.
pub(super) fn quietly<W: IsA<gtk::glib::Object>>(
    widget: &W,
    told: &gtk::glib::SignalHandlerId,
    change: impl Fn(&W),
) {
    widget.block_signal(told);
    change(widget);
    widget.unblock_signal(told);
}

/// Have the keys that undo and redo do so for the video from a number too,
/// unless another one is being typed in `row`.
pub(super) fn undo_from_number(row: &adw::SpinRow, input: &relm4::Sender<Input>) {
    let is_untouched = |row: &adw::SpinRow| {
        let digits = row.digits() as usize;
        row.text().replace(',', ".") == format!("{:.digits$}", row.value())
    };
    let input = input.clone();
    undo_from_entry(row, is_untouched, move |step| {
        let _ = input.send(Input::Cut(step));
    });
}

/// Goes from choices of their own back to the tools.
pub(super) fn done_button(input: &relm4::Sender<Input>, leave: fn() -> Input) -> gtk::Button {
    let done = gtk::Button::builder()
        .label(i18n("Done"))
        .valign(gtk::Align::Center)
        .build();
    let input = input.clone();
    done.connect_clicked(move |_| _ = input.send(leave()));
    done
}

pub(super) fn boxed_list(rows: &[&gtk::Widget]) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for row in rows {
        list.append(*row);
    }
    list
}

pub(super) fn column(parts: &[&gtk::Widget]) -> gtk::Box {
    let column = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .build();
    for part in parts {
        column.append(*part);
    }
    column
}

pub(super) fn heading(text: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .css_classes(["heading"])
        .build()
}

/// The head of a page, with its title and the line under it.
pub(super) fn heads(title: &str, line: &str) -> (gtk::Box, gtk::Label, gtk::Label) {
    let head = gtk::Box::builder().spacing(12).build();
    let words = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();
    let title = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["title-4"])
        .build();
    let line = gtk::Label::builder()
        .label(line)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dimmed", "numeric"])
        .build();
    words.append(&title);
    words.append(&line);
    head.append(&words);
    (head, title, line)
}

/// Holds buttons under what scrolls.
pub(super) fn foot_box() -> gtk::Box {
    gtk::Box::builder()
        .spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_top(8)
        .margin_bottom(12)
        .build()
}

/// `head` and `foot` stay in sight while `content` scrolls between them.
pub(super) fn page(head: &gtk::Box, content: &gtk::Box, foot: &[gtk::Widget]) -> gtk::Box {
    let page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .build();
    for part in [head, content] {
        part.set_margin_start(12);
        part.set_margin_end(12);
        part.set_margin_top(12);
    }
    content.set_margin_bottom(12);
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(content)
        .build();
    page.append(head);
    page.append(&scrolled);
    if !foot.is_empty() {
        let buttons = foot_box();
        buttons.set_homogeneous(true);
        for button in foot {
            buttons.append(button);
        }
        page.append(&buttons);
    }
    page
}
