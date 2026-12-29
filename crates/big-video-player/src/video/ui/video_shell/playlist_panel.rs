//! The playlist and the folder browser, floating over the video on the left in
//! the settings panel's see-through card, without squeezing the picture
//! aside. It opens from the header button or its shortcuts and closes the
//! same way, on its own button, on Escape, or on a click on the video.

use big_gtk_kit::tooltip;

use super::*;

const PANEL_WIDTH: i32 = 400;

pub(super) struct PlaylistPanel {
    pub(super) revealer: gtk::Revealer,
    tabs: adw::ToggleGroup,
    /// What had the focus when the card opened.
    opener: glib::WeakRef<gtk::Widget>,
}

impl PlaylistPanel {
    pub(super) fn new(
        content: &impl IsA<gtk::Widget>,
        updating: &Rc<Cell<bool>>,
        sender: &ComponentSender<VideoShell>,
    ) -> Self {
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .width_request(PANEL_WIDTH)
            .css_classes([super::panel::SETTINGS_PANEL])
            .build();
        let tabs = tabs(updating, sender);
        let close = tooltip::icon_button("window-close-symbolic", &i18n("Close"), &["flat"]);
        close.set_halign(gtk::Align::End);
        close.set_hexpand(true);
        close.connect_clicked({
            let sender = sender.clone();
            move |_| {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::HidePlaylistPanel);
            }
        });
        let top = gtk::Box::builder()
            .margin_start(8)
            .margin_end(8)
            .margin_top(8)
            .margin_bottom(8)
            .build();
        top.append(&tabs);
        top.append(&close);
        card.append(&top);
        content.set_vexpand(true);
        card.append(content);
        card.update_property(&[gtk::accessible::Property::Label(&i18n(
            "Files and Playlist",
        ))]);
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed({
            let sender = sender.clone();
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    let _ = sender
                        .input_sender()
                        .send(VideoShellInput::HidePlaylistPanel);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        card.add_controller(keys);
        // The search swallows Escape, so the card hears it first while the
        // search has the focus: the first clears it, the next closes.
        let search_keys = gtk::EventControllerKey::new();
        search_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        search_keys.connect_key_pressed({
            let sender = sender.clone();
            let card = card.downgrade();
            move |_, key, _, _| {
                let search = card
                    .upgrade()
                    .and_then(|card| card.root())
                    .and_then(|root| root.focus())
                    .and_then(|focus| focus.ancestor(gtk::SearchEntry::static_type()))
                    .and_downcast::<gtk::SearchEntry>();
                let Some(search) = search.filter(|_| key == gtk::gdk::Key::Escape) else {
                    return glib::Propagation::Proceed;
                };
                if search.text().is_empty() {
                    let _ = sender
                        .input_sender()
                        .send(VideoShellInput::HidePlaylistPanel);
                } else {
                    search.set_text("");
                }
                glib::Propagation::Stop
            }
        });
        card.add_controller(search_keys);
        // One width for every page: a long folder path ellipsizes instead
        // of widening the card over the welcome screen's buttons.
        let clamp = adw::Clamp::builder()
            .maximum_size(PANEL_WIDTH)
            .tightening_threshold(PANEL_WIDTH)
            .child(&card)
            .build();
        let revealer = gtk::Revealer::builder()
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Fill)
            .transition_type(gtk::RevealerTransitionType::SlideRight)
            .transition_duration(150)
            .margin_start(8)
            .child(&clamp)
            .build();
        // Into the list, on the playing row when there is one: the arrow
        // keys and Alt+Up/Down then act at once. Once the slide is done, or
        // the focus goes to what was on screen before the card.
        revealer.connect_child_revealed_notify(|revealer| {
            if revealer.is_child_revealed()
                && let Some(card) = revealer.child()
            {
                focus_into(&card);
            }
        });
        Self {
            revealer,
            tabs,
            opener: glib::WeakRef::new(),
        }
    }

    pub(super) fn shows(&self) -> bool {
        self.revealer.reveals_child()
    }

    /// Mark the tab of `mode`, which the panel holds.
    pub(super) fn mark_tab(&self, mode: SidebarMode) {
        self.tabs.set_active_name(Some(tab_name(mode)));
    }

    pub(super) fn show(&self) {
        if !self.shows() {
            let focus = self.revealer.root().and_then(|root| root.focus());
            self.opener.set(focus.as_ref());
        }
        self.revealer.set_reveal_child(true);
    }

    pub(super) fn hide(&self) {
        if big_gtk_kit::focus::holds_focus(&self.revealer)
            && let Some(opener) = self.opener.upgrade()
        {
            opener.grab_focus();
        }
        self.revealer.set_reveal_child(false);
    }

    /// While the panel is open, place `widget`, an overlay child of
    /// `overlay`, in the room beside it.
    pub(super) fn keep_clear(&self, overlay: &gtk::Overlay, widget: &impl IsA<gtk::Widget>) {
        let widget = widget.upcast_ref::<gtk::Widget>().downgrade();
        let revealer = self.revealer.downgrade();
        overlay.connect_get_child_position(move |overlay, child| {
            let (widget, revealer) = (widget.upgrade()?, revealer.upgrade()?);
            if *child != widget || !revealer.reveals_child() {
                return None;
            }
            let (_, natural_width, _, _) = child.measure(gtk::Orientation::Horizontal, -1);
            let (_, natural_height, _, _) =
                child.measure(gtk::Orientation::Vertical, natural_width);
            // The card's own width: large text can widen it past the clamp.
            let card_width = revealer.child().map_or(PANEL_WIDTH, |card| {
                card.measure(gtk::Orientation::Horizontal, -1).1
            });
            let (x, y) = beside_panel(
                overlay.width(),
                overlay.height(),
                revealer.margin_start() + card_width,
                natural_width,
                natural_height,
            );
            Some(gtk::gdk::Rectangle::new(
                x,
                y,
                natural_width.min(overlay.width()),
                natural_height.min(overlay.height()),
            ))
        });
    }
}

fn tab_name(mode: SidebarMode) -> &'static str {
    match mode {
        SidebarMode::Playlist => "playlist",
        SidebarMode::Files => "files",
    }
}

/// The two lists the panel holds. A tab only asks for its list, and asks
/// nothing while `updating`: the shell then says what shows.
fn tabs(updating: &Rc<Cell<bool>>, sender: &ComponentSender<VideoShell>) -> adw::ToggleGroup {
    let tabs = adw::ToggleGroup::builder().build();
    for (mode, label) in [
        (SidebarMode::Playlist, i18n("Playlist")),
        (SidebarMode::Files, i18n("Files")),
    ] {
        tabs.add(
            adw::Toggle::builder()
                .name(tab_name(mode))
                .label(label)
                .build(),
        );
    }
    tabs.set_active_name(Some(tab_name(SidebarMode::Files)));
    tabs.connect_active_name_notify({
        let updating = Rc::clone(updating);
        let sender = sender.clone();
        move |tabs| {
            if updating.get() {
                return;
            }
            let playlist = tabs.active_name().is_some_and(|name| name == "playlist");
            let mode = if playlist {
                SidebarMode::Playlist
            } else {
                SidebarMode::Files
            };
            let _ = sender.input_sender().send(VideoShellInput::Playlist(
                VideoBrowserSidebarOutput::ShowTab(mode),
            ));
        }
    });
    tabs
}

/// Where a `child_width` × `child_height` widget goes in a `width` × `height`
/// overlay beside a panel ending at `edge`: centered in the room right of it,
/// or as far right as it fits when that room is too narrow.
fn beside_panel(
    width: i32,
    height: i32,
    edge: i32,
    child_width: i32,
    child_height: i32,
) -> (i32, i32) {
    let x = (edge + (width - edge - child_width) / 2)
        .min(width - child_width)
        .max(0);
    (x, ((height - child_height) / 2).max(0))
}

/// Focus the list in `card`; without a list (the Files places), the search:
/// typing then searches instead of reaching the player's shortcuts.
fn focus_into(card: &gtk::Widget) {
    let target = first_of(card, &|widget| {
        widget.is::<gtk::ListView>() || widget.is::<gtk::GridView>()
    })
    .or_else(|| first_of(card, &|widget| widget.is::<gtk::SearchEntry>()));
    match target {
        Some(widget) => {
            widget.grab_focus();
        }
        None => {
            card.child_focus(gtk::DirectionType::TabForward);
        }
    }
}

/// The first widget under `widget`, itself included, that `wanted` accepts.
fn first_of(widget: &gtk::Widget, wanted: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    big_gtk_kit::widget_tree::subtree(widget).find(|current| wanted(current))
}

#[cfg(test)]
mod tests {
    use super::beside_panel;

    #[test]
    fn beside_panel_centers_in_the_room_left() {
        // 1100 wide: the room right of the 408 px panel is 692 px.
        assert_eq!(beside_panel(1100, 600, 408, 528, 200), (490, 200));
    }

    #[test]
    fn beside_panel_stops_at_the_right_edge() {
        assert_eq!(beside_panel(640, 400, 408, 528, 200), (112, 100));
        assert_eq!(beside_panel(400, 300, 408, 528, 400), (0, 0));
    }
}
