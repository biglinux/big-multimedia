//! The dialog over the editor: how its video is saved, how that goes, and what
//! was made of it.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use big_converter_ui::{Shot, Work, time_to_end};
use big_gtk_kit::dialog::{Dialog, WeakDialog};
use big_gtk_kit::hover_card::CardEvent;
use big_media_app::desktop::reveal_in_file_manager;
use big_media_app::files::abbreviate_home;
use big_media_components::player_chrome::percent_text;
use big_media_convert::{ConvertedVideo, Error, Fill};
use big_media_data::i18n::i18n;
use big_media_engines::url::path_text;
use big_media_widgets::time::duration_hms;
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::layout::window_handle::header_bar;
use big_relm4_components::text::file_size;
use gtk::{gio, glib, pango};

use crate::choices::Choices;
use crate::conversion_details::quickness;
use crate::layout::place_button;
use crate::names;
use crate::pages::{OpenPage, Place};
use crate::pictures::edited_still;
use crate::plan::{Fate, about_new};
use crate::queue::{EntryState, QueueEntry};
use crate::queue_view::{Line, Mark, Shared, copy_files, watch_button};
use crate::sidebar::{Event, Sidebar};
use crate::to_drive::{Copying, ToDrive};
use crate::window::{EntryAct, Input, SaveAct};

/// Width under which the options go under what comes of them.
const LEAST_BESIDE: f64 = 640.0;
const OPTIONS_WIDTH: i32 = 380;
/// Heights of the picture over the name, the lower one where the options are
/// under them.
const HIGHEST_PICTURE: i32 = 280;
const LEAST_PICTURE: i32 = 180;
/// Of the picture, for a screen of twice as many pixels to a point.
const LONGEST: u16 = 1280;
/// Bytes of a name, with room for what is put after it.
const LONGEST_NAME: usize = 200;

/// The layouts of the options and what comes of them.
const BESIDE: &str = "beside";
const UNDER: &str = "under";

/// The dialog of one video.
pub struct SaveDialog {
    dialog: WeakDialog,
    pub entry: QueueEntry,
    stages: gtk::Stack,
    pub asking: Asking,
    writing: Writing,
    pub made: Made,
}

/// How to save it.
pub struct Asking {
    pub sidebar: Sidebar,
    page: Option<OpenPage>,
    layout: adw::MultiLayoutView,
    /// Keeps the picture from taking the height of all else.
    picture: adw::Clamp,
    /// What comes of the options, with a page of them over it.
    pages: adw::NavigationView,
    name: gtk::Entry,
    refusal: Line,
    /// About its size and the time it takes.
    comes_to: gtk::Label,
    about: gtk::Label,
    warnings: Line,
    /// Why it was not saved the last time.
    failure: Line,
    details: gtk::Button,
    pub place: gtk::MenuButton,
    save: gtk::Button,
}

/// How the saving goes.
struct Writing {
    title: gtk::Label,
    progress: gtk::ProgressBar,
    percent: gtk::Label,
    left: gtk::Label,
    quickness: gtk::Label,
    leave: gtk::Button,
    stop: gtk::Button,
}

/// What was made.
pub struct Made {
    about: gtk::Label,
    watch: gtk::Button,
    copy: gtk::Button,
    pub to_drive: ToDrive,
    video: Rc<RefCell<Option<ConvertedVideo>>>,
}

/// What there is to know of the options beside the entry.
pub struct Options<'a> {
    pub choices: &'a Choices,
    /// The room the video lacks, in words.
    pub lacking: &'a str,
    /// Its size is being worked out.
    pub is_estimating: bool,
    /// Another video is being saved.
    pub is_busy: bool,
}

impl SaveDialog {
    /// Open it over `window` for the video of `entry`. `root` has the actions
    /// of `places`, the folders to save in.
    pub fn new(
        window: &gtk::Window,
        root: &adw::ApplicationWindow,
        entry: &QueueEntry,
        places: &gio::Menu,
        shared: &Rc<Shared>,
        input: &relm4::Sender<Input>,
    ) -> Self {
        let pictures = [Some(LEAST_PICTURE), None, None].map(picture);
        let [small, writing, made] = pictures.each_ref().map(|(frame, _)| frame);
        let stages = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        let layer = gtk::Overlay::new();
        let asking = Asking::new(&layer, &stages, small, entry, places, input);
        let writing = Writing::new(&stages, writing, entry, input);
        let made = Made::new(&stages, made, shared, input);
        let view = adw::ToolbarView::builder().content(&stages).build();
        view.add_top_bar(&header_bar(adw::HeaderBar::builder()));
        layer.set_child(Some(&view));
        layer.insert_action_group("win", Some(root));

        let dialog = Dialog::builder(Some(window))
            .title(i18n("Save New Video"))
            .content_width(900)
            .content_height(620)
            .child(&layer)
            .build();
        asking.fold_with(dialog.dialog());
        dialog.set_default_widget(Some(&asking.save));
        dialog.connect_closed({
            let input = input.clone();
            move |_| _ = input.send(Input::Save(SaveAct::Closed))
        });
        writing.leave.connect_clicked({
            let dialog = dialog.downgrade();
            move |_| {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
            }
        });
        show_picture(&entry.state(), &pictures);
        dialog.present();
        Self {
            dialog: dialog.downgrade(),
            entry: entry.clone(),
            stages,
            asking,
            writing,
            made,
        }
    }

    pub fn is_open(&self) -> bool {
        self.dialog.upgrade().is_some()
    }

    /// All that it shows.
    #[cfg(test)]
    pub fn content(&self) -> gtk::Stack {
        self.stages.clone()
    }

    /// Whether it tells what was made.
    pub fn is_ready(&self) -> bool {
        self.stages.visible_child_name().as_deref() == Some(Made::STAGE)
    }

    /// Ask how to save it, with what comes of `options`.
    pub fn ask(&self, options: &Options<'_>) {
        let state = self.entry.state();
        self.asking.show(&state, options);
        if self.turn_to(Asking::STAGE)
            && let Some(Err(error)) = &state.outcome
        {
            self.asking.save.grab_focus();
            announce(&self.stages, &error.to_string());
        }
    }

    /// Tell how the saving goes.
    pub fn follow(&self, work: Work) {
        let state = self.entry.state();
        self.writing.show(&state, work);
        if self.turn_to(Writing::STAGE) {
            self.writing.leave.grab_focus();
            announce(&self.stages, &self.writing.title.label());
        }
    }

    /// Offer the `video` that was made, with what there is of a copy of it.
    pub fn offer(&self, video: &ConvertedVideo, copying: Option<&Copying>) {
        self.made.to_drive.show(copying);
        if self.turn_to(Made::STAGE) {
            self.made.to_drive.watch();
            self.made.show(&self.entry.state(), video);
            self.made.watch.grab_focus();
            let ready = i18n("Video Ready");
            announce(
                &self.stages,
                &format!("{ready}. {}", self.made.about.label()),
            );
        }
    }

    /// Show `stage`; false where it showed already.
    fn turn_to(&self, stage: &str) -> bool {
        let is_new = self.stages.visible_child_name().as_deref() != Some(stage);
        self.stages.set_visible_child_name(stage);
        is_new
    }
}

impl Asking {
    const STAGE: &str = "asking";

    fn new(
        layer: &gtk::Overlay,
        stages: &gtk::Stack,
        picture: &gtk::AspectFrame,
        entry: &QueueEntry,
        places: &gio::Menu,
        input: &relm4::Sender<Input>,
    ) -> Self {
        let choose = input.clone();
        let sidebar = Sidebar::new(layer, move |event| {
            let _ = choose.send(Input::Save(SaveAct::Option(event)));
        });
        // As high as its rows where the options go under the rest.
        sidebar.widget().set_propagate_natural_height(true);

        let name = gtk::Entry::builder()
            .text(entry.state().name_or_own())
            .activates_default(true)
            .build();
        name.connect_changed({
            let input = input.clone();
            move |_| _ = input.send(Input::Save(SaveAct::Typed))
        });
        let named = label(&["heading"]);
        named.set_label(&i18n("Name"));
        named.set_mnemonic_widget(Some(&name));
        let (refusal, warnings, failure) = (Line::new(), Line::new(), Line::new());
        let (comes_to, about) = (
            label(&["heading", "numeric"]),
            label(&["dimmed", "numeric"]),
        );
        let details = details_button(entry, input);
        details.set_halign(gtk::Align::Start);
        let unchanged = label(&["dimmed"]);
        unchanged.set_label(&i18n("Your original files do not change."));
        let picture = adw::Clamp::builder()
            .orientation(gtk::Orientation::Vertical)
            .unit(adw::LengthUnit::Px)
            .maximum_size(HIGHEST_PICTURE)
            .tightening_threshold(HIGHEST_PICTURE)
            .child(picture)
            .build();
        let result = column(8);
        let parts: [&gtk::Widget; 10] = [
            picture.upcast_ref(),
            named.upcast_ref(),
            name.upcast_ref(),
            refusal.widget.upcast_ref(),
            failure.widget.upcast_ref(),
            details.upcast_ref(),
            comes_to.upcast_ref(),
            about.upcast_ref(),
            warnings.widget.upcast_ref(),
            unchanged.upcast_ref(),
        ];
        for part in parts {
            result.append(part);
        }
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&result)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .build();
        let pages = adw::NavigationView::new();
        let title = i18n("Save New Video");
        pages.add(&adw::NavigationPage::new(&scrolled, &title));
        let layout = lay_out(&sidebar, &pages, input);

        let place = place_button(places, input);
        let save = gtk::Button::builder()
            .label(i18n("Save"))
            .hexpand(true)
            .halign(gtk::Align::End)
            .css_classes(["suggested-action"])
            .build();
        save.connect_clicked({
            let input = input.clone();
            move |_| _ = input.send(Input::Save(SaveAct::Save))
        });
        let foot = gtk::Box::builder()
            .spacing(12)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        foot.append(&place);
        foot.append(&save);
        let stage = gtk::Box::new(gtk::Orientation::Vertical, 0);
        stage.append(&layout);
        stage.append(&foot);
        stages.add_named(&stage, Some(Self::STAGE));
        Self {
            sidebar,
            page: None,
            layout,
            picture,
            pages,
            name,
            refusal,
            comes_to,
            about,
            warnings,
            failure,
            details,
            place,
            save,
        }
    }

    /// Put the options under what comes of them where `dialog` is narrow.
    fn fold_with(&self, dialog: &adw::Dialog) {
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            LEAST_BESIDE,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(&self.layout, "layout-name", Some(&UNDER.to_value()));
        for size in ["maximum-size", "tightening-threshold"] {
            narrow.add_setter(&self.picture, size, Some(&LEAST_PICTURE.to_value()));
        }
        // There a page has no room but over all of it.
        let pages = self.pages.downgrade();
        narrow.connect_apply(move |_| {
            if let Some(pages) = pages.upgrade() {
                pages.pop();
            }
        });
        // Libadwaita asks for the least size of what has a breakpoint.
        dialog.set_size_request(320, 240);
        big_gtk_kit::breakpoint::add(dialog, narrow);
    }

    /// Open a page of the options, with `open`, over `window` or beside them.
    pub fn open(&mut self, window: &gtk::Window, open: impl FnOnce(&Place<'_>) -> OpenPage) {
        let is_beside = self.layout.layout_name().as_deref() == Some(BESIDE);
        let place = if is_beside {
            Place::Beside(&self.pages)
        } else {
            Place::Over(window)
        };
        self.page = Some(open(&place));
    }

    /// Show `choices` on the options and the page of them.
    pub fn show_choices(&mut self, choices: &Choices) {
        self.sidebar.show(choices);
        self.page = self.page.take().filter(|page| page.show(choices));
    }

    /// The name typed for `state`; `None` for the one it has without that.
    pub fn name(&self, state: &EntryState, choices: &Choices) -> Result<Option<String>, String> {
        let extension = state.asked(choices).output.format.extension();
        name_typed(&self.name.text(), &state.own_name(), extension)
    }

    fn show(&self, state: &EntryState, options: &Options<'_>) {
        let refusal = self.name(state, options.choices).err().unwrap_or_default();
        self.refusal.show(&refusal, Some(Mark::Bad));
        if refusal.is_empty() {
            self.name.remove_css_class("error");
        } else {
            self.name.add_css_class("error");
        }

        let plan = state.plan.as_ref();
        let has_none = plan.is_none_or(|plan| matches!(plan.fate, Fate::HasNone | Fate::Refused));
        let (failure, mark) = match (&state.outcome, plan) {
            (Some(Err(error)), _) if *error != Error::Cancelled => (error.to_string(), Mark::Bad),
            (_, Some(plan)) if has_none => (plan.text.clone(), Mark::Bad),
            _ => (String::new(), Mark::Bad),
        };
        self.failure.show(&failure, Some(mark));
        self.details
            .set_visible(matches!(state.outcome, Some(Err(_))));

        let comes_to = match (plan, state.comes_to()) {
            (None, _) => i18n("Reading…"),
            _ if has_none => String::new(),
            (Some(plan), _) if options.choices.only_subtitles => plan.text.clone(),
            (_, Some((bytes, seconds))) => i18n("About {size}, takes {time}")
                .replace("{size}", &file_size(bytes))
                .replace("{time}", &names::rough_time(seconds)),
            _ if options.is_estimating => i18n("Working out the size…"),
            _ => String::new(),
        };
        self.comes_to.set_visible(!comes_to.is_empty());
        self.comes_to.set_label(&comes_to);
        let about = if has_none || options.choices.only_subtitles {
            String::new()
        } else {
            about_new(state, options.choices)
        };
        self.about.set_visible(!about.is_empty());
        self.about.set_label(&about);

        let mut warnings = plan.map_or_default(|plan| plan.warnings.clone());
        warnings.extend(Some(options.lacking.to_owned()).filter(|lacking| !lacking.is_empty()));
        if options.is_busy {
            warnings.push(i18n(
                "Another video is being saved. This one can be saved after it.",
            ));
        }
        self.warnings
            .show(&warnings.join("\n"), Some(Mark::Warning));

        self.layout.set_sensitive(!options.is_busy);
        self.place.set_sensitive(!options.is_busy);
        let can_be = !has_none && !state.waits_for_borders() && refusal.is_empty();
        self.save.set_sensitive(can_be && !options.is_busy);
    }
}

/// The options beside what comes of them, or under it.
fn lay_out(
    sidebar: &Sidebar,
    pages: &adw::NavigationView,
    input: &relm4::Sender<Input>,
) -> adw::MultiLayoutView {
    let layout = adw::MultiLayoutView::builder().vexpand(true).build();
    layout.set_child("options", sidebar.widget());
    layout.set_child("pages", pages);
    let slot = |id: &str| adw::LayoutSlot::new(id);
    let (options, result) = (slot("options"), slot("pages"));
    options.set_size_request(OPTIONS_WIDTH, -1);
    options.set_hexpand(false);
    result.set_hexpand(true);
    let beside = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    beside.append(&options);
    beside.append(&result);
    let under = gtk::Box::new(gtk::Orientation::Vertical, 0);
    under.append(&slot("pages"));
    under.append(&slot("options"));
    let viewport = gtk::Viewport::builder()
        .child(&under)
        .vscroll_policy(gtk::ScrollablePolicy::Natural)
        .build();
    let under = gtk::ScrolledWindow::builder()
        .child(&viewport)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    // The cards of the options do not go along.
    under.vadjustment().connect_value_changed({
        let input = input.clone();
        move |_| {
            let close = Event::Card(CardEvent::Close);
            let _ = input.send(Input::Save(SaveAct::Option(close)));
        }
    });
    for (name, content) in [
        (BESIDE, beside.upcast::<gtk::Widget>()),
        (UNDER, under.upcast()),
    ] {
        let way = adw::Layout::new(&content);
        way.set_name(Some(name));
        layout.add_layout(way);
    }
    layout
}

/// What `typed` calls a new video that is `own` without it; `None` for that.
/// The `extension` comes by itself.
fn name_typed(typed: &str, own: &str, extension: &str) -> Result<Option<String>, String> {
    let name = typed.trim();
    let name = match name.rsplit_once('.') {
        Some((name, end)) if end.eq_ignore_ascii_case(extension) => name,
        _ => name,
    };
    if name.contains('/') {
        return Err(i18n("A name cannot have a “/”"));
    }
    if name.len() > LONGEST_NAME {
        return Err(i18n("This name is too long"));
    }
    Ok(Some(name.to_owned()).filter(|name| !name.is_empty() && name != own && typed.trim() != own))
}

impl Writing {
    const STAGE: &str = "writing";

    fn new(
        stages: &gtk::Stack,
        picture: &gtk::AspectFrame,
        entry: &QueueEntry,
        input: &relm4::Sender<Input>,
    ) -> Self {
        let title = label(&["title-4"]);
        let progress = gtk::ProgressBar::builder()
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        progress.update_property(&[gtk::accessible::Property::Label(&i18n("Saving"))]);
        // As wide at the start as at the end, so the bar keeps its length.
        let percent = gtk::Label::builder()
            .width_chars(5)
            .xalign(1.0)
            .css_classes(["numeric"])
            .build();
        let far = gtk::Box::builder().spacing(12).build();
        far.append(&progress);
        far.append(&percent);
        let (left, quickness) = (label(&["numeric"]), label(&["dimmed", "numeric"]));
        let time = wrapping(12);
        time.append(&left);
        time.append(&quickness);

        let leave = gtk::Button::with_label(&i18n("Close and Keep Saving"));
        let stop = gtk::Button::with_label(&i18n("Stop Saving"));
        stop.connect_clicked({
            let input = input.clone();
            move |_| _ = input.send(Input::Cancel)
        });
        let details = details_button(entry, input);
        details.set_hexpand(true);
        details.set_halign(gtk::Align::End);
        let buttons = wrapping(8);
        buttons.append(&leave);
        buttons.append(&stop);
        buttons.append(&details);

        let stage = column(12);
        let parts: [&gtk::Widget; 5] = [
            picture.upcast_ref(),
            title.upcast_ref(),
            far.upcast_ref(),
            time.upcast_ref(),
            buttons.upcast_ref(),
        ];
        for part in parts {
            stage.append(part);
        }
        stages.add_named(&stage, Some(Self::STAGE));
        Self {
            title,
            progress,
            percent,
            left,
            quickness,
            leave,
            stop,
        }
    }

    fn show(&self, state: &EntryState, work: Work) {
        let title = i18n("Saving “{name}”").replace("{name}", &state.name_or_own());
        self.title.set_label(&title);
        self.progress.set_fraction(work.fraction);
        let percent = (work.fraction * 100.0).floor();
        self.percent.set_label(&percent_text(percent));
        self.left.set_label(&match work.left {
            _ if work.is_cancelling => i18n("Cancelling…"),
            _ if work.fraction >= 1.0 => i18n("Checking the new video"),
            Some(left) => time_to_end(left),
            None => i18n("Working out how long it takes…"),
        });
        let quickness = quickness(state).unwrap_or_default();
        self.quickness.set_visible(!quickness.is_empty());
        self.quickness.set_label(&quickness);
        self.stop.set_sensitive(!work.is_cancelling);
    }
}

impl Made {
    const STAGE: &str = "made";

    fn new(
        stages: &gtk::Stack,
        picture: &gtk::AspectFrame,
        shared: &Rc<Shared>,
        input: &relm4::Sender<Input>,
    ) -> Self {
        let title = label(&["title-4"]);
        title.set_label(&i18n("Video Ready"));
        let about = label(&["dimmed", "numeric"]);
        let video = Rc::new(RefCell::<Option<ConvertedVideo>>::default());
        let act = |act: fn(&ConvertedVideo, &Shared)| {
            let (video, shared) = (Rc::clone(&video), Rc::clone(shared));
            move |_: &gtk::Button| {
                if let Some(video) = &*video.borrow() {
                    act(video, &shared);
                }
            }
        };
        let watch = watch_button();
        watch.add_css_class("suggested-action");
        watch.connect_clicked(act(|video, shared| {
            if let Some((path, _)) = video.videos().next() {
                (shared.play)(path.to_owned());
            }
        }));
        let folder = gtk::Button::with_label(&i18n("Open Folder"));
        folder.connect_clicked(act(|video, _| {
            if let Some(file) = video.outputs.first() {
                reveal_in_file_manager(file);
            }
        }));
        let copy = gtk::Button::new();
        copy.connect_clicked({
            let video = Rc::clone(&video);
            move |copy| {
                if let Some(video) = &*video.borrow() {
                    copy_files(video, copy);
                    copy.set_label(&i18n("New file copied"));
                }
            }
        });
        let others = wrapping(8);
        others.set_justify(adw::JustifyMode::Fill);
        others.set_justify_last_line(true);
        others.append(&folder);
        others.append(&copy);
        let to_drive = ToDrive::new(&others, input);

        let stage = column(12);
        let parts: [&gtk::Widget; 6] = [
            picture.upcast_ref(),
            title.upcast_ref(),
            about.upcast_ref(),
            watch.upcast_ref(),
            others.upcast_ref(),
            to_drive.widget.upcast_ref(),
        ];
        for part in parts {
            stage.append(part);
        }
        stages.add_named(&stage, Some(Self::STAGE));
        Self {
            about,
            watch,
            copy,
            to_drive,
            video,
        }
    }

    fn show(&self, state: &EntryState, video: &ConvertedVideo) {
        self.copy.set_label(&i18n("Copy the new file"));
        let count = video.videos().count();
        let name = |path: &Path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        };
        let mut told = Vec::new();
        match count {
            0 => told.push(names::subtitle_files(video.outputs.len())),
            1 => {
                told.extend(video.videos().next().and_then(|(path, _)| name(path)));
                told.extend(state.lasts().map(duration_hms));
            }
            _ => told.push(names::files(count)),
        }
        if count > 0 {
            told.push(file_size(video.videos().map(|(_, size)| size).sum()));
        }
        let folder = video.outputs.first().and_then(|file| file.parent());
        told.extend(folder.map(|folder| abbreviate_home(&path_text(folder))));
        self.about.set_label(&told.join("\u{a0}· "));
        self.watch.set_visible(count > 0);
        self.video.replace(Some(video.clone()));
    }
}

/// A frame for the first picture of the video, as high as said or as there is
/// room.
fn picture(height: Option<i32>) -> (gtk::AspectFrame, Shot) {
    let shot = Shot::default();
    let frame = gtk::AspectFrame::builder()
        .obey_child(false)
        .ratio(16.0 / 9.0)
        .child(&shot)
        .height_request(height.unwrap_or(120))
        .vexpand(height.is_none())
        .build();
    (frame, shot)
}

/// Show in `pictures` how the video of `state` begins.
fn show_picture(state: &EntryState, pictures: &[(gtk::AspectFrame, Shot)]) {
    let video = state.changes();
    let pictures: Vec<_> = (pictures.iter())
        .map(|(frame, shot)| (frame.downgrade(), shot.downgrade()))
        .collect();
    glib::spawn_future_local(async move {
        let Some(picture) = edited_still(video.path, &video.edits, LONGEST).await else {
            return;
        };
        let shape = video.joined.as_ref().map(|joined| joined.shape.size(1080));
        let ratio = match shape {
            Some((width, height)) => f64::from(width) / f64::from(height),
            None => picture.intrinsic_aspect_ratio(),
        };
        let is_covering = video.joined.is_some_and(|it| it.fill == Fill::Covering);
        for (frame, shot) in pictures {
            if let (Some(frame), Some(shot)) = (frame.upgrade(), shot.upgrade()) {
                frame.set_ratio(ratio as f32);
                shot.set_picture(Some(&picture), is_covering);
            }
        }
    });
}

fn details_button(entry: &QueueEntry, input: &relm4::Sender<Input>) -> gtk::Button {
    let button = gtk::Button::with_label(&i18n("Details"));
    let (id, input) = (entry.id(), input.clone());
    button.connect_clicked(move |_| {
        let _ = input.send(Input::Entry(EntryAct::ShowDetails, id));
    });
    button
}

fn label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .css_classes(classes)
        .build()
}

fn column(spacing: i32) -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(spacing)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(16)
        .build()
}

fn wrapping(spacing: i32) -> adw::WrapBox {
    adw::WrapBox::builder()
        .child_spacing(spacing)
        .line_spacing(8)
        .build()
}

fn announce(widget: &gtk::Stack, text: &str) {
    announce_from_window(widget, text, gtk::AccessibleAnnouncementPriority::Medium);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_what_differs_from_its_own() {
        let typed = |typed: &str| name_typed(typed, "praia.velha", "mp4");
        for same in [
            "praia.velha",
            " praia.velha ",
            "praia.velha.mp4",
            "",
            " ",
            ".mp4",
        ] {
            assert_eq!(typed(same), Ok(None), "{same:?}");
        }
        for (name, kept) in [
            ("Natal", "Natal"),
            (" Natal.MP4", "Natal"),
            ("a.mkv", "a.mkv"),
        ] {
            assert_eq!(typed(name), Ok(Some(kept.to_owned())));
        }
        for refused in ["a/b", "/", &"é".repeat(LONGEST_NAME)] {
            assert!(typed(refused).is_err(), "{refused:?}");
        }
    }
}
