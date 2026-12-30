//! The players' Preferences window: a sidebar of categories beside the page of
//! the chosen one. Each player supplies its own categories; the window keeps
//! the size the person gave it and folds the sidebar away on narrow widths.

use adw::prelude::*;
use big_media_data::i18n::i18n;
use big_media_data::settings::Settings;
use big_media_data::settings::keys::IntKey;
use big_media_widgets::layout::secondary_window::secondary_window;
use big_media_widgets::layout::sidebar_dialog::{BigSidebarDialog, BigSidebarDialogSpec};

/// One entry of the sidebar and the page it shows.
pub struct PreferencesCategory {
    /// The category's name in the sidebar and in the page header.
    pub title: String,
    /// A symbolic icon name shown before the title.
    pub icon_name: &'static str,
    /// The rows of the category.
    pub page: adw::PreferencesPage,
}

/// Width below which the sidebar and the page share one pane.
const COLLAPSE_BELOW_SP: f64 = 600.0;

/// Present the Preferences window over `parent` with `categories`, showing the
/// one whose page is `start` (the first when none is). The window opens at the
/// size saved under `size_keys` (width, height), each dimension `<= 0` taking
/// `default_size`, and saves its size there on close.
pub fn show_preferences_window(
    parent: &impl IsA<gtk::Window>,
    settings: &Settings,
    size_keys: (IntKey, IntKey),
    default_size: (i32, i32),
    categories: Vec<PreferencesCategory>,
    start: &adw::PreferencesPage,
) -> adw::Window {
    let title = i18n("Settings");
    let (width, height) = saved_size(settings, size_keys, default_size);
    let window = secondary_window(|builder| {
        builder
            .title(&title)
            .default_width(width)
            .default_height(height)
            // Every page takes the widest one's width, 406 px in the video player.
            .width_request(420)
            .height_request(360)
            .transient_for(parent.as_ref())
            .modal(true)
            .destroy_with_parent(true)
    });
    keep_size_on_close(&window, settings, size_keys);

    let start_index = categories
        .iter()
        .position(|category| category.page == *start)
        .unwrap_or(0);
    let mut spec = BigSidebarDialogSpec::new(&title).content_title(
        categories
            .get(start_index)
            .map_or_else(String::new, |category| category.title.clone()),
    );
    // Category names are short; the page gets the room.
    spec.sidebar_width_fraction = Some(0.28);
    spec.min_sidebar_width = 200.0;
    spec.max_sidebar_width = 260.0;
    let layout = BigSidebarDialog::install(&window, &spec);
    layout.set_sidebar_header(
        &gtk::Label::builder()
            .label(&title)
            .css_classes(["heading"])
            .build(),
    );

    let list = install_categories(&layout, categories);
    fold_when_narrow(&window, layout.root());
    if let Some(row) = list.row_at_index(i32::try_from(start_index).unwrap_or(0)) {
        list.select_row(Some(&row));
    }
    big_gtk_kit::split_view::set_show_content(layout.root(), true);

    window.present();
    window
}

/// Put `categories` in the sidebar list and their pages in the content pane,
/// the selected row's page shown; activating a row shows its page when the
/// panes are folded. Returns the list.
fn install_categories(
    layout: &BigSidebarDialog,
    categories: Vec<PreferencesCategory>,
) -> gtk::ListBox {
    let stack = gtk::Stack::new();
    let list = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .selection_mode(gtk::SelectionMode::Single)
        // Tab leaves for the page; the arrow keys move between categories.
        .tab_behavior(gtk::ListTabBehavior::Item)
        .build();
    list.update_property(&[gtk::accessible::Property::Label(&i18n("Categories"))]);
    let mut entries = Vec::with_capacity(categories.len());
    for category in categories {
        stack.add_child(&category.page);
        let row = sidebar_row(&category.title, category.icon_name);
        big_gtk_kit::list::offer_activation(&row);
        list.append(&row);
        entries.push((category.page, category.title));
    }
    layout.set_sidebar(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build(),
    );
    layout.set_content(&stack);

    // The handlers hold only widgets outside the list's ancestors: the split
    // view owns the list, so it is held weakly.
    let content_title = layout.content_title().clone();
    let stack_ref = stack.downgrade();
    list.connect_row_selected(move |_, row| {
        let entry = row.and_then(|row| {
            usize::try_from(row.index())
                .ok()
                .and_then(|index| entries.get(index))
        });
        if let Some((page, title)) = entry {
            stack.set_visible_child(page);
            content_title.set(title);
        }
    });
    let split_ref = layout.root().downgrade();
    list.connect_row_activated(move |_, _| {
        let Some(split) = split_ref.upgrade() else {
            return;
        };
        let folded = split.is_collapsed();
        big_gtk_kit::split_view::set_show_content(&split, true);
        // Folded, the page replaces the list: the focus goes along with it.
        if folded {
            let stack_ref = stack_ref.clone();
            gtk::glib::idle_add_local_once(move || {
                if let Some(page) = stack_ref.upgrade().and_then(|stack| stack.visible_child()) {
                    page.child_focus(gtk::DirectionType::TabForward);
                }
            });
        }
    });
    list
}

/// Fold `split` into one pane while `window` is narrower than
/// [`COLLAPSE_BELOW_SP`].
fn fold_when_narrow(window: &adw::Window, split: &adw::NavigationSplitView) {
    let collapse = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        COLLAPSE_BELOW_SP,
        adw::LengthUnit::Sp,
    ));
    collapse.add_setter(split, "collapsed", Some(&true.to_value()));
    big_gtk_kit::breakpoint::add(window, collapse);
}

/// The size saved under `size_keys`, each dimension `<= 0` taking `default_size`.
fn saved_size(
    settings: &Settings,
    (width_key, height_key): (IntKey, IntKey),
    default_size: (i32, i32),
) -> (i32, i32) {
    let pick = |saved: i32, default: i32| if saved > 0 { saved } else { default };
    (
        pick(settings.get_int(width_key), default_size.0),
        pick(settings.get_int(height_key), default_size.1),
    )
}

/// Save `window`'s size under `size_keys` (width, height) when it closes.
fn keep_size_on_close(
    window: &impl IsA<gtk::Window>,
    settings: &Settings,
    (width_key, height_key): (IntKey, IntKey),
) {
    let settings = settings.clone();
    window.as_ref().connect_close_request(move |window| {
        let _ = settings.put_int(width_key, window.width());
        let _ = settings.put_int(height_key, window.height());
        gtk::glib::Propagation::Proceed
    });
}

fn sidebar_row(title: &str, icon_name: &str) -> gtk::ListBoxRow {
    let content = gtk::Box::builder().spacing(12).build();
    content.append(&gtk::Image::from_icon_name(icon_name));
    content.append(
        &gtk::Label::builder()
            .label(title)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    let row = gtk::ListBoxRow::builder().child(&content).build();
    row.update_property(&[gtk::accessible::Property::Label(title)]);
    row
}
