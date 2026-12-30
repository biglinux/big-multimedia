//! The panel's "Chapters" page.

use super::super::*;

/// The style class of the row of the chapter that plays.
pub(super) const CURRENT_CHAPTER: &str = "current-chapter";

const CHAPTER_ICON: &str = "chapter-icon";

pub(super) fn chapters_page(mpv: &MpvBackend, sender: &ComponentSender<VideoShell>) -> gtk::Widget {
    let chapters = adw::PreferencesGroup::builder()
        .title(i18n("Jump to a Chapter"))
        .build();
    let current = mpv.get_current_chapter();
    let marked = Rc::new(glib::WeakRef::<adw::ActionRow>::new());
    for (index, (time, title)) in (0_i64..).zip(mpv.chapters()) {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(&title))
            .subtitle(big_media_components::time::playback_time(time))
            .activatable(true)
            .build();
        row.add_prefix(
            &gtk::Image::builder()
                .icon_name("media-playback-start-symbolic")
                .css_classes([CHAPTER_ICON])
                .opacity(0.0)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build(),
        );
        let sender = sender.clone();
        big_gtk_kit::list::offer_activation(&row);
        if index == current {
            mark_chapter(&row, true);
            marked.set(Some(&row));
        }
        // Marked in place: a page built again would lose the row's focus.
        let marked = marked.clone();
        row.connect_activated(move |row| {
            let _ = sender
                .input_sender()
                .send(VideoShellInput::SetChapter(index));
            if let Some(previous) = marked.upgrade() {
                mark_chapter(&previous, false);
            }
            mark_chapter(row, true);
            marked.set(Some(row));
        });
        chapters.add(&row);
    }
    chapters.upcast()
}

/// Say on a chapter's `row`, to the eye and in its name, whether it plays.
fn mark_chapter(row: &adw::ActionRow, playing: bool) {
    let icon = big_gtk_kit::widget_tree::descendants(row.upcast_ref::<gtk::Widget>())
        .find(|widget| widget.has_css_class(CHAPTER_ICON));
    if let Some(icon) = icon {
        icon.set_opacity(if playing { 1.0 } else { 0.0 });
    }
    let title = gtk::pango::parse_markup(&row.title(), '\0')
        .map_or_else(|_| row.title(), |(_, title, _)| title);
    row.reset_relation(gtk::AccessibleRelation::LabelledBy);
    if playing {
        row.add_css_class(CURRENT_CHAPTER);
        row.update_property(&[gtk::accessible::Property::Label(&format!(
            "{title}, {}",
            i18n("Playing")
        ))]);
    } else {
        row.remove_css_class(CURRENT_CHAPTER);
        row.update_property(&[gtk::accessible::Property::Label(&title)]);
    }
}
