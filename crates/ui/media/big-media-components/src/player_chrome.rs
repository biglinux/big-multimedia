//! Player-UI chrome helpers shared across media-player front-ends: off-thread
//! task spawn and the volume/speed/voice hover popovers.
//!
//! They live here so reusable player panels (`big-player-ui`) can use them
//! without depending on the engine runtime. i18n routes through the crate
//! translator hook ([`crate::text::text`]).

use gtk::glib;
use gtk::prelude::*;

use crate::text::{short_decimal_text, text as i18n};
use big_media_widgets::feedback::hover_popover::{
    build_vertical_popover_shell, next_cyclic_preset,
};
use big_media_widgets::input::scale_trough::{
    update_scale_trough, voice_trough_color, volume_trough_color,
};
use big_relm4_components::input::scale_popover::{
    BigVerticalScalePopoverSpec, vertical_scale_popover,
};

pub use big_media_widgets::feedback::hover_popover::{
    setup_exclusive_hover_popover_group, setup_hover_controller_exclusive,
};

const PLAYER_SCALE_HEIGHT_REQUEST: i32 = 200;
/// Above the players' own sheets (the video player's theme is USER + 1).
const STYLE_PRIORITY: u32 = gtk::STYLE_PROVIDER_PRIORITY_USER + 2;
const VOLUME_MINIMUM_PERCENT: f64 = 0.0;
const VOLUME_STEP_PERCENT: f64 = 1.0;
/// One mouse-wheel notch over the volume control, or one press of − or +.
const VOLUME_NUDGE_PERCENT: f64 = 5.0;
const VOLUME_REFERENCE_MARK_PERCENT: f64 = 100.0;
const SPEED_MINIMUM_MULTIPLIER: f64 = 0.25;
const SPEED_MAXIMUM_MULTIPLIER: f64 = 4.0;
const SPEED_STEP_MULTIPLIER: f64 = 0.25;
const SPEED_INITIAL_MULTIPLIER: f64 = 1.0;
const SPEED_REFERENCE_MARK_MULTIPLIER: f64 = 1.0;
const SPEED_PRESET_EPSILON: f64 = 0.01;
const VOICE_SHELL_SPACING: i32 = 2;
const VOICE_MINIMUM_PERCENT: f64 = 0.0;
const VOICE_MAXIMUM_PERCENT: f64 = 100.0;
const VOICE_STEP_PERCENT: f64 = 1.0;
/// One mouse-wheel notch over the voice control.
const VOICE_SCROLL_PERCENT: f64 = 5.0;
const VOICE_REFERENCE_MARK_PERCENT: f64 = 50.0;
const VOICE_PRESET_EPSILON: f64 = 0.5;

pub use big_relm4_components::task::spawn_blocking_result;

/// Cycled by clicking the speed button while popover is open.
const SPEED_PRESETS: &[f64] = &[1.0, 1.25, 1.50, 1.75, 2.0];

/// Cycled by clicking the voice button while popover is open.
const VOICE_PRESETS: &[f64] = &[0.0, 50.0, 70.0, 80.0, 90.0, 100.0];

/// Volume sliders built so far, which numbers the style class of the next.
static VOLUME_SCALES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Trough gradient (accent → warning → error) wired internally; caller wires
/// `value-changed` for mpv/settings/mute. `title` heads the popover and
/// `scale_label` names its slider. The button under the slider says Mute in
/// words, for a finger, whose tap on the speaker only opens this popover;
/// caller wires its click and [`name_mute_button`].
#[must_use]
pub fn build_volume_popover(
    parent: &gtk::Box,
    title: String,
    scale_label: String,
    maximum_volume_percent: f64,
    initial_volume_percent: f64,
) -> (gtk::Popover, gtk::Scale, gtk::Button) {
    let (popover, scale) = vertical_scale_popover(
        parent,
        BigVerticalScalePopoverSpec::new(title, scale_label)
            .range(
                VOLUME_MINIMUM_PERCENT,
                maximum_volume_percent,
                VOLUME_STEP_PERCENT,
            )
            .initial(initial_volume_percent)
            .height_request(PLAYER_SCALE_HEIGHT_REQUEST),
    );
    scale.add_css_class("volume-scale");
    scale.add_mark(
        VOLUME_REFERENCE_MARK_PERCENT,
        gtk::PositionType::Right,
        None,
    );

    // Style sheets are display-wide, and a player has a slider for its own
    // volume and one for the PC's: each colors only its own.
    let trough_class = format!(
        "volume-scale-{}",
        VOLUME_SCALES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    scale.add_css_class(&trough_class);
    let trough = big_gtk_kit::css::provider();
    let initial_color = volume_trough_color(initial_volume_percent, maximum_volume_percent);
    update_scale_trough(&trough, &trough_class, &initial_color);
    big_gtk_kit::css::add_provider_for_widget_lifetime(&scale, &trough, STYLE_PRIORITY);
    follow_volume_trough(&scale.adjustment(), trough, trough_class, initial_color);

    add_nudges(
        &popover,
        &scale,
        VOLUME_NUDGE_PERCENT,
        i18n("Volume Up"),
        i18n("Volume Down"),
    );
    scroll_moves(parent, &scale, VOLUME_NUDGE_PERCENT);
    let mute = gtk::Button::builder().css_classes(["flat"]).build();
    name_mute_button(&mute, false);
    if let Some(content) = popover.child().and_downcast::<gtk::Box>() {
        content.append(&mute);
    }
    (popover, scale, mute)
}

/// Name the button from [`build_volume_popover`] for what a press will do.
pub fn name_mute_button(button: &gtk::Button, muted: bool) {
    button.set_label(&if muted { i18n("Unmute") } else { i18n("Mute") });
}

/// Plus above the slider and minus below it, each moving it a `step`, for
/// those who would rather press than drag.
fn add_nudges(popover: &gtk::Popover, scale: &gtk::Scale, step: f64, up: String, down: String) {
    let Some(content) = popover.child().and_downcast::<gtk::Box>() else {
        return;
    };
    let nudge = |icon_name: &str, name: String, step: f64| {
        let button = big_gtk_kit::tooltip::icon_button(icon_name, &name, &["flat", "circular"]);
        button.set_halign(gtk::Align::Center);
        let scale = scale.downgrade();
        button.connect_clicked(move |_| {
            if let Some(scale) = scale.upgrade() {
                scale.set_value(scale.value() + step);
            }
        });
        button
    };
    let more = nudge("list-add-symbolic", up, step);
    let less = nudge("list-remove-symbolic", down, -step);
    content.insert_child_after(&more, scale.prev_sibling().as_ref());
    content.insert_child_after(&less, Some(scale));
}

/// Recolor `trough` when the value or the top of `adjustment` moves. The
/// provider is display-wide and reloading it restyles every widget, so it
/// reloads only when the color changes (it is constant up to 100 %).
fn follow_volume_trough(
    adjustment: &gtk::Adjustment,
    trough: gtk::CssProvider,
    trough_class: String,
    shown: String,
) {
    let shown = std::cell::RefCell::new(shown);
    let recolor = std::rc::Rc::new(move |adjustment: &gtk::Adjustment| {
        let color = volume_trough_color(adjustment.value(), adjustment.upper());
        if *shown.borrow() != color {
            update_scale_trough(&trough, &trough_class, &color);
            *shown.borrow_mut() = color;
        }
    });
    let on_value = recolor.clone();
    adjustment.connect_value_changed(move |adjustment| on_value(adjustment));
    adjustment.connect_upper_notify(move |adjustment| recolor(adjustment));
}

/// Give a scale from [`build_volume_popover`] a new top. The value is left to
/// the caller, which knows whether moving it is a request or a mirror.
pub fn set_volume_maximum(scale: &gtk::Scale, maximum_volume_percent: f64) {
    scale.adjustment().set_upper(maximum_volume_percent);
    // GtkScale places a mark only when it is added, not when the range changes.
    scale.clear_marks();
    scale.add_mark(
        VOLUME_REFERENCE_MARK_PERCENT,
        gtk::PositionType::Right,
        None,
    );
}

/// The mouse wheel over a control moves its slider a `step` a notch, up for
/// more, without opening anything: the slider in the popover already takes
/// the wheel, the control it hangs from did not.
pub fn scroll_moves(parent: &gtk::Box, scale: &gtk::Scale, step: f64) {
    // Discrete: a touchpad's stream of small deltas adds up to whole notches.
    let scroll = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
    );
    let scale = scale.downgrade();
    scroll.connect_scroll(move |_, _, dy| {
        let Some(scale) = scale.upgrade().filter(|_| dy != 0.0) else {
            return glib::Propagation::Proceed;
        };
        scale.set_value(scale.value() - dy.signum() * step);
        glib::Propagation::Stop
    });
    parent.add_controller(scroll);
}

/// The first click on `button` only keeps `popover` open, which the pointer may
/// have opened on its way there; the next ones, `advance`. From the keyboard, it
/// goes on to the `scale` in there.
fn open_then(
    button: &gtk::Button,
    popover: &gtk::Popover,
    scale: &gtk::Scale,
    advance: impl Fn() + 'static,
) {
    let was_clicked = std::rc::Rc::new(std::cell::Cell::new(false));
    popover.connect_map({
        let was_clicked = was_clicked.clone();
        move |_| was_clicked.set(false)
    });
    let (popover, scale) = (popover.clone(), scale.downgrade());
    button.connect_clicked(move |button| {
        if !popover.is_visible() {
            popover.popup();
        }
        if was_clicked.replace(true) {
            advance();
        } else if button.has_visible_focus()
            && let Some(scale) = scale.upgrade()
        {
            scale.grab_focus();
        }
    });
}

/// `speed_button` opens the popover and, clicked again while it is open, cycles
/// the presets, so a click never changes the speed out of sight. Updates
/// `speed_label` ("1,5×") and invokes `on_speed_changed`, also for a value
/// set on the returned scale.
pub fn build_speed_popover(
    parent: &gtk::Box,
    speed_button: &gtk::Button,
    speed_label: &gtk::Label,
    on_speed_changed: impl Fn(f64) + 'static,
) -> (gtk::Popover, gtk::Scale) {
    let (popover, scale) = vertical_scale_popover(
        parent,
        BigVerticalScalePopoverSpec::new(i18n("Speed"), i18n("Playback speed"))
            .range(
                SPEED_MINIMUM_MULTIPLIER,
                SPEED_MAXIMUM_MULTIPLIER,
                SPEED_STEP_MULTIPLIER,
            )
            .initial(SPEED_INITIAL_MULTIPLIER)
            .height_request(PLAYER_SCALE_HEIGHT_REQUEST),
    );
    scale.add_mark(
        SPEED_REFERENCE_MARK_MULTIPLIER,
        gtk::PositionType::Right,
        None,
    );
    add_nudges(
        &popover,
        &scale,
        SPEED_STEP_MULTIPLIER,
        i18n("Increase Speed"),
        i18n("Decrease Speed"),
    );
    scroll_moves(parent, &scale, SPEED_STEP_MULTIPLIER);

    {
        let speed_value_label = speed_label.clone();
        scale.connect_value_changed(move |scale| {
            let speed = scale.value();
            speed_value_label.set_label(&speed_label_text(speed));
            on_speed_changed(speed);
        });
    }

    // `set_value` fires the scale's `value_changed` handler, which updates the
    // label and the mpv speed.
    open_then(speed_button, &popover, &scale, {
        let scale = scale.clone();
        move || {
            if let Some(next) = next_speed_preset(scale.value()) {
                scale.set_value(next);
            }
        }
    });

    (popover, scale)
}

/// Layout: title → what it does → vertical slider → value label → Options, which
/// shows `settings` beside them until the popover closes. The trough and the
/// value label follow the slider; `parent`, the box of `voice_button` and
/// its word, stands out in the accent color while the voice is on.
/// `on_value_changed` gets the 0–100 pct, also for a value set on the slider
/// returned.
pub fn build_voice_popover(
    parent: &gtk::Box,
    voice_button: &gtk::Button,
    initial_strength_percent: f64,
    on_value_changed: impl Fn(f64) + 'static,
    settings: &impl IsA<gtk::Widget>,
) -> (gtk::Popover, gtk::Scale) {
    let (popover, column) = build_vertical_popover_shell(
        parent,
        &i18n("Reduce Background Noise"),
        VOICE_SHELL_SPACING,
    );
    column.append(
        &gtk::Label::builder()
            .label(i18n("Turns down what is not voice"))
            .css_classes(["caption", "dimmed"])
            .build(),
    );

    let scale = big_gtk_kit::slider::with_range(
        gtk::Orientation::Vertical,
        VOICE_MINIMUM_PERCENT,
        VOICE_MAXIMUM_PERCENT,
        VOICE_STEP_PERCENT,
    );
    scale.set_inverted(true);
    scale.set_size_request(-1, PLAYER_SCALE_HEIGHT_REQUEST);
    scale.set_draw_value(false);
    scale.add_css_class("voice-scale");
    scale.update_property(&[gtk::accessible::Property::Label(&i18n("Intensity"))]);
    scale.add_mark(VOICE_REFERENCE_MARK_PERCENT, gtk::PositionType::Right, None);
    scale.set_value(initial_strength_percent);
    column.append(&scale);
    scroll_moves(parent, &scale, VOICE_SCROLL_PERCENT);

    let trough = big_gtk_kit::css::provider();
    let initial_color = voice_trough_color(initial_strength_percent, VOICE_MAXIMUM_PERCENT);
    update_scale_trough(&trough, "voice-scale", &initial_color);
    let shown_color = std::cell::RefCell::new(initial_color);
    big_gtk_kit::css::add_provider_for_widget_lifetime(&scale, &trough, STYLE_PRIORITY);

    let initial_text = voice_strength_label_text(initial_strength_percent);
    let val_label = gtk::Label::new(Some(&initial_text));
    val_label.add_css_class("dimmed");
    column.append(&val_label);
    scale.update_property(&[gtk::accessible::Property::ValueText(&initial_text)]);

    big_gtk_kit::css::install(VOICE_ON_CSS, STYLE_PRIORITY);
    parent.add_css_class("voice-control");
    mark_voice_on(parent, voice_button, initial_strength_percent > 0.0);

    {
        // Weak: the popover, and so this handler, lives under `parent`, and the
        // button's own handler holds the scale.
        let voice_button = voice_button.downgrade();
        let parent = parent.downgrade();
        scale.connect_value_changed(move |scale| {
            let voice_strength = scale.value();
            let color = voice_trough_color(voice_strength, VOICE_MAXIMUM_PERCENT);
            if *shown_color.borrow() != color {
                update_scale_trough(&trough, "voice-scale", &color);
                *shown_color.borrow_mut() = color;
            }
            let text = voice_strength_label_text(voice_strength);
            val_label.set_label(&text);
            scale.update_property(&[gtk::accessible::Property::ValueText(&text)]);
            if let (Some(parent), Some(voice_button)) = (parent.upgrade(), voice_button.upgrade()) {
                mark_voice_on(&parent, &voice_button, voice_strength > 0.0);
            }
            on_value_changed(voice_strength);
        });
    }

    let options = gtk::ToggleButton::builder()
        .label(i18n("Options"))
        .halign(gtk::Align::Center)
        .margin_top(6)
        .css_classes(["voice-options"])
        .build();
    column.append(&options);
    // The settings sit beside the slider, which keeps its own column.
    let details = gtk::Box::builder().spacing(16).margin_end(12).build();
    details.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    settings.set_valign(gtk::Align::Start);
    details.append(settings);
    options
        .bind_property("active", &details, "visible")
        .sync_create()
        .build();
    let row = gtk::Box::builder().spacing(16).build();
    popover.set_child(Some(&row));
    row.append(&column);
    row.append(&details);
    popover.connect_unmap(move |_| options.set_active(false));

    open_then(voice_button, &popover, &scale, {
        let scale = scale.clone();
        move || {
            if let Some(next) = next_voice_preset(scale.value()) {
                scale.set_value(next);
            }
        }
    });

    (popover, scale)
}

/// A playback speed without trailing zeros, in the interface language's
/// decimal notation: "1", "1,5", "1,25".
#[must_use]
pub fn speed_multiplier_text(speed: f64) -> String {
    short_decimal_text(speed, 2)
}

/// The speed button's text: "1×", "1,5×".
#[must_use]
pub fn speed_label_text(speed: f64) -> String {
    format!("{}×", speed_multiplier_text(speed))
}

/// The voice control while the voice is on: the accent color behind the
/// icon and word, in the theme's color for text on the accent, ringed in the
/// warning color.
const VOICE_ON_CSS: &str = "
.voice-control { border-radius: 999px; }
.voice-control > label { margin-right: 8px; }
.voice-control > label:dir(rtl) { margin-right: 0; margin-left: 8px; }
.voice-control.voice-on {
  background-color: @accent_bg_color;
  box-shadow: inset 0 0 0 1px @warning_color;
}
.voice-control.voice-on > button,
.voice-control.voice-on > button label,
.voice-control.voice-on > label {
  color: @accent_fg_color;
  text-shadow: none;
}
.voice-control.voice-on > button:focus-visible { outline-color: @accent_fg_color; }
/* A bar's rules for its icon buttons reach into the card. */
.voice-options { min-height: 24px; padding: 5px 16px; }
";

/// The pill's fill, and for a screen reader the button's name, say whether the
/// voice is on. The name, since the description holds the keyboard hint.
fn mark_voice_on(voice_box: &gtk::Box, voice_button: &gtk::Button, on: bool) {
    let name = if on {
        i18n("Reduce Background Noise: On")
    } else {
        i18n("Reduce Background Noise: Off")
    };
    voice_button.update_property(&[gtk::accessible::Property::Label(&name)]);
    if on {
        voice_box.add_css_class("voice-on");
    } else {
        voice_box.remove_css_class("voice-on");
    }
}

/// The strength under the voice slider, "Off" at 0, where the filter stops.
fn voice_strength_label_text(strength_percent: f64) -> String {
    if strength_percent > 0.0 {
        format!("{strength_percent:.0}")
    } else {
        i18n("Off")
    }
}

fn next_speed_preset(current_speed: f64) -> Option<f64> {
    next_cyclic_preset(current_speed, SPEED_PRESETS, SPEED_PRESET_EPSILON)
}

fn next_voice_preset(current_strength_percent: f64) -> Option<f64> {
    next_cyclic_preset(
        current_strength_percent,
        VOICE_PRESETS,
        VOICE_PRESET_EPSILON,
    )
}

/// Symbolic icon of a volume control at `volume` percent. Muted and level 0
/// share the crossed-out speaker: either way nothing plays.
#[must_use]
pub fn volume_icon_name(volume: f64, muted: bool) -> &'static str {
    if muted || volume <= 0.0 {
        "audio-volume-muted-symbolic"
    } else if volume < 34.0 {
        "audio-volume-low-symbolic"
    } else if volume < 67.0 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

/// `value` as a whole percentage, the sign placed as the locale writes it.
#[must_use]
pub fn percent_text(value: f64) -> String {
    i18n("{percent}%").replace("{percent}", &format!("{value:.0}"))
}

/// Text beside a volume control at `volume` percent: the level, or "No sound"
/// while muted or at 0, so silence is said in words and not by the icon alone.
#[must_use]
pub fn volume_readout(volume: f64, muted: bool) -> String {
    if muted || volume <= 0.0 {
        i18n("No sound")
    } else {
        percent_text(volume)
    }
}

/// Hold a [`volume_readout`] label at the width of its widest text, so muting
/// does not move the controls beside it.
pub fn hold_volume_readout_width(label: &gtk::Label) {
    hold_label_width(label, || vec![i18n("No sound"), percent_text(100.0)]);
}

/// Hold `label` at the width of the widest of `texts`, the ones it changes
/// between, measured in its own font each time it is shown.
pub fn hold_label_width(label: &gtk::Label, texts: impl Fn() -> Vec<String> + 'static) {
    label.connect_map(move |label| {
        let width = texts()
            .iter()
            .map(|text| label.create_pango_layout(Some(text)).pixel_size().0)
            .max()
            .unwrap_or(-1);
        label.set_size_request(width, -1);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_readout_says_silence() {
        assert_eq!(volume_readout(80.4, false), "80%");
        assert_eq!(volume_readout(80.0, true), "No sound");
        assert_eq!(volume_readout(0.0, false), "No sound");
    }

    #[test]
    fn volume_icon_follows_level_and_mute() {
        for (volume, muted, icon) in [
            (-1.0, false, "audio-volume-muted-symbolic"),
            (0.0, false, "audio-volume-muted-symbolic"),
            (0.1, false, "audio-volume-low-symbolic"),
            (33.9, false, "audio-volume-low-symbolic"),
            (34.0, false, "audio-volume-medium-symbolic"),
            (66.9, false, "audio-volume-medium-symbolic"),
            (67.0, false, "audio-volume-high-symbolic"),
            (150.0, false, "audio-volume-high-symbolic"),
            (80.0, true, "audio-volume-muted-symbolic"),
        ] {
            assert_eq!(
                volume_icon_name(volume, muted),
                icon,
                "{volume} muted={muted}"
            );
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn volume_trough_follows_a_new_maximum() {
        gtk::init().expect("isolated GTK session");
        let scale = big_gtk_kit::slider::with_range(gtk::Orientation::Vertical, 0.0, 150.0, 1.0);
        scale.set_value(140.0);
        let trough = big_gtk_kit::css::provider();
        let color = volume_trough_color(140.0, 150.0);
        update_scale_trough(&trough, "volume-scale", &color);
        follow_volume_trough(
            &scale.adjustment(),
            trough.clone(),
            "volume-scale".into(),
            color,
        );

        set_volume_maximum(&scale, 200.0);

        let expected = big_gtk_kit::css::provider();
        update_scale_trough(
            &expected,
            "volume-scale",
            &volume_trough_color(140.0, 200.0),
        );
        let stale = big_gtk_kit::css::provider();
        update_scale_trough(&stale, "volume-scale", &volume_trough_color(140.0, 150.0));
        assert_ne!(expected.to_str(), stale.to_str());
        assert_eq!(trough.to_str(), expected.to_str());
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn first_click_changes_no_speed() {
        gtk::init().expect("isolated GTK session");
        let place = gtk::Box::default();
        let button = gtk::Button::new();
        place.append(&button);
        let window = gtk::Window::builder().child(&place).build();
        window.present();
        let (popover, scale) = build_speed_popover(&place, &button, &gtk::Label::default(), |_| {});
        // The pointer opens it on its way to the button.
        popover.popup();
        for speed in [1.0, 1.25, 1.5] {
            button.emit_clicked();
            assert_eq!(scale.value(), speed);
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn voice_options_hide_again_on_close() {
        gtk::init().expect("isolated GTK session");
        let place = gtk::Box::default();
        let button = gtk::Button::new();
        place.append(&button);
        let window = gtk::Window::builder().child(&place).build();
        window.present();
        let settings = gtk::Label::new(Some("Quality"));
        let (popover, _) = build_voice_popover(&place, &button, 0.0, |_| {}, &settings);
        popover.popup();
        assert!(!settings.is_mapped());
        let options = big_gtk_kit::widget_tree::descendants(&popover)
            .find_map(|widget| widget.downcast::<gtk::ToggleButton>().ok())
            .expect("the Options button");
        options.emit_clicked();
        assert!(settings.is_mapped());
        popover.popdown();
        popover.popup();
        assert!(!settings.is_mapped());
        window.destroy();
    }

    #[test]
    fn speed_label_drops_trailing_zeros() {
        for (speed, label) in [(1.25, "1.25×"), (1.5, "1.5×"), (1.0, "1×"), (0.25, "0.25×")] {
            assert_eq!(speed_label_text(speed), label);
        }
    }

    #[test]
    fn next_preset_wraps_around() {
        assert_eq!(next_speed_preset(1.0), Some(1.25));
        assert_eq!(next_speed_preset(1.249), Some(1.5));
        assert_eq!(next_speed_preset(2.0), Some(1.0));
        assert_eq!(next_voice_preset(70.0), Some(80.0));
        assert_eq!(next_voice_preset(99.6), Some(0.0));
        assert_eq!(next_voice_preset(100.0), Some(0.0));
    }

    #[test]
    fn speed_label_uses_language_separator() {
        crate::install_media_components_translator(|message| match message {
            "decimal separator\u{4}." => ",".to_string(),
            other => other.to_string(),
        });

        assert_eq!(speed_label_text(1.25), "1,25×");
        assert_eq!(speed_label_text(1.5), "1,5×");
        assert_eq!(speed_label_text(2.0), "2×");
        crate::install_media_components_translator(str::to_string);
    }

    #[test]
    fn voice_label_says_off() {
        assert_eq!(voice_strength_label_text(70.0), "70");
        assert_eq!(voice_strength_label_text(70.6), "71");
        assert_eq!(voice_strength_label_text(0.0), "Off");
    }
}
