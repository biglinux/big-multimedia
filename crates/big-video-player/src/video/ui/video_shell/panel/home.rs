//! The panel's first page: a grid of blocks that each say how one part is set now,
//! and the list of what was changed.

use big_gtk_kit::tooltip;

use super::super::adjustments::{Adjustment, changes_summary};
use super::super::*;
use super::{PanelPage, panel_holding};

/// One home block: what it is, how it is set now, and whether that is a
/// change from normal (then a dot and bold text say so, not color alone).
struct Block {
    icon: &'static str,
    name: String,
    state: String,
    changed: bool,
    target: BlockTarget,
}

enum BlockTarget {
    Page(PanelPage),
    Action(&'static str),
}

impl VideoShell {
    /// The blocks of the open video, none without `mpv`, over the links to
    /// the player's own settings.
    pub(super) fn home_page(
        &self,
        mpv: Option<&MpvBackend>,
        sender: &ComponentSender<Self>,
    ) -> gtk::Widget {
        let blocks = mpv.map_or_default(|mpv| self.video_blocks(mpv));
        let grid = gtk::Grid::builder()
            .column_spacing(8)
            .row_spacing(8)
            .column_homogeneous(true)
            .build();
        let mut pages = Vec::new();
        for (index, block) in blocks.into_iter().enumerate() {
            let columns = self.panel.columns.get();
            let column = i32::try_from(index % columns).unwrap_or(0);
            let row = i32::try_from(index / columns).unwrap_or(0);
            let page = match block.target {
                BlockTarget::Page(page) => Some(page),
                BlockTarget::Action(_) => None,
            };
            let button = block_button(block, sender);
            if let Some(page) = page {
                pages.push((page, button.downgrade()));
            }
            grid.attach(&button, column, row, 1, 1);
        }
        self.panel.blocks.replace(pages);

        let page = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();
        // Not on the bars: these, the right-click menu and their keys do it.
        let tools = gtk::Box::builder().spacing(8).homogeneous(true).build();
        page.append(&tools);
        if mpv.is_some() {
            let capture = gtk::Button::builder()
                .child(
                    &adw::ButtonContent::builder()
                        .icon_name("camera-photo-symbolic")
                        .label(i18n("Screenshot"))
                        .build(),
                )
                .build();
            let sender = sender.clone();
            capture.connect_clicked(move |_| {
                let _ = sender.input_sender().send(VideoShellInput::ClosePanel);
                let _ = sender.input_sender().send(VideoShellInput::Screenshot);
            });
            tools.append(&capture);
        }
        if self.win_actions.is_action_enabled("keep-above") {
            tools.append(
                &gtk::ToggleButton::builder()
                    .action_name("win.keep-above")
                    .child(
                        &adw::ButtonContent::builder()
                            .icon_name("view-pin-symbolic")
                            .label(i18n("Keep Above"))
                            .build(),
                    )
                    .build(),
            );
        }
        page.append(&grid);
        if !self.adjustments.is_empty() {
            page.prepend(&Self::changes_group(&self.adjustments, sender));
        }
        if let Some(undone) = self.last_reset.clone() {
            let undo = gtk::Button::builder()
                .label(i18n("Undo"))
                .tooltip_text(i18n("Put back what was just set to normal"))
                .css_classes(["adjustment-reset"])
                .halign(gtk::Align::Center)
                .build();
            let sender = sender.clone();
            undo.connect_clicked(move |_| {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::RestoreAdjustments(undone.clone()));
            });
            page.append(&undo);
        }

        // The player's own settings: one compact row of links, so the
        // video's blocks stay the first thing seen.
        let app = gtk::Grid::builder()
            .column_spacing(6)
            .row_spacing(6)
            .column_homogeneous(true)
            .build();
        let per_row = 3;
        for (index, (icon, label, action)) in [
            (
                "preferences-system-symbolic",
                i18n("Settings"),
                "win.preferences",
            ),
            (
                "input-keyboard-symbolic",
                i18n("Shortcuts"),
                "win.keyboard-shortcuts",
            ),
            ("help-about-symbolic", i18n("About"), "app.about"),
        ]
        .into_iter()
        .enumerate()
        {
            let content = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(4)
                .build();
            content.append(&gtk::Image::from_icon_name(icon));
            content.append(
                &gtk::Label::builder()
                    .label(&label)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .build(),
            );
            let link = gtk::Button::builder()
                .child(&content)
                .css_classes(["flat", "settings-link"])
                .build();
            big_gtk_kit::tooltip::name_control(&link, &label);
            let sender = sender.clone();
            link.connect_clicked(move |link| close_for(link, action, &sender));
            let column = i32::try_from(index % per_row).unwrap_or(0);
            let row = i32::try_from(index / per_row).unwrap_or(0);
            app.attach(&link, column, row, 1, 1);
        }
        page.append(&app);
        page.upcast()
    }

    /// The home page's blocks: each part of the video or its playback, and how
    /// it is set.
    fn video_blocks(&self, mpv: &MpvBackend) -> Vec<Block> {
        // What the chip counts, read by `show_panel` just before.
        let adjustments = &self.adjustments;
        let block = |icon, name: String, page| {
            let changes: Vec<&Adjustment> = adjustments
                .iter()
                .filter(|a| page_of(a) == Some(page))
                .collect();
            let (state, changed) = changes_summary(&changes)
                .map_or_else(|| (i18n("Normal"), false), |text| (text, true));
            Block {
                icon,
                name,
                state,
                changed,
                target: BlockTarget::Page(page),
            }
        };
        let hdr = block("weather-clear-symbolic", i18n("HDR"), PanelPage::Hdr);
        let hdr = Block {
            // Say which reading is in use even when it is the automatic one.
            state: if hdr.changed {
                hdr.state
            } else {
                media_adjust::source_color_names()[0].clone()
            },
            ..hdr
        };
        let mut blocks = vec![
            hdr,
            block(
                "image-x-generic-symbolic",
                i18n("Picture"),
                PanelPage::Picture,
            ),
            block(
                "zoom-in-symbolic",
                i18n("Zoom and Position"),
                PanelPage::Framing,
            ),
            block(
                "applications-graphics-symbolic",
                i18n("Effects and Filters"),
                PanelPage::Effects,
            ),
        ];
        let chapters = mpv.get_chapter_count();
        if chapters > 0 {
            blocks.push(Block {
                icon: "view-list-bullet-symbolic",
                name: i18n("Chapters"),
                state: i18n("{current} of {total}")
                    .replace("{current}", &(mpv.get_current_chapter() + 1).to_string())
                    .replace("{total}", &chapters.to_string()),
                changed: false,
                target: BlockTarget::Page(PanelPage::Chapters),
            });
        }
        let timer = self
            .sleep_timer
            .is_armed()
            .then(|| Adjustment::SleepTimer(self.sleep_timer.remaining_secs()));
        blocks.push(Block {
            icon: "alarm-symbolic",
            name: i18n("Stop After…"),
            state: timer
                .as_ref()
                .map_or_else(|| i18n("Off"), Adjustment::label),
            changed: timer.is_some(),
            target: BlockTarget::Page(PanelPage::SleepTimer),
        });
        if self
            .win_actions
            .lookup_action("ytdl-quality")
            .is_some_and(|action| action.is_enabled())
        {
            blocks.push(Block {
                icon: "network-wireless-symbolic",
                name: i18n("Online Quality"),
                state: i18n("Choose"),
                changed: false,
                target: BlockTarget::Action("win.ytdl-quality"),
            });
        }

        blocks.push(Block {
            icon: "dialog-information-symbolic",
            name: i18n("About This Video"),
            state: mpv
                .video_source_size()
                .map_or_else(String::new, |(width, height)| format!("{width} × {height}")),
            changed: false,
            target: BlockTarget::Action("win.media-info"),
        });
        blocks
    }

    /// "Changed": every adjustment by name; a row opens its section, its
    /// undo arrow undoes it, and "Back to Normal" in the heading undoes them
    /// all.
    fn changes_group(adjustments: &[Adjustment], sender: &ComponentSender<Self>) -> gtk::Widget {
        let changes = adw::PreferencesGroup::builder()
            .title(i18n("Changed"))
            .build();
        for adjustment in adjustments {
            let label = adjustment.label();
            let row = adw::ActionRow::builder().title(&label).build();
            if adjustment.is_kept() {
                row.set_subtitle(&i18n("Kept for every video"));
            }
            if let Some(action) = adjustment.section_action() {
                row.set_activatable(true);
                big_gtk_kit::list::offer_activation(&row);
                row.connect_activated(move |row| {
                    let _ = row.activate_action(action, None);
                });
            }
            let undo = tooltip::icon_button(
                "edit-undo-symbolic",
                &i18n("Back to Normal"),
                &["flat", "circular"],
            );
            undo.set_valign(gtk::Align::Center);
            undo.update_property(&[gtk::accessible::Property::Label(
                &i18n("Undo: {setting}").replace("{setting}", &label),
            )]);
            let sender = sender.clone();
            let adjustment = adjustment.clone();
            undo.connect_clicked(move |_| {
                let _ = sender.input_sender().send(match &adjustment {
                    Adjustment::SleepTimer(_) => VideoShellInput::SleepTimerCancel,
                    other => VideoShellInput::ResetAdjustments(vec![other.clone()]),
                });
            });
            row.add_suffix(&undo);
            changes.add(&row);
        }
        if adjustments
            .iter()
            .any(|a| !matches!(a, Adjustment::SleepTimer(_)))
        {
            let reset = gtk::Button::builder()
                .label(i18n("Back to Normal"))
                .tooltip_text(i18n("Undo every change to the picture and sound"))
                .css_classes(["flat"])
                .valign(gtk::Align::Center)
                .build();
            let sender = sender.clone();
            reset.connect_clicked(move |_| {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::ResetAllAdjustments);
            });
            changes.set_header_suffix(Some(&reset));
        }
        changes.upcast()
    }
}

/// The home block (by page) an adjustment belongs to.
fn page_of(adjustment: &Adjustment) -> Option<PanelPage> {
    match adjustment {
        Adjustment::SourceColors(_) => Some(PanelPage::Hdr),
        Adjustment::Picture(_) | Adjustment::Temperature(_) => Some(PanelPage::Picture),
        Adjustment::Zoom { .. }
        | Adjustment::Rotation(_)
        | Adjustment::Flip { .. }
        | Adjustment::Crop { .. } => Some(PanelPage::Framing),
        Adjustment::Sharpness(_)
        | Adjustment::SmoothGradients(_)
        | Adjustment::VideoEffects(_)
        | Adjustment::ImageEnhancement(_) => Some(PanelPage::Effects),
        _ => None,
    }
}

fn block_button(block: Block, sender: &ComponentSender<VideoShell>) -> gtk::Button {
    let content = gtk::Box::builder().spacing(10).build();
    content.append(
        &gtk::Image::builder()
            .icon_name(block.icon)
            .pixel_size(22)
            .valign(gtk::Align::Center)
            .build(),
    );
    let texts = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .valign(gtk::Align::Center)
        .build();
    content.append(&texts);
    texts.append(
        &gtk::Label::builder()
            .label(&block.name)
            .xalign(0.0)
            .css_classes(["heading"])
            .build(),
    );
    let state = if block.changed {
        format!("● {}", block.state)
    } else {
        block.state.clone()
    };
    let state_label = gtk::Label::builder()
        .label(&state)
        .xalign(0.0)
        .wrap(true)
        .lines(2)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["block-state"])
        .build();
    if block.changed {
        state_label.add_css_class("block-changed");
    }
    texts.append(&state_label);
    let button = gtk::Button::builder()
        .child(&content)
        .css_classes(["settings-block"])
        .build();
    button.update_property(&[gtk::accessible::Property::Label(&format!(
        "{}: {}",
        block.name, block.state
    ))]);
    let sender = sender.clone();
    match block.target {
        BlockTarget::Page(page) => {
            button.connect_clicked(move |_| {
                let _ = sender
                    .input_sender()
                    .send(VideoShellInput::PanelNavigate(page));
            });
        }
        BlockTarget::Action(action) => {
            button.connect_clicked(move |button| close_for(button, action, &sender));
        }
    }
    button
}

/// Close the panel that holds `button`, and then activate `action`: the dialog it
/// opens gives the focus back to what has it by then.
fn close_for(button: &gtk::Button, action: &'static str, sender: &ComponentSender<VideoShell>) {
    let _ = sender.input_sender().send(VideoShellInput::ClosePanel);
    if let Some(card) = panel_holding(button.upcast_ref()) {
        glib::idle_add_local_once(move || {
            let _ = card.activate_action(action, None);
        });
    }
}
