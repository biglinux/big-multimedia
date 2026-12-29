//! The options of one video, in a dialog over the queue.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::dialog::Dialog;
use big_gtk_kit::dialog_page::BigDialogPage;
use big_gtk_kit::tooltip::name_control;
use big_media_components::player_chrome::spawn_blocking_result;
use big_media_convert::names::TARGETS;
use big_media_convert::{
    Cancel, Crop, Fitting, Picture, Sound, Subtitles, Turn, VideoEntry, VideoFormat,
};
use big_media_data::i18n::{i18n, language_name, ni18n, pi18n};
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::input::dropdown::choice_row;
use gtk::{gdk, glib, graphene, gsk};

use crate::choices::{Choices, FITTINGS, Limit, SIZES};
use crate::edits::quarter;
use crate::names;
use crate::own_choices::{OwnChange, OwnChoices, OwnSize};
use crate::pages::{say, told};
use crate::pictures::still_of;
use crate::presets::Listed;
use crate::queue::{EntryState, QueueEntry};
use crate::queue_view::actions;

/// Width under which the two halves go under each other.
const LEAST_BESIDE: f64 = 640.0;
const STILL_HEIGHT: i32 = 200;
/// In pixels, for a screen of twice as many to a point.
const LONGEST_STILL: u16 = 800;

/// What follows the video.
struct Widgets {
    choices: Choices,
    still: gtk::Picture,
    texture: RefCell<Option<gdk::Texture>>,
    turns: [gtk::Button; 2],
    mirror: gtk::ToggleButton,
    group: adw::PreferencesGroup,
    preset: Choice<Option<Rc<Listed>>>,
    size: Choice<Option<OwnSize>>,
    limit: Choice<Option<Limit>>,
    fitting: Choice<Option<Fitting>>,
    trim: (adw::SwitchRow, glib::SignalHandlerId),
    sounds: Option<Tracks>,
    subtitles: Option<Tracks>,
}

/// One of `values`, by its place in the list of `row`.
struct Choice<T> {
    row: adw::ComboRow,
    values: Rc<[T]>,
    chosen: glib::SignalHandlerId,
}

/// The sounds or the subtitles.
struct Tracks {
    group: adw::PreferencesGroup,
    rows: Vec<Track>,
}

struct Track {
    /// FFmpeg's index of its stream.
    stream: u32,
    row: adw::ActionRow,
    check: gtk::CheckButton,
    chosen: glib::SignalHandlerId,
    /// What tells it apart.
    detail: String,
}

type Choose = Rc<dyn Fn(OwnChange)>;

/// Show over `parent` what may be chosen for `entry` alone, the rest being as
/// `choices` say. `choose` changes it and `share` gives the same to `others`,
/// the number of videos that take it.
pub fn show(
    parent: &impl IsA<gtk::Widget>,
    entry: &QueueEntry,
    choices: &Choices,
    presets: Vec<Rc<Listed>>,
    others: usize,
    choose: impl Fn(OwnChange) + 'static,
    share: impl Fn() + 'static,
) {
    let choose: Choose = Rc::new(choose);
    let title = entry.state().title();
    let dialog = Dialog::builder(Some(parent))
        .title(&title)
        .content_width(800)
        .content_height(640)
        .build();
    let page = BigDialogPage::scrolled();
    page.header()
        .set_title_widget(Some(&adw::WindowTitle::new(&title, "")));

    let widgets = Rc::new(Widgets::new(entry, choices, presets, &choose));
    let halves = gtk::Box::builder().spacing(24).homogeneous(true).build();
    halves.append(&widgets.picture_half(&dialog, entry, &choose));
    if widgets.sounds.is_some() || widgets.subtitles.is_some() {
        halves.append(&widgets.track_half());
    }
    page.content().append(&halves);
    page.root().add_bottom_bar(&foot(&dialog, others, share));
    dialog.set_child(Some(page.root()));

    let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        LEAST_BESIDE,
        adw::LengthUnit::Sp,
    ));
    let under = gtk::Orientation::Vertical.to_value();
    narrow.add_setter(&halves, "orientation", Some(&under));
    narrow.add_setter(&halves, "homogeneous", Some(&false.to_value()));
    // Libadwaita asks for the least size of what has a breakpoint.
    dialog.dialog().set_size_request(320, 240);
    big_gtk_kit::breakpoint::add(dialog.dialog(), narrow);

    widgets.show(&entry.state());
    let changed = entry.connect_changed({
        let widgets = Rc::clone(&widgets);
        move |entry| widgets.show(&entry.state())
    });
    let followed = RefCell::new(Some((entry.clone(), changed)));
    dialog.connect_closed(move |_| {
        if let Some((entry, changed)) = followed.take() {
            entry.disconnect(changed);
        }
    });
    if let Some(source) = entry.state().source().cloned() {
        let (widgets, entry) = (Rc::downgrade(&widgets), entry.clone());
        spawn_blocking_result(
            move || still_of(&source, LONGEST_STILL, &[], &Cancel::default()),
            move |texture| match (texture, widgets.upgrade()) {
                (Ok(texture), Some(widgets)) => {
                    widgets.texture.replace(Some(texture));
                    widgets.show_still(&entry.state());
                }
                (Err(problem), _) => log::debug!("no picture of the video: {problem}"),
                (Ok(_), None) => {}
            },
        );
    }
    dialog.present();
}

impl Widgets {
    fn new(
        entry: &QueueEntry,
        choices: &Choices,
        presets: Vec<Rc<Listed>>,
        choose: &Choose,
    ) -> Self {
        let state = entry.state();
        let is_joined = state.joined.is_some();
        let mut offered = vec![(None, pi18n("preset", "As for all videos"))];
        // One in use may have left the folder since.
        let used = state.own.preset.iter().cloned();
        let gone = used.filter(|used| !presets.contains(used)).collect();
        for preset in [gone, presets].concat() {
            let name = preset.name();
            offered.push((Some(preset), name));
        }
        let preset = Choice::new(&i18n("Preset"), offered, choose, |own, preset| {
            own.preset = preset;
        });

        let mut offered = vec![
            (None, pi18n("resolution", "As for all videos")),
            (Some(OwnSize::Original), i18n("Original (no change)")),
        ];
        offered.extend(SIZES.map(|((width, height), name)| {
            (Some(OwnSize::Within(width, height)), name.to_owned())
        }));
        let size = Choice::new(&i18n("Resolution"), offered, choose, |own, size| {
            own.size = size;
        });

        let mut offered = vec![
            (None, pi18n("maximum size", "As for all videos")),
            (Some(Limit::None), i18n("No limit")),
        ];
        offered.extend(TARGETS.iter().map(|target| {
            let size = names::whole_size(target.bytes);
            let name = format!("{}, {size}", names::target(target));
            (Some(Limit::Place(target)), name)
        }));
        let limit = Choice::new(&i18n("Maximum Size"), offered, choose, |own, limit| {
            own.limit = limit;
        });

        let mut offered = vec![(None, pi18n("how to fit it", "As for all videos"))];
        offered.extend(FITTINGS.map(|(fitting, _)| (Some(fitting), names::fitting(fitting))));
        let fitting = Choice::new(&i18n("How to Fit It"), offered, choose, |own, fitting| {
            own.fitting = fitting;
        });

        let trim = adw::SwitchRow::builder()
            .title(i18n("Remove Black Borders"))
            .build();
        let trimmed = trim.connect_active_notify({
            let choose = Rc::clone(choose);
            move |trim| {
                let is_trimmed = trim.is_active();
                choose(OwnChange::new(move |own| own.is_trimmed = is_trimmed));
            }
        });
        let still = gtk::Picture::builder()
            .height_request(STILL_HEIGHT)
            .can_shrink(true)
            .alternative_text(i18n("A picture of the video"))
            .css_classes(["video-picture"])
            .overflow(gtk::Overflow::Hidden)
            .build();
        Self {
            choices: choices.clone(),
            still,
            texture: RefCell::default(),
            turns: [
                picture_button(
                    "object-rotate-left-symbolic",
                    &i18n("Rotate"),
                    &i18n("Rotate Left"),
                ),
                picture_button(
                    "object-rotate-right-symbolic",
                    &i18n("Rotate"),
                    &i18n("Rotate Right"),
                ),
            ],
            mirror: {
                let mirror = gtk::ToggleButton::new();
                draw_button(&mirror, "object-flip-horizontal-symbolic", &i18n("Flip"));
                name_control(&mirror, &i18n("Flip"));
                mirror
            },
            group: adw::PreferencesGroup::builder()
                .title(i18n("Only in This Video"))
                .build(),
            preset,
            size,
            limit,
            fitting,
            trim: (trim, trimmed),
            sounds: sounds(entry, choose).filter(|_| !is_joined),
            subtitles: subtitles(entry, choose).filter(|_| !is_joined),
        }
    }

    /// The picture, what turns it, and what the video has in the place of the
    /// choices for all.
    fn picture_half(&self, dialog: &Dialog, entry: &QueueEntry, choose: &Choose) -> gtk::Box {
        let (id, is_joined) = (entry.id(), entry.state().joined.is_some());
        for (button, is_right) in self.turns.iter().zip([false, true]) {
            let (entry, choose) = (entry.clone(), Rc::clone(choose));
            button.connect_clicked(move |button| {
                let to = quarter(turned(&entry.state()), is_right);
                choose(OwnChange::new(move |own| own.turn = Some(to)));
                let priority = gtk::AccessibleAnnouncementPriority::Medium;
                announce_from_window(button, &names::turned_text(is_right), priority);
            });
        }
        let (entry, choose) = (entry.clone(), Rc::clone(choose));
        self.mirror.connect_clicked(move |_| {
            let (turn, is_mirrored) = turned(&entry.state());
            choose(OwnChange::new(move |own| {
                own.turn = Some((turn, !is_mirrored));
            }));
        });
        let buttons = gtk::Box::builder().spacing(8).homogeneous(true).build();
        for button in &self.turns {
            buttons.append(button);
        }
        buttons.append(&self.mirror);
        let more = gtk::Label::builder()
            .label(i18n(
                "To cut segments out, crop, or change the colors or the sound, use the editor.",
            ))
            .xalign(0.0)
            .wrap(true)
            .css_classes(["dimmed"])
            .build();
        let editor = gtk::Button::builder()
            .label(i18n("Open in the Editor"))
            .action_name(format!("win.{}", actions::EDIT))
            .action_target(&id.to_variant())
            .build();
        editor.connect_clicked({
            let dialog = dialog.downgrade();
            move |_| {
                if let Some(dialog) = dialog.upgrade() {
                    dialog.close();
                }
            }
        });
        for row in [
            &self.preset.row,
            &self.size.row,
            &self.limit.row,
            &self.fitting.row,
        ] {
            self.group.add(row);
        }
        self.group.add(&self.trim.0);
        // They are of one file, and the editor has those of each.
        for of_one in [
            self.still.upcast_ref::<gtk::Widget>(),
            buttons.upcast_ref(),
            self.trim.0.upcast_ref(),
        ] {
            of_one.set_visible(!is_joined);
        }
        half(&[
            self.still.upcast_ref(),
            buttons.upcast_ref(),
            more.upcast_ref(),
            editor.upcast_ref(),
            self.group.upcast_ref(),
        ])
    }

    fn track_half(&self) -> gtk::Box {
        let groups = self.sounds.iter().chain(&self.subtitles);
        let groups: Vec<_> = groups.map(|tracks| tracks.group.upcast_ref()).collect();
        half(&groups)
    }

    fn show(&self, state: &EntryState) {
        let asked = state.asked(&self.choices);
        let has_picture = asked.output.subtitles != Subtitles::Alone;
        let is_encoded = has_picture && !matches!(asked.output.picture, Picture::Kept);
        self.show_still(state);
        for button in &self.turns {
            button.set_sensitive(has_picture);
        }
        self.mirror.set_sensitive(has_picture);
        self.mirror.set_active(turned(state).1);
        let copied = has_picture && !is_encoded;
        let copied = copied.then(|| {
            i18n("Fast Copy keeps the picture as it is. Changes other than turning and cutting encode it again.")
        });
        self.group.set_description(copied.as_deref());

        let own = &state.own;
        let left_out = own.left_out(state.edits.as_ref());
        self.preset.show(&own.preset, has_picture);
        self.size.show(&own.size, is_encoded);
        self.limit.show(&own.limit, has_picture);
        let is_limited = has_picture && asked.output.limit.is_some();
        self.fitting.show(&own.fitting, is_limited);
        let borders = borders(state);
        let has_borders = borders.is_ok();
        let (trim, chosen) = &self.trim;
        // Off where there is nothing to remove, whatever was chosen.
        trim.block_signal(chosen);
        trim.set_active(own.is_trimmed && has_borders);
        trim.unblock_signal(chosen);
        trim.set_sensitive(has_picture && has_borders);
        trim.set_subtitle(&borders.unwrap_or_else(|reason| reason));

        if let Some(sounds) = &self.sounds {
            sounds.show(left_out, |_| match asked.output.sound {
                _ if !has_picture => Err(i18n("Only the subtitles are extracted")),
                Sound::None => Err(i18n("The sound is off for all videos")),
                Sound::Kept | Sound::Encoded(_) => Ok(()),
            });
        }
        if let (Some(subtitles), Some(source)) = (&self.subtitles, state.source()) {
            subtitles.show(left_out, |stream| {
                let track = (source.subtitles().iter()).find(|track| track.stream == stream);
                track.map_or(Ok(()), |track| goes_along(track.is_text(), &asked))
            });
        }
    }

    fn show_still(&self, state: &EntryState) {
        let texture = self.texture.borrow();
        let source = state.source();
        let still = texture.as_ref().zip(source).and_then(|(texture, source)| {
            let asked = state.asked(&self.choices);
            let turned = (asked.clip.turn, asked.clip.is_mirrored);
            still(texture, source.size(), asked.clip.crop, turned)
        });
        self.still.set_paintable(still.as_ref());
    }
}

impl<T: Clone + PartialEq + 'static> Choice<T> {
    /// A row for one of `offered`, each with its name, which `set` chooses.
    fn new(
        title: &str,
        offered: Vec<(T, String)>,
        choose: &Choose,
        set: fn(&mut OwnChoices, T),
    ) -> Self {
        let (values, names): (Vec<_>, Vec<_>) = offered.into_iter().unzip();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        let row = choice_row(title, &names);
        let values: Rc<[T]> = values.into();
        let chosen = row.connect_selected_notify({
            let (values, choose) = (Rc::clone(&values), Rc::clone(choose));
            move |row| {
                if let Some(value) = values.get(row.selected() as usize).cloned() {
                    choose(OwnChange::new(move |own| set(own, value.clone())));
                }
            }
        });
        Self {
            row,
            values,
            chosen,
        }
    }

    fn show(&self, value: &T, applies: bool) {
        let place = (0..).zip(&*self.values).find(|(_, other)| *other == value);
        if let Some((place, _)) = place {
            self.row.block_signal(&self.chosen);
            self.row.set_selected(place);
            self.row.unblock_signal(&self.chosen);
        }
        self.row.set_sensitive(applies);
    }
}

impl Tracks {
    /// `tracks` of `entry`, each with its stream, its name and what tells it
    /// apart.
    fn new(
        title: &str,
        tracks: Vec<(u32, String, String)>,
        entry: &QueueEntry,
        choose: &Choose,
    ) -> Option<Self> {
        if tracks.is_empty() {
            return None;
        }
        let group = adw::PreferencesGroup::builder().title(title).build();
        let row_of = |(stream, name, detail): (u32, String, String)| {
            let check = gtk::CheckButton::builder()
                .active(true)
                .valign(gtk::Align::Center)
                .build();
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(&name)
                .subtitle(&detail)
                .activatable_widget(&check)
                .build();
            row.add_prefix(&check);
            let (entry, choose) = (entry.clone(), Rc::clone(choose));
            let chosen = check.connect_toggled(move |check| {
                let state = entry.state();
                let mut left_out = state.own.left_out(state.edits.as_ref()).clone();
                drop(state);
                if check.is_active() {
                    left_out.remove(&stream);
                } else {
                    left_out.insert(stream);
                }
                choose(OwnChange::new(move |own| {
                    own.left_out = Some(left_out.clone());
                }));
            });
            group.add(&row);
            Track {
                stream,
                row,
                check,
                chosen,
                detail,
            }
        };
        let rows = tracks.into_iter().map(row_of).collect();
        Some(Self { group, rows })
    }

    /// Check those that go along. `applies` says why one cannot.
    fn show(&self, left_out: &BTreeSet<u32>, applies: impl Fn(u32) -> Result<(), String>) {
        for track in &self.rows {
            let applies = applies(track.stream);
            let goes = applies.is_ok() && !left_out.contains(&track.stream);
            // One that cannot go is not left out by the person.
            track.check.block_signal(&track.chosen);
            track.check.set_active(goes);
            track.check.unblock_signal(&track.chosen);
            track.row.set_sensitive(applies.is_ok());
            let reason = applies.err();
            track
                .row
                .set_subtitle(reason.as_deref().unwrap_or(&track.detail));
        }
    }
}

fn sounds(entry: &QueueEntry, choose: &Choose) -> Option<Tracks> {
    let sounds = entry.state().source()?.sounds();
    let named = sounds.iter().zip(names::sound_names(&sounds));
    let tracks = named.map(|(track, (name, detail))| (track.stream, name, detail));
    Tracks::new(&i18n("Sounds"), tracks.collect(), entry, choose)
}

fn subtitles(entry: &QueueEntry, choose: &Choose) -> Option<Tracks> {
    let state = entry.state();
    let subtitles = state.source()?.subtitles();
    let tracks = (1_usize..).zip(subtitles).map(|(number, track)| {
        let detail = track
            .is_forced
            .then(|| i18n("Only for what is said in another language"));
        let name = language_name(&track.language).unwrap_or_else(|| names::numbered(number));
        (track.stream, name, detail.unwrap_or_default())
    });
    Tracks::new(&i18n("Subtitles"), tracks.collect(), entry, choose)
}

/// Whether a subtitle has a place in what is `asked`, or why not.
fn goes_along(is_text: bool, asked: &VideoEntry) -> Result<(), String> {
    match asked.output.subtitles {
        Subtitles::None => Err(i18n("Subtitles are off for all videos")),
        _ if is_text => Ok(()),
        Subtitles::Inside if asked.output.format == VideoFormat::Mkv => Ok(()),
        Subtitles::Inside => Err(i18n("Only fits in an MKV file")),
        Subtitles::Beside | Subtitles::Alone => Err(i18n("It is a picture and cannot become text")),
    }
}

fn turned(state: &EntryState) -> (Turn, bool) {
    state.own.turned(state.edits.as_ref())
}

/// What the borders are, or why there is nothing to remove.
fn borders(state: &EntryState) -> Result<String, String> {
    if state
        .edits
        .as_ref()
        .is_some_and(|edits| edits.crop.is_some())
    {
        return Err(i18n("Its picture was already cropped"));
    }
    match (&state.inside, state.source()) {
        (Some(Ok(Some(inside))), Some(source)) => {
            let size = (inside.width, inside.height);
            Ok(i18n("From {before} to {after}")
                .replace("{before}", &names::in_pixels(source.size()))
                .replace("{after}", &names::in_pixels(size)))
        }
        (Some(Ok(_)), _) => Err(i18n("This video has none")),
        (Some(Err(problem)), _) => Err(problem.to_string()),
        (None, _) => Err(i18n("Looking for them…")),
    }
}

/// `texture`, a picture of `size` pixels, cut, turned and mirrored.
#[must_use]
pub fn still(
    texture: &gdk::Texture,
    size: (u32, u32),
    crop: Option<Crop>,
    (turn, is_mirrored): (Turn, bool),
) -> Option<gdk::Paintable> {
    let (width, height) = (texture.width() as f32, texture.height() as f32);
    let whole = graphene::Rect::new(0.0, 0.0, width, height);
    let part = crop.map_or(whole, |crop| {
        let across = width / size.0.max(1) as f32;
        let down = height / size.1.max(1) as f32;
        graphene::Rect::new(
            crop.left as f32 * across,
            crop.top as f32 * down,
            crop.width as f32 * across,
            crop.height as f32 * down,
        )
    });
    let (angle, is_lying) = match turn {
        Turn::None => (0.0, false),
        Turn::Right => (90.0, true),
        Turn::Half => (180.0, false),
        Turn::Left => (270.0, true),
    };
    let shown = if is_lying {
        graphene::Size::new(part.height(), part.width())
    } else {
        graphene::Size::new(part.width(), part.height())
    };
    let center = part.center();
    let snapshot = gtk::Snapshot::new();
    snapshot.translate(&graphene::Point::new(
        shown.width() / 2.0,
        shown.height() / 2.0,
    ));
    if is_mirrored {
        snapshot.scale(-1.0, 1.0);
    }
    snapshot.rotate(angle);
    snapshot.translate(&graphene::Point::new(-center.x(), -center.y()));
    snapshot.push_clip(&part);
    snapshot.append_scaled_texture(texture, gsk::ScalingFilter::Trilinear, &whole);
    snapshot.pop();
    snapshot.to_paintable(Some(&shown))
}

fn picture_button(icon: &str, label: &str, name: &str) -> gtk::Button {
    let button = gtk::Button::new();
    draw_button(&button, icon, label);
    name_control(&button, name);
    button
}

fn draw_button(button: &impl IsA<gtk::Button>, icon: &str, label: &str) {
    let content = adw::ButtonContent::builder()
        .icon_name(icon)
        .label(label)
        .can_shrink(true)
        .build();
    button.set_child(Some(&content));
}

fn half(parts: &[&gtk::Widget]) -> gtk::Box {
    let half = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(16)
        .build();
    for part in parts {
        half.append(*part);
    }
    half
}

/// The buttons under it all, and what giving the same to `others` did.
fn foot(dialog: &Dialog, others: usize, share: impl Fn() + 'static) -> adw::WrapBox {
    let line = adw::WrapBox::builder()
        .child_spacing(12)
        .line_spacing(8)
        .justify(adw::JustifyMode::Spread)
        .justify_last_line(true)
        .build();
    if others > 0 {
        let said = told();
        let button = gtk::Button::with_label(&i18n("Use on the Other Videos"));
        button.connect_clicked({
            let said = said.downgrade();
            move |_| {
                share();
                let text = ni18n(
                    "{count} other video gets the same. Its sounds and subtitles stay as they were.",
                    "{count} other videos get the same. Their sounds and subtitles stay as they were.",
                    others as u64,
                );
                say(&said, &text.replace("{count}", &others.to_string()));
            }
        });
        line.append(&button);
        line.append(&said);
    }
    let done = gtk::Button::builder()
        .label(i18n("Done"))
        .halign(gtk::Align::End)
        .hexpand(others == 0)
        .css_classes(["suggested-action"])
        .build();
    done.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        }
    });
    line.append(&done);
    line.add_css_class("queue-foot");
    line
}
