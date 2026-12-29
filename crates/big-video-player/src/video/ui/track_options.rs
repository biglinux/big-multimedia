//! The subtitle and audio options dialogs: the look of the subtitles, the
//! equalizer, and putting subtitles or sound in step with the picture.

mod color_choices;
mod subtitle_look_page;
mod subtitle_preview;
mod subtitle_style;
mod sync_ruler;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};

use big_media_components::text::decimal_text;
use big_media_data::i18n::i18n;
use big_media_data::settings::{Settings, keys};
use big_media_runtime::player::mpv_backend::MpvBackend;
use big_relm4_components::layout::dialog_page::BigDialogPage;
use sync_ruler::{RulerScale, SyncRuler};

pub(crate) use subtitle_style::apply_saved as apply_saved_subtitle_style;

/// How long the dialog stays out of the way after the ruler last moved.
const PEEK_SETTLE: Duration = Duration::from_millis(900);
const DIALOG_WIDTH: i32 = 720;
/// Both dialogs' page switcher, its pages equally wide.
const SWITCHER_WIDTH: i32 = 280;
/// The audio options' height; shorter windows scroll its pages.
const AUDIO_DIALOG_HEIGHT: i32 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubtitlePage {
    Style,
    Sync,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioPage {
    Equalizer,
    Sync,
}

/// The subtitle options over `parent`'s window, the preview on `video` and
/// the style tiles on `still`; `on_change` hears every change. Returns the
/// speech steps and the dialog, whose `connect_closed` hears this opening
/// alone (the dialog is reused).
pub(crate) fn present_subtitle_options(
    parent: &gtk::Widget,
    mpv: &Arc<MpvBackend>,
    settings: &Settings,
    video: Option<gdk::Paintable>,
    still: Option<gdk::Paintable>,
    page: SubtitlePage,
    on_change: Rc<dyn Fn()>,
) -> (SpeechSteps, big_gtk_kit::dialog::Dialog) {
    let frame = OptionsFrame::new();
    let style = subtitle_look_page::page(settings, mpv, video, still, Rc::clone(&on_change));
    frame
        .stack
        .add_titled(&style, Some("style"), &i18n("Style"));
    let steps = SpeechSteps::default();
    let sync = sync_page(&SUBTITLE_SYNC, mpv, &frame.peek, Some(&steps), on_change);
    frame.stack.add_titled(&sync, Some("sync"), &i18n("Sync"));
    frame.stack.set_visible_child_name(match page {
        SubtitlePage::Style => "style",
        SubtitlePage::Sync => "sync",
    });
    // The preview shows the style; mpv's own line on the video under it
    // would show it twice. Sync is judged on the real subtitles.
    let show_real = glib::clone!(
        #[strong]
        mpv,
        move |stack: &gtk::Stack| {
            mpv.set_sub_visibility(stack.visible_child_name().as_deref() != Some("style"));
        }
    );
    show_real(&frame.stack);
    frame.stack.connect_visible_child_name_notify(show_real);
    let dialog = frame.present(parent, &i18n("Subtitle Options"), 600);
    steps.refresh(mpv);
    // Stepping reaches only the lines already read from the video.
    let readahead = settings.get_double(keys::DEMUXER_READAHEAD_SECS);
    mpv.set_demuxer_readahead_secs(readahead.max(MpvBackend::SUB_DELAY_LIMIT_SECONDS));
    let mpv = Arc::clone(mpv);
    // leak-guard: allow(closed-unparent) This is AdwDialog, not GtkPopover.
    dialog.connect_closed(move |_| {
        mpv.set_sub_visibility(true);
        mpv.set_demuxer_readahead_secs(readahead);
    });
    (steps, dialog)
}

/// The audio options over `parent`'s window; `on_change` hears every change.
pub(crate) fn present_audio_options(
    parent: &gtk::Widget,
    mpv: &Arc<MpvBackend>,
    settings: &Settings,
    page: AudioPage,
    on_change: Rc<dyn Fn()>,
) {
    let frame = OptionsFrame::new();
    let equalizer = big_media_runtime::audio_effects::create_equalizer_content(
        settings,
        Some(Arc::clone(mpv)),
        Some(Rc::clone(&on_change)),
    );
    frame.stack.add_titled(
        &scrolling(&equalizer),
        Some("equalizer"),
        &i18n("Equalizer"),
    );
    let sync = sync_page(&AUDIO_SYNC, mpv, &frame.peek, None, on_change);
    frame.stack.add_titled(&sync, Some("sync"), &i18n("Sync"));
    frame.stack.set_visible_child_name(match page {
        AudioPage::Equalizer => "equalizer",
        AudioPage::Sync => "sync",
    });
    frame.present(parent, &i18n("Equalizer and Sync"), AUDIO_DIALOG_HEIGHT);
}

/// `page` in a scroller, so a short window scrolls it instead of cutting
/// the dialog.
fn scrolling(page: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .child(page)
        .build()
}

/// A dialog whose header switches between pages, and which steps aside
/// while a sync ruler moves.
struct OptionsFrame {
    page: BigDialogPage,
    stack: gtk::Stack,
    peek: Rc<Peek>,
}

impl OptionsFrame {
    fn new() -> Self {
        let page = BigDialogPage::edge_to_edge();
        page.header().add_css_class("peek-hide");
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .vexpand(true)
            .build();
        page.content().append(&stack);
        Self {
            page,
            stack,
            peek: Rc::new(Peek::default()),
        }
    }

    /// Show it on `parent`'s window, `height` tall (-1: as tall as needed).
    fn present(
        self,
        parent: &gtk::Widget,
        title: &str,
        height: i32,
    ) -> big_gtk_kit::dialog::Dialog {
        let switcher = big_gtk_kit::view_switcher::toggles_for(&self.stack, false);
        switcher.set_homogeneous(true);
        switcher.set_width_request(SWITCHER_WIDTH);
        self.page.header().set_title_widget(Some(&switcher));
        let dialog = big_gtk_kit::dialog::Dialog::builder(Some(parent))
            .title(title)
            .content_width(DIALOG_WIDTH)
            .content_height(height)
            .child(self.page.root())
            .build();
        dialog.add_css_class("track-options");
        self.peek.dialog.set(Some(dialog.dialog()));

        // The dialog takes the keyboard from the player; Space on the sync
        // ruler, on a step waiting for the video, or with nothing focused,
        // still plays and pauses.
        let keys = gtk::EventControllerKey::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let player = parent.downgrade();
        let sheet = dialog.dialog().downgrade();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let for_player = sheet
                .upgrade()
                .and_then(|sheet| sheet.focus())
                .is_none_or(|focus| focus.is::<SyncRuler>() || is_waiting_step(&focus));
            if key == gdk::Key::space
                && modifiers.is_empty()
                && for_player
                && let Some(player) = player.upgrade()
            {
                let _ = player.activate_action("win.play-pause", None);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        dialog.add_controller(keys);
        let peek = Rc::clone(&self.peek);
        // leak-guard: allow(closed-unparent) This is AdwDialog, not GtkPopover.
        dialog.connect_closed(move |_| peek.settle.cancel());
        dialog.present();
        dialog
    }
}

/// A row whose button is off, so that Space on it would do nothing.
fn is_waiting_step(focus: &gtk::Widget) -> bool {
    focus
        .downcast_ref::<adw::ActionRow>()
        .and_then(ActionRowExt::activatable_widget)
        .is_some_and(|button| !button.is_sensitive())
}

/// While a ruler moves, the dialog drops its dimming and hides all but the
/// ruler's card, so the video and its subtitles show through.
#[derive(Default)]
struct Peek {
    dialog: glib::WeakRef<adw::Dialog>,
    settle: big_gtk_kit::timer::OnceTimer,
    dragging: Cell<bool>,
}

impl Peek {
    fn set_shown(&self, stepped_aside: bool) {
        if let Some(dialog) = self.dialog.upgrade() {
            if stepped_aside {
                dialog.add_css_class("peek");
            } else {
                dialog.remove_css_class("peek");
            }
        }
    }

    /// The ruler moved: step aside, and come back once it rests.
    fn nudge(self: &Rc<Self>) {
        self.set_shown(true);
        if !self.dragging.get() {
            self.settle_later();
        }
    }

    fn drag(self: &Rc<Self>, dragging: bool) {
        self.dragging.set(dragging);
        if dragging {
            self.settle.cancel();
            self.set_shown(true);
        } else {
            self.settle_later();
        }
    }

    fn settle_later(self: &Rc<Self>) {
        let peek = Rc::downgrade(self);
        self.settle.arm(PEEK_SETTLE, move || {
            if let Some(peek) = peek.upgrade() {
                peek.set_shown(false);
            }
        });
    }
}

/// What a sync page sets and how it says it.
struct SyncKind {
    /// The ruler's accessible name.
    label: fn() -> String,
    scale: RulerScale,
    read: fn(&MpvBackend) -> f64,
    write: fn(&MpvBackend, f64),
    /// The delay in words: "Sound 0.25 s late".
    describe: fn(f64) -> String,
    /// The note under the card.
    note: fn() -> String,
}

const SUBTITLE_SYNC: SyncKind = SyncKind {
    label: || i18n("Subtitle delay"),
    scale: RulerScale {
        limit: MpvBackend::SUB_DELAY_LIMIT_SECONDS,
        step: 0.1,
        span: 2.0,
        every: 5,
        digits: 1,
    },
    read: MpvBackend::sub_delay,
    write: MpvBackend::set_sub_delay,
    describe: |delay| {
        let seconds = decimal_text(delay.abs(), 1);
        if delay.abs() < 0.05 {
            i18n("Subtitles on time")
        } else if delay > 0.0 {
            i18n("Subtitles {seconds} s late").replace("{seconds}", &seconds)
        } else {
            i18n("Subtitles {seconds} s early").replace("{seconds}", &seconds)
        }
    },
    note: || i18n("For this video only. While you adjust, the video shows through."),
};

const AUDIO_SYNC: SyncKind = SyncKind {
    label: || i18n("Sound delay"),
    scale: RulerScale {
        limit: MpvBackend::AUDIO_DELAY_LIMIT_SECONDS,
        step: 0.05,
        span: 1.0,
        every: 5,
        digits: 2,
    },
    read: MpvBackend::audio_delay,
    write: MpvBackend::set_audio_delay,
    describe: |delay| {
        let seconds = decimal_text(delay.abs(), 2);
        if delay.abs() < 0.025 {
            i18n("Sound on time")
        } else if delay > 0.0 {
            i18n("Sound {seconds} s late").replace("{seconds}", &seconds)
        } else {
            i18n("Sound {seconds} s early").replace("{seconds}", &seconds)
        }
    },
    note: || {
        i18n(
            "Watch the lips of whoever speaks while you adjust: the video shows through. For this video only.",
        )
    },
};

/// A dialog page's column: the dialog's margins, groups 24 pixels apart.
fn page_box() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_start(24)
        .margin_end(24)
        .margin_top(16)
        .margin_bottom(24)
        .build()
}

/// The delay as a signed number of seconds: "+0,25 s".
fn readout(delay: f64, digits: usize) -> String {
    let sign = if delay > 0.0 && decimal_text(delay, digits) != decimal_text(0.0, digits) {
        "+"
    } else if delay < 0.0 && decimal_text(-delay, digits) != decimal_text(0.0, digits) {
        "−"
    } else {
        ""
    };
    i18n("{delay} s").replace(
        "{delay}",
        &format!("{sign}{}", decimal_text(delay.abs(), digits)),
    )
}

/// The card at the top of a sync page: the delay in numbers and words, the
/// ruler, and a reset once it moved.
struct SyncCard {
    root: gtk::Box,
    number: gtk::Label,
    sentence: gtk::Label,
    ruler: SyncRuler,
    reset: gtk::Button,
}

impl SyncCard {
    fn new(kind: &'static SyncKind, start: f64) -> Self {
        let number = gtk::Label::builder()
            .css_classes(["title-1", "numeric"])
            .build();
        let sentence = gtk::Label::builder().css_classes(["dimmed"]).build();
        let ruler = SyncRuler::new(&(kind.label)(), kind.scale, start, kind.describe);
        let readout = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .build();
        readout.append(&number);
        readout.append(&sentence);
        let ends = gtk::Box::builder()
            .css_classes(["caption", "dimmed"])
            .build();
        ends.append(
            &gtk::Label::builder()
                .label(i18n("Earlier"))
                .hexpand(true)
                .xalign(0.0)
                .build(),
        );
        ends.append(
            &gtk::Label::builder()
                .label(i18n("Later"))
                .xalign(1.0)
                .build(),
        );
        let reset = gtk::Button::builder()
            .label(i18n("Reset"))
            .css_classes(["flat"])
            .build();
        // As tall with Reset as without, so the card does not jump.
        let foot = gtk::Box::builder().spacing(12).height_request(34).build();
        foot.append(
            &gtk::Label::builder()
                .label(i18n(
                    "Drag toward Earlier or Later, scroll, or use the arrow keys",
                ))
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .css_classes(["caption", "dimmed"])
                .build(),
        );
        foot.append(&reset);
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .css_classes(["card", "sync-card"])
            .build();
        for part in [
            readout.upcast_ref::<gtk::Widget>(),
            ruler.upcast_ref(),
            ends.upcast_ref(),
            foot.upcast_ref(),
        ] {
            root.append(part);
        }
        Self {
            root,
            number,
            sentence,
            ruler,
            reset,
        }
    }

    /// A function that shows `delay` in the card's words.
    fn shower(&self, kind: &'static SyncKind) -> impl Fn(f64) + Clone + 'static {
        let (number, sentence, reset) = (
            self.number.downgrade(),
            self.sentence.downgrade(),
            self.reset.downgrade(),
        );
        move |delay| {
            if let (Some(number), Some(sentence), Some(reset)) =
                (number.upgrade(), sentence.upgrade(), reset.upgrade())
            {
                number.set_label(&readout(delay, kind.scale.digits));
                sentence.set_label(&(kind.describe)(delay));
                reset.set_visible(delay.abs() > kind.scale.step / 2.0);
            }
        }
    }
}

/// The rows that step the subtitles by ear, which only works while the
/// video plays.
#[derive(Clone, Default)]
pub(crate) struct SpeechSteps(Rc<std::cell::RefCell<Vec<glib::WeakRef<adw::ActionRow>>>>);

impl SpeechSteps {
    /// Offer the steps while the video plays with subtitles; else say why they
    /// wait.
    pub(crate) fn refresh(&self, mpv: &MpvBackend) {
        let rows: Vec<adw::ActionRow> = self
            .0
            .borrow()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .collect();
        if rows.is_empty() {
            return;
        }
        let (subtitle, offered) = if mpv.subtitle_track() < 0 {
            (i18n("No subtitles are shown on this video"), false)
        } else if mpv.is_paused() {
            (i18n("Press Space to play the video first"), false)
        } else {
            (i18n("Click when you hear the line"), true)
        };
        for row in rows {
            row.set_subtitle(&subtitle);
            if let Some(button) = row.activatable_widget() {
                button.set_sensitive(offered);
            }
        }
    }
}

/// Stepping the subtitles to the next or previous line, timed by ear;
/// `stepped` runs after each step.
fn speech_group(
    mpv: &Arc<MpvBackend>,
    steps: &SpeechSteps,
    stepped: impl Fn() + Clone + 'static,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Fix It by the Speech"))
        .build();
    for (title, button_label, skip) in [
        (
            i18n("The subtitle comes after the speech"),
            i18n("Show the Next Line Now"),
            1,
        ),
        (
            i18n("The subtitle comes before the speech"),
            i18n("Repeat the Last Line Now"),
            -1,
        ),
    ] {
        let button = gtk::Button::builder()
            .label(button_label)
            .valign(gtk::Align::Center)
            .build();
        let row = adw::ActionRow::builder()
            .title(title)
            .activatable_widget(&button)
            .build();
        row.add_suffix(&button);
        steps.0.borrow_mut().push(row.downgrade());
        let mpv = Arc::clone(mpv);
        let stepped = stepped.clone();
        let told = row.downgrade();
        button.connect_clicked(move |_| {
            let found = mpv.sub_step(skip);
            if let Some(row) = told.upgrade() {
                row.set_subtitle(&if found {
                    i18n("Click when you hear the line")
                } else {
                    i18n("No line was found close to this point")
                });
            }
            stepped();
        });
        group.add(&row);
    }
    group
}

/// What sits under the card, hidden while the ruler moves: stepping by
/// the speech where offered, and the page's note.
fn sync_help(
    mpv: &Arc<MpvBackend>,
    kind: &SyncKind,
    steps: Option<&SpeechSteps>,
    stepped: impl Fn() + Clone + 'static,
) -> gtk::Box {
    let help = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .css_classes(["peek-hide"])
        .build();
    if let Some(steps) = steps {
        help.append(&speech_group(mpv, steps, stepped));
    }
    help.append(
        &gtk::Label::builder()
            .label((kind.note)())
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dimmed"])
            .build(),
    );
    help
}

/// A sync page: the card, then what helps set the delay.
fn sync_page(
    kind: &'static SyncKind,
    mpv: &Arc<MpvBackend>,
    peek: &Rc<Peek>,
    steps: Option<&SpeechSteps>,
    on_change: Rc<dyn Fn()>,
) -> gtk::Widget {
    let card = SyncCard::new(kind, (kind.read)(mpv));
    let show = card.shower(kind);
    show(card.ruler.value());
    card.ruler.connect_changed({
        let (mpv, peek, show, on_change) = (
            Arc::clone(mpv),
            Rc::clone(peek),
            show.clone(),
            Rc::clone(&on_change),
        );
        move |delay| {
            (kind.write)(&mpv, delay);
            show(delay);
            peek.nudge();
            on_change();
        }
    });
    card.ruler.connect_dragging({
        let peek = Rc::clone(peek);
        move |dragging| peek.drag(dragging)
    });
    // After a reset or a subtitle step, mpv holds the new delay.
    let from_player = {
        let (mpv, ruler) = (Arc::clone(mpv), card.ruler.downgrade());
        move || {
            if let Some(ruler) = ruler.upgrade() {
                ruler.show_value((kind.read)(&mpv));
                show(ruler.value());
            }
            on_change();
        }
    };
    card.reset.connect_clicked({
        let (mpv, from_player, ruler) =
            (Arc::clone(mpv), from_player.clone(), card.ruler.downgrade());
        move |_| {
            // Reset hides once it has done its work: the keys go to the ruler
            // first, or they would fall to the page.
            if let Some(ruler) = ruler.upgrade() {
                ruler.grab_focus();
            }
            (kind.write)(&mpv, 0.0);
            from_player();
        }
    });

    let page = page_box();
    page.append(&card.root);
    page.append(&sync_help(mpv, kind, steps, from_player));
    // Shown, the page hands the keys to its ruler.
    let ruler = card.ruler.downgrade();
    page.connect_map(move |_| {
        if let Some(ruler) = ruler.upgrade() {
            ruler.grab_focus();
        }
    });
    scrolling(&page).upcast()
}

#[cfg(test)]
mod tests {
    use super::{AUDIO_SYNC, SUBTITLE_SYNC, readout};

    #[test]
    fn readout_signs_delay() {
        assert_eq!(readout(0.25, 2), "+0.25 s");
        assert_eq!(readout(-0.3, 1), "−0.3 s");
        assert_eq!(readout(0.0, 1), "0.0 s");
        // A delay that rounds to zero is not shown as signed.
        assert_eq!(readout(-0.004, 2), "0.00 s");
    }

    #[test]
    fn delay_said_in_words() {
        assert_eq!((SUBTITLE_SYNC.describe)(0.0), "Subtitles on time");
        assert_eq!((SUBTITLE_SYNC.describe)(0.3), "Subtitles 0.3 s late");
        assert_eq!((AUDIO_SYNC.describe)(-0.25), "Sound 0.25 s early");
    }
}
