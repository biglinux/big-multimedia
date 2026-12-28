// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Shared sleep timer dialog pages.

use adw::prelude::*;
use relm4::gtk;

use crate::time::countdown_mm_ss;

const DEFAULT_MINUTES: i32 = 30;
const MIN_MINUTES: f64 = 1.0;
const MAX_MINUTES: f64 = 480.0;
const STEP_MINUTES: f64 = 5.0;
const PAGE_STEP_MINUTES: f64 = 15.0;

/// Id of the action that pauses playback.
const BIG_SLEEP_ACTION_PAUSE: &str = "pause";
/// Id of the action that closes the player.
pub const BIG_SLEEP_ACTION_QUIT: &str = "quit";
/// Id of the action that suspends the computer.
pub const BIG_SLEEP_ACTION_SUSPEND: &str = "suspend";
/// Id of the action that turns the computer off.
pub const BIG_SLEEP_ACTION_POWEROFF: &str = "poweroff";

/// Action shown in the sleep timer action combo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigSleepTimerAction {
    /// One of the `BIG_SLEEP_ACTION_*` ids.
    pub id: String,
    /// Name of the action, as listed.
    pub label: String,
}

impl BigSleepTimerAction {
    /// The action `id`, listed as `label`.
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
        }
    }
}

/// What a player can do when the time is up, under the given labels.
#[must_use]
pub fn standard_sleep_timer_actions(
    pause_label: impl Into<String>,
    quit_label: impl Into<String>,
    suspend_label: impl Into<String>,
    poweroff_label: impl Into<String>,
) -> Vec<BigSleepTimerAction> {
    vec![
        BigSleepTimerAction::new(BIG_SLEEP_ACTION_PAUSE, pause_label),
        BigSleepTimerAction::new(BIG_SLEEP_ACTION_QUIT, quit_label),
        BigSleepTimerAction::new(BIG_SLEEP_ACTION_SUSPEND, suspend_label),
        BigSleepTimerAction::new(BIG_SLEEP_ACTION_POWEROFF, poweroff_label),
    ]
}

/// Text used by the sleep timer setup page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigSleepTimerSetupLabels {
    /// Title of the group with the minutes.
    pub duration_group: String,
    /// Name of the minutes.
    pub minutes_title: String,
    /// Title of the group with the action.
    pub action_group: String,
    /// Name of the action choice.
    pub action_title: String,
    /// Label of the button that starts the timer.
    pub start_button: String,
}

/// Text used by the active timer page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigSleepTimerActiveLabels {
    /// Title of the page.
    pub title: String,
    /// Label of the button that ends the timer.
    pub cancel_button: String,
}

/// Data needed to build the setup page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigSleepTimerSetupSpec {
    /// The words of the page.
    pub labels: BigSleepTimerSetupLabels,
    /// The actions to choose from.
    pub actions: Vec<BigSleepTimerAction>,
    /// Minutes to start from; 0 or less reads as the default.
    pub saved_minutes: i32,
    /// Action selected at first, or the first of `actions` when it is not one.
    pub saved_action_id: String,
    /// Pixel size of the icon at the top.
    pub icon_size: i32,
}

/// Built setup page plus app wiring handles.
#[derive(Debug, Clone)]
pub struct BigSleepTimerSetupPage {
    page: adw::PreferencesPage,
    spin: adw::SpinRow,
    action_combo: adw::ComboRow,
    start_button: gtk::Button,
    actions: Vec<BigSleepTimerAction>,
}

impl BigSleepTimerSetupPage {
    /// Build the page of `spec`, with the pictures the player puts at its top
    /// and before each row.
    #[must_use]
    pub fn new(
        spec: BigSleepTimerSetupSpec,
        header_icon: Option<gtk::Widget>,
        spin_prefix: Option<gtk::Widget>,
        action_prefix: Option<gtk::Widget>,
    ) -> Self {
        let minutes = if spec.saved_minutes > 0 {
            spec.saved_minutes
        } else {
            DEFAULT_MINUTES
        };
        let selected_action = spec
            .actions
            .iter()
            .position(|action| action.id == spec.saved_action_id)
            .unwrap_or(0) as u32;
        let page = adw::PreferencesPage::new();

        // The page is named where it opens; the rows' names say the rest.
        if header_icon.is_some() {
            page.add(&header_group(header_icon, spec.icon_size, None));
        }

        let timer_group = adw::PreferencesGroup::builder()
            .title(&spec.labels.duration_group)
            .build();
        let spin = big_relm4_components::input::spin_row::builder()
            .title(&spec.labels.minutes_title)
            .adjustment(&gtk::Adjustment::new(
                f64::from(minutes),
                MIN_MINUTES,
                MAX_MINUTES,
                STEP_MINUTES,
                PAGE_STEP_MINUTES,
                0.0,
            ))
            .build();
        crate::input::spin_button::read_typed_numbers(&spin);
        if let Some(prefix) = spin_prefix {
            spin.add_prefix(&prefix);
        }
        timer_group.add(&spin);
        page.add(&timer_group);

        let action_group = adw::PreferencesGroup::builder()
            .title(&spec.labels.action_group)
            .build();
        let action_labels = spec
            .actions
            .iter()
            .map(|action| action.label.as_str())
            .collect::<Vec<_>>();
        let action_model = gtk::StringList::new(&action_labels);
        let action_combo = big_relm4_components::input::dropdown::build(
            adw::ComboRow::builder()
                .title(&spec.labels.action_title)
                .model(&action_model),
        );
        if let Some(prefix) = action_prefix {
            action_combo.add_prefix(&prefix);
        }
        action_combo.set_selected(selected_action);
        action_group.add(&action_combo);
        page.add(&action_group);

        let button_group = adw::PreferencesGroup::new();
        let start_button = gtk::Button::builder()
            .label(&spec.labels.start_button)
            .css_classes(vec!["suggested-action".to_string(), "pill".to_string()])
            .halign(gtk::Align::Center)
            .margin_top(12)
            .build();
        button_group.add(&start_button);
        page.add(&button_group);

        Self {
            page,
            spin,
            action_combo,
            start_button,
            actions: spec.actions,
        }
    }

    /// The row of the minutes.
    #[must_use]
    pub fn spin(&self) -> &adw::SpinRow {
        &self.spin
    }

    /// The button that starts the timer.
    #[must_use]
    pub fn start_button(&self) -> &gtk::Button {
        &self.start_button
    }

    /// The page, taken out of the wrapper.
    #[must_use]
    pub fn into_page(self) -> adw::PreferencesPage {
        self.page
    }
}

/// Data needed to build the active timer page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigSleepTimerActiveSpec {
    /// The words of the page.
    pub labels: BigSleepTimerActiveLabels,
    /// Seconds the count starts from.
    pub remaining_seconds: u32,
    /// Pixel size of the icon at the top.
    pub icon_size: i32,
}

/// Built active page plus app wiring handles.
#[derive(Debug, Clone)]
pub struct BigSleepTimerActivePage {
    page: adw::PreferencesPage,
    countdown: gtk::Label,
    cancel_button: gtk::Button,
}

impl BigSleepTimerActivePage {
    /// Build the page of `spec`, with the player's picture at its top.
    #[must_use]
    pub fn new(spec: BigSleepTimerActiveSpec, header_icon: Option<gtk::Widget>) -> Self {
        let page = adw::PreferencesPage::new();
        let countdown = gtk::Label::builder()
            .label(countdown_mm_ss(spec.remaining_seconds))
            .css_classes(vec!["title-1".to_string()])
            .build();

        page.add(&header_group(
            header_icon,
            spec.icon_size,
            Some(&spec.labels.title),
        ));

        let header_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .halign(gtk::Align::Center)
            .build();
        header_box.append(&countdown);
        let countdown_group = adw::PreferencesGroup::new();
        countdown_group.add(&header_box);
        page.add(&countdown_group);

        let cancel_group = adw::PreferencesGroup::new();
        let cancel_button = gtk::Button::builder()
            .label(&spec.labels.cancel_button)
            .css_classes(vec!["destructive-action".to_string(), "pill".to_string()])
            .halign(gtk::Align::Center)
            .margin_top(16)
            .build();
        cancel_group.add(&cancel_button);
        page.add(&cancel_group);

        Self {
            page,
            countdown,
            cancel_button,
        }
    }

    /// Animate the countdown label down to 0 from `remaining_seconds`,
    /// ticking once per second, and run `ended` there. The timer stops when
    /// the label is dropped or the count reaches 0.
    pub fn start_preview_countdown(&self, mut remaining_seconds: u32, ended: impl Fn() + 'static) {
        let label_weak = self.countdown.downgrade();
        gtk::glib::timeout_add_seconds_local(1, move || {
            let Some(label) = label_weak.upgrade() else {
                return gtk::glib::ControlFlow::Break;
            };
            remaining_seconds = remaining_seconds.saturating_sub(1);
            label.set_label(&countdown_mm_ss(remaining_seconds));
            if remaining_seconds == 0 {
                ended();
                return gtk::glib::ControlFlow::Break;
            }
            gtk::glib::ControlFlow::Continue
        });
    }

    /// The button that ends the timer.
    #[must_use]
    pub fn cancel_button(&self) -> &gtk::Button {
        &self.cancel_button
    }

    /// The page, taken out of the wrapper.
    #[must_use]
    pub fn into_page(self) -> adw::PreferencesPage {
        self.page
    }
}

/// Wire the setup page's "Start" button with an explicit close action.
///
/// Use this variant for dialog surfaces that are not `gtk::Window`, such as
/// `adw::Dialog`.
pub fn connect_sleep_timer_start_with_close<W>(
    setup_page: &BigSleepTimerSetupPage,
    window: &W,
    start_timer: impl Fn(&W, u32, String) + 'static,
    close_dialog: impl Fn() + 'static,
) where
    W: gtk::glib::object::ObjectType,
{
    let spin = setup_page.spin().downgrade();
    let combo = setup_page.action_combo.downgrade();
    let actions = setup_page.actions.clone();
    let window_ref = window.downgrade();
    setup_page.start_button().connect_clicked(move |_| {
        if let (Some(window), Some(spin), Some(combo)) =
            (window_ref.upgrade(), spin.upgrade(), combo.upgrade())
        {
            // Digits still being typed count too.
            spin.update();
            let minutes = spin.value() as u32;
            let action = actions
                .get(combo.selected() as usize)
                .or_else(|| actions.first())
                .map_or_else(String::new, |action| action.id.clone());
            start_timer(&window, minutes, action);
        }
        close_dialog();
    });
}

fn header_group(
    icon: Option<gtk::Widget>,
    icon_size: i32,
    title: Option<&str>,
) -> adw::PreferencesGroup {
    let header_group = adw::PreferencesGroup::new();
    let header_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .halign(gtk::Align::Center)
        .margin_top(8)
        .margin_bottom(4)
        .build();

    if let Some(icon) = icon {
        if let Some(image) = icon.downcast_ref::<gtk::Image>() {
            image.set_pixel_size(icon_size);
        }
        header_box.append(&icon);
    }

    if let Some(title) = title {
        let title_label = gtk::Label::builder()
            .label(title)
            .css_classes(["title-2"])
            .build();
        header_box.append(&title_label);
    }

    header_group.add(&header_box);
    header_group
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    fn labels() -> BigSleepTimerSetupLabels {
        BigSleepTimerSetupLabels {
            duration_group: "Duration".into(),
            minutes_title: "Minutes".into(),
            action_group: "Action".into(),
            action_title: "When timer ends".into(),
            start_button: "Start".into(),
        }
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    #[expect(clippy::disallowed_methods, reason = "tests the page the owner builds")]
    fn wired_sleep_timer_pages_finalize() {
        gtk::init().unwrap();
        adw::init().unwrap();
        struct Finalized(Rc<Cell<usize>>);
        impl Drop for Finalized {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        let finalized = Rc::new(Cell::new(0));
        let calls = Rc::new(Cell::new(0));
        let owner = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for size in [0, 5, 25] {
            for _ in 0..25 {
                let setup = BigSleepTimerSetupPage::new(
                    BigSleepTimerSetupSpec {
                        labels: labels(),
                        actions: (0..size)
                            .map(|i| BigSleepTimerAction::new(i.to_string(), i.to_string()))
                            .collect(),
                        saved_minutes: 30,
                        saved_action_id: "missing".into(),
                        icon_size: 64,
                    },
                    None,
                    None,
                    None,
                );
                // SAFETY: this test owns the key and never reads the stored value.
                unsafe {
                    setup.page.set_qdata(
                        gtk::glib::Quark::from_str("sleep-page-finalized"),
                        Finalized(finalized.clone()),
                    );
                }
                let calls = calls.clone();
                connect_sleep_timer_start_with_close(
                    &setup,
                    &owner,
                    move |_, minutes, action| {
                        assert_eq!(minutes, 30);
                        assert_eq!(action, if size == 0 { "" } else { "0" });
                        calls.set(calls.get() + 1);
                    },
                    || {},
                );
                setup.start_button().emit_clicked();
                drop(setup);
            }
        }
        assert_eq!(calls.get(), 75);
        assert_eq!(finalized.get(), 75, "start handler retained its own page");
    }

    #[test]
    fn standard_actions_keep_stable_ids() {
        let actions = standard_sleep_timer_actions("Pause", "Quit", "Suspend", "Power off");
        let ids = actions
            .iter()
            .map(|action| action.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                BIG_SLEEP_ACTION_PAUSE,
                BIG_SLEEP_ACTION_QUIT,
                BIG_SLEEP_ACTION_SUSPEND,
                BIG_SLEEP_ACTION_POWEROFF,
            ]
        );
    }
}
