// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! Hover-to-open popover helpers with mutual exclusion.

use adw::prelude::*;
use relm4::gtk;
use relm4::gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// How long the pointer rests on a button before the first popover opens, so
/// that crossing the bar opens none.
const OPEN_AFTER: std::time::Duration = std::time::Duration::from_millis(300);

/// How long a popover stays once the pointer left it and its button.
const DEFAULT_HOVER_CLOSE_DELAY_MS: u64 = 800;

thread_local! {
    static POPOVER_REGISTRY: RefCell<Vec<glib::WeakRef<gtk::Popover>>> = const { RefCell::new(Vec::new()) };
}

#[derive(Default)]
struct HoverState {
    closing: big_gtk_kit::timer::OnceTimer,
    opening: big_gtk_kit::timer::OnceTimer,
    keyboard_focus: Cell<bool>,
}

type SharedHoverState = Rc<HoverState>;

/// Build a non-autohiding popover with a vertical content box and a
/// title label. Returns both the popover and the inner box so the
/// caller can append rows.
pub fn build_vertical_popover_shell(
    parent: &gtk::Box,
    title: &str,
    spacing: i32,
) -> (gtk::Popover, gtk::Box) {
    let popover = gtk::Popover::new();
    popover.set_parent(parent);
    big_relm4_components::feedback::popover_lifecycle::unparent_popover_on_parent_teardown(
        parent.upcast_ref(),
        &popover,
    );
    popover.set_position(gtk::PositionType::Top);
    popover.set_autohide(false);
    // GTK counts a shown popover's expanding content as the parent's own, so
    // the box would widen while the popover is open and the popover would
    // center on the wider box, away from the pointer.
    popover.set_hexpand(false);
    popover.set_vexpand(false);
    popover.update_property(&[gtk::accessible::Property::Label(title)]);

    let content = gtk::Box::new(gtk::Orientation::Vertical, spacing);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.set_margin_start(4);
    content.set_margin_end(4);
    content.append(&gtk::Label::new(Some(title)));
    popover.set_child(Some(&content));

    (popover, content)
}

/// Wire `hover_box` so its motion/click controllers pop `popover` up
/// and pop down every other popover in `all_popovers`. Implements the
/// mutually-exclusive hover-popover group behavior.
pub fn setup_hover_controller_exclusive(
    hover_box: &gtk::Box,
    popover: &gtk::Popover,
    all_popovers: &[gtk::Popover],
) {
    register_popover(popover);

    let state: SharedHoverState = Rc::new(HoverState::default());
    // Weak: the group members' controllers cross-reference every popover;
    // strong `others` lists form a ring that pins all of them (plus the
    // widgets their scale handlers capture) after window close.
    let others: Vec<glib::WeakRef<gtk::Popover>> = all_popovers
        .iter()
        .filter(|candidate| candidate != &popover)
        .map(glib::object::ObjectExt::downgrade)
        .collect();

    let motion = gtk::EventControllerMotion::new();
    {
        let popover = popover.clone();
        let others = others.clone();
        let state = state.clone();
        motion.connect_enter(move |motion, _, _| {
            // The first tap of a finger enters too, and no leave follows it.
            if !motion
                .widget()
                .is_some_and(|anchor| pointer_is_over(&anchor))
            {
                return;
            }
            cancel_pending(&state);
            if popover.is_visible() {
                return;
            }
            if any_popover_open() {
                open_alone(&popover, &others);
                return;
            }
            let (popover, others) = (popover.downgrade(), others.clone());
            state.opening.arm(OPEN_AFTER, move || {
                if let Some(popover) = popover.upgrade()
                    && popover.parent().is_some_and(|anchor| anchor.is_mapped())
                {
                    open_alone(&popover, &others);
                }
            });
        });
    }
    {
        let state = state.clone();
        let popover = popover.clone();
        motion.connect_leave(move |_| {
            schedule_popover_close(&popover, &state);
        });
    }
    hover_box.add_controller(motion);

    let popover_motion = gtk::EventControllerMotion::new();
    {
        let state = state.clone();
        popover_motion.connect_enter(move |_, _, _| {
            cancel_pending(&state);
        });
    }
    {
        let state = state.clone();
        // Weak: this controller lives on the popover, so a strong clone here
        // is a popover⇄controller self-cycle that leaks the popover (and
        // everything its child closures capture) on window close.
        let popover = popover.downgrade();
        popover_motion.connect_leave(move |_| {
            if let Some(popover) = popover.upgrade() {
                schedule_popover_close(&popover, &state);
            }
        });
    }
    popover.add_controller(popover_motion.clone());

    let click = gtk::GestureClick::new();
    {
        let popover = popover.clone();
        let others = others.clone();
        let state = state.clone();
        click.connect_released(move |_, _, _, _| {
            cancel_pending(&state);
            open_alone(&popover, &others);
        });
    }
    hover_box.add_controller(click);

    // Pointer departure must not close controls a keyboard user is adjusting.
    // Focus that came with the pointer on the popover is a click or a drag
    // on its slider, not the keyboard: counted, it would keep the popover up
    // after the pointer left for the video.
    let focus = gtk::EventControllerFocus::new();
    {
        let state = state.clone();
        let pointer = popover_motion.downgrade();
        focus.connect_enter(move |_| {
            let by_pointer = pointer
                .upgrade()
                .is_some_and(|pointer| pointer.contains_pointer());
            state.keyboard_focus.set(!by_pointer);
            cancel_pending(&state);
        });
    }
    {
        let state = state.clone();
        let popover = popover.downgrade();
        focus.connect_leave(move |_| {
            state.keyboard_focus.set(false);
            if let Some(popover) = popover.upgrade() {
                schedule_popover_close(&popover, &state);
            }
        });
    }
    popover.add_controller(focus);
    {
        let state = state.clone();
        popover.connect_unmap(move |_| {
            state.keyboard_focus.set(false);
            cancel_pending(&state);
        });
    }
    install_keyboard_access(hover_box, popover, &others, &state);
    install_touch_access(hover_box, popover, others);
}

/// Open `popover`, if it is not yet, and close every other one.
fn open_alone(popover: &gtk::Popover, others: &[glib::WeakRef<gtk::Popover>]) {
    popdown_all_others(popover, others);
    if !popover.is_visible() {
        popover.popup();
    }
}

fn any_popover_open() -> bool {
    POPOVER_REGISTRY.with_borrow(|registry| {
        registry
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .any(|popover| popover.is_visible())
    })
}

/// Whether the mouse or touchpad pointer is on `widget`. GTK does not say which
/// device a crossing came from.
fn pointer_is_over(widget: &gtk::Widget) -> bool {
    let (Some(native), Some(pointer)) = (
        widget.native(),
        widget
            .display()
            .default_seat()
            .and_then(|seat| seat.pointer()),
    ) else {
        return false;
    };
    let (surface, x, y) = pointer.surface_at_position();
    let (inset_x, inset_y) = native.surface_transform();
    let point = gtk::graphene::Point::new((x - inset_x) as f32, (y - inset_y) as f32);
    surface.is_some()
        && surface == native.surface()
        && widget
            .compute_bounds(&native)
            .is_some_and(|bounds| bounds.contains_point(&point))
}

/// A tap on `anchor` opens `popover` and a second one closes it, neither
/// pressing the control under the finger.
fn install_touch_access(
    anchor: &gtk::Box,
    popover: &gtk::Popover,
    others: Vec<glib::WeakRef<gtk::Popover>>,
) {
    let tap = touch_press();
    let toggled = popover.downgrade();
    tap.connect_pressed(move |tap, _, _, _| {
        let Some(popover) = toggled.upgrade() else {
            return;
        };
        if pressed_inside(tap, &popover) {
            return;
        }
        tap.set_state(gtk::EventSequenceState::Claimed);
        if popover.is_visible() {
            popover.popdown();
        } else {
            open_alone(&popover, &others);
        }
    });
    anchor.add_controller(tap);
    close_on_tap_elsewhere(anchor, popover);
}

/// The gesture is on the window only while the popover shows.
fn close_on_tap_elsewhere(anchor: &gtk::Box, popover: &gtk::Popover) {
    let outside: Rc<RefCell<Option<gtk::GestureClick>>> = Rc::default();
    let window_tap = outside.clone();
    let anchor = anchor.downgrade();
    popover.connect_map(move |popover| {
        let Some(root) = popover.root() else {
            return;
        };
        let tap = touch_press();
        let (popover, anchor) = (popover.downgrade(), anchor.clone());
        tap.connect_pressed(move |tap, _, x, y| {
            let (Some(popover), Some(anchor), Some(root)) =
                (popover.upgrade(), anchor.upgrade(), tap.widget())
            else {
                return;
            };
            let point = gtk::graphene::Point::new(x as f32, y as f32);
            let on_anchor = anchor
                .compute_bounds(&root)
                .is_some_and(|bounds| bounds.contains_point(&point));
            if !on_anchor && !pressed_inside(tap, &popover) {
                // Unmapping removes this gesture, and the press would then
                // never reach the control under the finger.
                glib::idle_add_local_once(move || popover.popdown());
            }
        });
        root.add_controller(tap.clone());
        window_tap.replace(Some(tap));
    });
    popover.connect_unmap(move |_| {
        if let Some(tap) = outside.take()
            && let Some(root) = tap.widget()
        {
            root.remove_controller(&tap);
        }
    });
}

/// A gesture that sees a finger go down before the controls under it do.
fn touch_press() -> gtk::GestureClick {
    gtk::GestureClick::builder()
        .touch_only(true)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build()
}

/// Whether the press is on the popover's own surface: GTK hands it to the
/// widgets the popover hangs from as well.
fn pressed_inside(tap: &gtk::GestureClick, popover: &gtk::Popover) -> bool {
    tap.current_event()
        .and_then(|event| event.surface())
        .is_some_and(|surface| popover.surface().as_ref() == Some(&surface))
}

/// Convenience: register every `(hover_box, popover)` pair as a
/// member of one exclusive hover-popover group, then return the
/// popover list so the caller can reference them later.
pub fn setup_exclusive_hover_popover_group<'a, I>(items: I) -> Vec<gtk::Popover>
where
    I: IntoIterator<Item = (&'a gtk::Box, &'a gtk::Popover)>,
{
    let entries: Vec<(&gtk::Box, gtk::Popover)> = items
        .into_iter()
        .map(|(hover_box, popover)| (hover_box, popover.clone()))
        .collect();
    let all_popovers: Vec<gtk::Popover> =
        entries.iter().map(|(_, popover)| popover.clone()).collect();

    for (hover_box, popover) in &entries {
        setup_hover_controller_exclusive(hover_box, popover, &all_popovers);
    }

    all_popovers
}

/// Return the first preset greater than `current` (by `epsilon`),
/// wrapping around to the first preset when none is greater. `None`
/// when the slice is empty.
#[must_use]
pub fn next_cyclic_preset(current: f64, presets: &[f64], epsilon: f64) -> Option<f64> {
    presets
        .iter()
        .find(|&&preset| preset > current + epsilon)
        .copied()
        .or_else(|| presets.first().copied())
}

fn register_popover(popover: &gtk::Popover) {
    POPOVER_REGISTRY.with(|registry| {
        let mut refs = registry.borrow_mut();
        refs.retain(|weak| weak.upgrade().is_some());
        if refs
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .any(|registered| registered == *popover)
        {
            return;
        }
        refs.push(popover.downgrade());
    });
}

fn popdown_all_others(current: &gtk::Popover, explicit_others: &[glib::WeakRef<gtk::Popover>]) {
    for other in explicit_others.iter().filter_map(glib::WeakRef::upgrade) {
        if &other != current {
            other.popdown();
        }
    }

    POPOVER_REGISTRY.with(|registry| {
        let mut refs = registry.borrow_mut();
        refs.retain(|weak| weak.upgrade().is_some());
        for popover in refs.iter().filter_map(glib::WeakRef::upgrade) {
            if popover != *current {
                popover.popdown();
            }
        }
    });
}

fn cancel_pending(state: &SharedHoverState) {
    state.closing.cancel();
    state.opening.cancel();
}

fn schedule_popover_close(popover: &gtk::Popover, state: &SharedHoverState) {
    cancel_pending(state);
    if state.keyboard_focus.get() {
        return;
    }
    let popover = popover.downgrade();
    let hover = state.clone();
    // The timer forgets its source before this runs, so the unmap and focus
    // signals of popdown may arm or cancel it again.
    state.closing.arm(
        std::time::Duration::from_millis(DEFAULT_HOVER_CLOSE_DELAY_MS),
        move || {
            if !hover.keyboard_focus.get()
                && let Some(popover) = popover.upgrade()
            {
                popover.popdown();
            }
        },
    );
}

fn install_keyboard_access(
    anchor: &gtk::Box,
    popover: &gtk::Popover,
    others: &[glib::WeakRef<gtk::Popover>],
    state: &SharedHoverState,
) {
    // The control is the anchor's first focusable child: a label may come first.
    let control = big_gtk_kit::widget_tree::children(anchor).find(gtk::Widget::is_focusable);
    let description = crate::i18n::t("Press Alt+Down to adjust. Press Escape to close.");
    if let Some(control) = &control {
        control.update_property(&[gtk::accessible::Property::Description(&description)]);
    }
    // Keep Enter/Space available for the button's original action (e.g. mute).
    // Install on both surfaces: a popover may have its own native event root.
    for widget in [
        anchor.upcast_ref::<gtk::Widget>(),
        popover.upcast_ref::<gtk::Widget>(),
    ] {
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let control = control.as_ref().map(glib::object::ObjectExt::downgrade);
        let popover = popover.downgrade();
        let others = others.to_vec();
        let state = state.clone();
        controller.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(popover) = popover.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if key == gtk::gdk::Key::Escape && popover.is_visible() {
                cancel_pending(&state);
                popover.popdown();
                if let Some(control) = control.as_ref().and_then(glib::WeakRef::upgrade) {
                    control.grab_focus();
                }
                return glib::Propagation::Stop;
            }
            if key == gtk::gdk::Key::Down && modifiers.contains(gtk::gdk::ModifierType::ALT_MASK) {
                cancel_pending(&state);
                open_alone(&popover, &others);
                if !focus_slider(popover.upcast_ref()) {
                    big_relm4_components::layout::widget_container::focus_first_control(&popover);
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        widget.add_controller(controller);
    }
    keep_arrows_inside(popover);
}

/// Focus the slider of a scale popover, which its buttons come before.
fn focus_slider(widget: &gtk::Widget) -> bool {
    big_gtk_kit::widget_tree::children(widget)
        .any(|child| (child.is::<gtk::Scale>() && child.grab_focus()) || focus_slider(&child))
}

/// GTK moves the focus out of a popover on an arrow with nowhere to go inside,
/// and the next keys would act on the player.
fn keep_arrows_inside(popover: &gtk::Popover) {
    let arrows = gtk::EventControllerKey::new();
    arrows.connect_key_pressed(|arrows, key, _, modifiers| {
        if modifiers.intersects(gtk::accelerator_get_default_mod_mask()) {
            return glib::Propagation::Proceed;
        }
        let direction = match key {
            gtk::gdk::Key::Up => gtk::DirectionType::Up,
            gtk::gdk::Key::Down => gtk::DirectionType::Down,
            gtk::gdk::Key::Left => gtk::DirectionType::Left,
            gtk::gdk::Key::Right => gtk::DirectionType::Right,
            _ => return glib::Propagation::Proceed,
        };
        if let Some(popover) = arrows.widget() {
            popover.child_focus(direction);
        }
        glib::Propagation::Stop
    });
    popover.add_controller(arrows);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyclic_preset_moves_forward_then_wraps() {
        let presets = [1.0, 1.25, 1.5];
        assert_eq!(next_cyclic_preset(1.0, &presets, 0.01), Some(1.25));
        assert_eq!(next_cyclic_preset(1.5, &presets, 0.01), Some(1.0));
        assert_eq!(next_cyclic_preset(2.0, &presets, 0.01), Some(1.0));
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn open_popover_leaves_parent_width() {
        gtk::init().expect("isolated GTK session");
        let parent = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let (popover, content) = build_vertical_popover_shell(&parent, "Voice", 0);
        content.append(&gtk::Label::builder().hexpand(true).build());
        let window = gtk::Window::builder().child(&parent).build();
        window.present();
        popover.popup();
        assert!(popover.is_visible());
        assert!(!parent.compute_expand(gtk::Orientation::Horizontal));
        window.destroy();
    }

    #[test]
    #[ignore = "requires an isolated GTK session"]
    fn taps_open_and_close_the_popover() {
        gtk::init().expect("isolated GTK session");
        let anchor = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let (popover, _) = build_vertical_popover_shell(&anchor, "Speed", 0);
        setup_exclusive_hover_popover_group([(&anchor, &popover)]);
        let window = gtk::Window::builder().child(&anchor).build();
        window.present();
        let taps = |widget: &gtk::Widget| {
            widget
                .observe_controllers()
                .iter::<glib::Object>()
                .flatten()
                .filter_map(|controller| controller.downcast::<gtk::GestureClick>().ok())
                .filter(gtk::GestureClick::is_touch_only)
                .collect::<Vec<_>>()
        };
        let tap = |widget: &gtk::Widget| {
            for gesture in taps(widget) {
                gesture.emit_by_name::<()>("pressed", &[&1_i32, &-50.0_f64, &-50.0_f64]);
            }
        };

        tap(anchor.upcast_ref());
        assert!(popover.is_visible(), "a tap on the control opens it");
        tap(anchor.upcast_ref());
        assert!(!popover.is_visible(), "a second tap closes it");
        tap(anchor.upcast_ref());
        tap(window.upcast_ref());
        while glib::MainContext::default().iteration(false) {}
        assert!(!popover.is_visible(), "a tap elsewhere closes it");
        assert!(taps(window.upcast_ref()).is_empty());
        window.destroy();
    }

    #[test]
    fn cyclic_preset_handles_empty_list() {
        assert_eq!(next_cyclic_preset(1.0, &[], 0.01), None);
    }
}
