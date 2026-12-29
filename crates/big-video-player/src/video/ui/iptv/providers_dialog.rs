//! "Manage IPTV providers" dialog.
//!
//! Lists every provider in `IptvProviderStore`, with Add / Edit / Remove
//! actions. Editing opens a form dialog that toggles between M3U URL, local M3U
//! file, and Xtream Codes inputs. On dialog close the
//! [`VideoIptvBrowser`] component reloads the store and
//! refreshes its provider dropdown.
//!
//! Video-local helper presented by the browser component; signals "closed"
//! through a relm4 [`ComponentSender`].

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use big_gtk_kit::file_dialog::{self, FileRequest};
use big_gtk_kit::tooltip;
use big_media_app::files::file_stem_display_name;
use big_media_data::i18n::i18n;
use big_media_engines::url::path_text;
use big_media_runtime::media::iptv::keyring::{SecretService, Vault};
use big_media_runtime::media::iptv::{IptvKind, IptvProvider, IptvProviderStore};
use big_media_runtime::media::playlist_scan::M3U_EXTENSIONS;
use big_media_widgets::input::dropdown_row::{BigDropdownRow, BigDropdownRowSpec};
use big_media_widgets::layout::dialog_footer::{BigDialogFooter, BigDialogFooterSpec};
use big_media_widgets::list::detail_row::{BigDetailRow, BigDetailRowSpec};
use big_media_widgets::list::list_box_rows::{FocusedRow, clear_list_box_rows};
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::input::entry_row;
use big_relm4_components::layout::dialog_page::BigDialogPage;
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;
use gtk::glib;
use relm4::ComponentSender;

use crate::video::ui::iptv::fetcher::provider_identifier;
use crate::video::ui::iptv::{VideoIptvBrowser, VideoIptvBrowserInput};

/// Present the providers-management dialog over `parent`, notifying the browser
/// component (via `sender`) when it closes so the dropdown can refresh.
pub(super) fn present_providers_dialog(
    parent: &impl IsA<gtk::Widget>,
    store: Rc<RefCell<IptvProviderStore>>,
    sender: ComponentSender<VideoIptvBrowser>,
) {
    let page = BigDialogPage::scrolled_clamped(560, 480);
    let add_provider_button = tooltip::icon_button("list-add-symbolic", &i18n("Add provider"), &[]);
    page.header().pack_end(&add_provider_button);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    page.content().append(&list);
    let keyring_note = keyring_leftover_note();
    page.content().append(&keyring_note);
    let status_store = store.clone();
    let retry_store = store.clone();
    page.content()
        .append(&big_media_runtime::saving::document_status(
            move || status_store.borrow().save_status(),
            move || retry_store.borrow().retry_save(),
        ));

    let dialog = big_gtk_kit::dialog::Dialog::builder(Some(parent))
        .title(i18n("IPTV Providers"))
        .content_width(600)
        .content_height(480)
        .child(&page.into_root())
        .build();

    let dialog_weak = dialog.downgrade();
    let store_for_add = store.clone();
    let list_weak = list.downgrade();
    let note_weak = keyring_note.downgrade();
    let sender_for_add = sender.clone();
    add_provider_button.connect_clicked(move |_| {
        let Some(parent) = dialog_weak.upgrade() else {
            return;
        };
        let list = list_weak.clone();
        let note = note_weak.clone();
        let store = store_for_add.clone();
        let sender = sender_for_add.clone();
        show_provider_form(Some(parent.dialog()), IptvProvider::default(), move |p| {
            add(&store, p);
            if let (Some(list), Some(note)) = (list.upgrade(), note.upgrade()) {
                rebuild_list(&list, &store, &note, &sender);
            }
        });
    });

    rebuild_list(&list, &store, &keyring_note, &sender);

    dialog.connect_closed(move |_| {
        let _ = sender
            .input_sender()
            .send(VideoIptvBrowserInput::ProvidersChanged);
    });
    dialog.present();
}

/// Ask over the browser at `parent` for the provider it lacks.
pub(super) fn present_first_provider(
    parent: &impl IsA<gtk::Widget>,
    store: Rc<RefCell<IptvProviderStore>>,
    sender: ComponentSender<VideoIptvBrowser>,
) {
    let dialog = parent
        .ancestor(adw::Dialog::static_type())
        .and_downcast::<adw::Dialog>();
    show_provider_form(dialog.as_ref(), IptvProvider::default(), move |provider| {
        add(&store, provider);
        let _ = sender
            .input_sender()
            .send(VideoIptvBrowserInput::ProvidersChanged);
    });
}

fn add(store: &RefCell<IptvProviderStore>, provider: IptvProvider) {
    super::cache::admit(&provider_identifier(&provider));
    store.borrow_mut().add(provider);
}

/// Hidden until a password the keyring kept could not be deleted.
fn keyring_leftover_note() -> gtk::Label {
    gtk::Label::builder()
        .label(i18n(
            "A replaced or removed password could not be deleted from your keyring. You can delete the \u{201C}Big Multimedia IPTV provider\u{201D} item it left with your keyring manager.",
        ))
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["caption", "warning"])
        .visible(false)
        .build()
}

fn rebuild_list(
    list: &gtk::ListBox,
    store: &Rc<RefCell<IptvProviderStore>>,
    note: &gtk::Label,
    sender: &ComponentSender<VideoIptvBrowser>,
) {
    let focused = FocusedRow::of(list);
    clear_list_box_rows(list);

    let providers = store.borrow().providers.clone();
    if providers.is_empty() {
        let row = BigDetailRow::new(
            BigDetailRowSpec::new(i18n("No Providers Yet"))
                .subtitle(i18n("Add an IPTV provider to get started")),
        )
        .into_root();
        list.append(&row);
        if let Some(focused) = focused {
            focused.restore(list);
        }
        return;
    }

    for (idx, provider) in providers.into_iter().enumerate() {
        let mut subtitle = provider.source.summary();
        if provider.plaintext_secret().is_some() {
            subtitle.push('\n');
            subtitle.push_str(&i18n(
                "Password not in your keyring yet. Unlock your keyring, then close this window to try again.",
            ));
        }
        if provider.server_has_login() {
            subtitle.push('\n');
            subtitle.push_str(&i18n(
                "The server address holds a username and password, saved in a plain text file. This program cannot keep them in your keyring.",
            ));
        }
        if provider.lost_its_login() {
            subtitle.push('\n');
            subtitle.push_str(&lost_login_text());
        }
        let row = BigDetailRow::new(
            BigDetailRowSpec::new(&provider.name)
                .subtitle(subtitle)
                .prefix_icon_name(source_icon(&provider.source)),
        )
        .into_root();
        let edit_btn = tooltip::icon_button("document-edit-symbolic", &i18n("Edit"), &["flat"]);
        edit_btn.set_valign(gtk::Align::Center);
        row.add_suffix(&edit_btn);
        // Activating the row edits it.
        row.set_activatable_widget(Some(&edit_btn));
        let remove_btn = tooltip::icon_button("user-trash-symbolic", &i18n("Remove"), &["flat"]);
        remove_btn.set_valign(gtk::Align::Center);
        row.add_suffix(&remove_btn);

        let list_weak = list.downgrade();
        let note_weak = note.downgrade();
        let store_for_edit = store.clone();
        let sender_for_edit = sender.clone();
        edit_btn.connect_clicked(move |btn| {
            edit_provider(
                btn,
                idx,
                &store_for_edit,
                &list_weak,
                &note_weak,
                &sender_for_edit,
            );
        });

        let list_weak = list.downgrade();
        let note_weak = note.downgrade();
        let store_for_remove = store.clone();
        let sender = sender.clone();
        remove_btn.connect_clicked(move |button| {
            confirm_removal(
                button,
                idx,
                &store_for_remove,
                &list_weak,
                &note_weak,
                &sender,
            );
        });

        list.append(&row);
    }
    if let Some(focused) = focused {
        focused.restore(list);
    }
}

/// Open the form on the provider at `index`; saving replaces it and deletes
/// a keyring item the edit replaced.
fn edit_provider(
    button: &gtk::Button,
    index: usize,
    store: &Rc<RefCell<IptvProviderStore>>,
    list: &glib::WeakRef<gtk::ListBox>,
    note: &glib::WeakRef<gtk::Label>,
    sender: &ComponentSender<VideoIptvBrowser>,
) {
    let parent = button
        .ancestor(adw::Dialog::static_type())
        .and_downcast::<adw::Dialog>();
    let provider = store
        .borrow()
        .providers
        .get(index)
        .cloned()
        .unwrap_or_default();
    let list = list.clone();
    let note = note.clone();
    let store = store.clone();
    let sender = sender.clone();
    show_provider_form(parent.as_ref(), provider, move |p| {
        // Read now: a password may have moved to the keyring since the form opened.
        let replaced = store.borrow().providers.get(index).cloned();
        let secret_id = p.secret_id.clone();
        super::cache::admit(&provider_identifier(&p));
        store.borrow_mut().update(index, p);
        if let Some(replaced) = replaced {
            forget_list(&replaced, &store);
            if replaced.secret_id != secret_id {
                forget_secret(replaced.secret_id, &store, note.clone());
            }
        }
        if let (Some(list), Some(note)) = (list.upgrade(), note.upgrade()) {
            rebuild_list(&list, &store, &note, &sender);
        }
    });
}

/// Ask before [`remove_provider`]: the password it deletes from the keyring
/// cannot be read back from the player.
fn confirm_removal(
    button: &gtk::Button,
    index: usize,
    store: &Rc<RefCell<IptvProviderStore>>,
    list: &glib::WeakRef<gtk::ListBox>,
    note: &glib::WeakRef<gtk::Label>,
    sender: &ComponentSender<VideoIptvBrowser>,
) {
    let Some(name) = store.borrow().providers.get(index).map(|p| p.name.clone()) else {
        return;
    };
    let store = store.clone();
    let list = list.clone();
    let note = note.clone();
    let sender = sender.clone();
    big_relm4_components::feedback::confirm::confirm_destructive(
        Some(button),
        &i18n("Remove “{provider}”?").replace("{provider}", &name),
        &i18n(
            "Its address and saved password are deleted too. To use it again, you will need to type them.",
        ),
        &i18n("Remove"),
        &i18n("Cancel"),
        move |remove| {
            if remove {
                remove_provider(index, &store, &list, &note, &sender);
            }
        },
    );
}

/// Remove the provider at `index`, its cached channels and the keyring item it
/// named.
fn remove_provider(
    index: usize,
    store: &Rc<RefCell<IptvProviderStore>>,
    list: &glib::WeakRef<gtk::ListBox>,
    note: &glib::WeakRef<gtk::Label>,
    sender: &ComponentSender<VideoIptvBrowser>,
) {
    let removed = store.borrow().providers.get(index).cloned();
    store.borrow_mut().remove(index);
    let _ = sender
        .input_sender()
        .send(VideoIptvBrowserInput::ProviderRemoved(index));
    if let Some(provider) = removed {
        forget_list(&provider, store);
        forget_secret(provider.secret_id, store, note.clone());
    }
    if let (Some(list), Some(note)) = (list.upgrade(), note.upgrade()) {
        rebuild_list(&list, store, &note, sender);
    }
}

/// Delete the cached list of `provider` unless another entry has it too.
fn forget_list(provider: &IptvProvider, store: &Rc<RefCell<IptvProviderStore>>) {
    let identity = provider_identifier(provider);
    let shared = store
        .borrow()
        .providers
        .iter()
        .any(|other| provider_identifier(other) == identity);
    if !shared {
        super::cache::retire(&identity);
    }
}

/// Delete the keyring item `secret_id` no provider names any more, once the
/// providers file that drops it is written, and show `note` when the keyring
/// keeps it. While the file still names the item, the item stays.
fn forget_secret(
    secret_id: String,
    store: &Rc<RefCell<IptvProviderStore>>,
    note: glib::WeakRef<gtk::Label>,
) {
    if secret_id.is_empty() {
        return;
    }
    super::once_saved(store, move || clear_secret(secret_id, note));
}

fn clear_secret(secret_id: String, note: glib::WeakRef<gtk::Label>) {
    big_media_runtime::saving::acknowledged_task(
        true,
        move || SecretService.clear(&secret_id),
        move |result| {
            if result.is_err()
                && let Some(note) = note.upgrade()
            {
                note.set_visible(true);
            }
        },
    );
}

fn source_icon(source: &IptvKind) -> &'static str {
    match source {
        IptvKind::M3uUrl { .. } => "network-transmit-receive-symbolic",
        IptvKind::M3uLocal { .. } => "folder-documents-symbolic",
        IptvKind::Xtream { .. } => "media-playback-start-symbolic",
    }
}

fn show_provider_form<F>(parent: Option<&adw::Dialog>, initial: IptvProvider, on_save: F)
where
    F: Fn(IptvProvider) + 'static,
{
    let form = big_gtk_kit::dialog::Dialog::builder(parent)
        .title(i18n("IPTV Provider"))
        .content_width(540)
        .content_height(520)
        .build();

    let page = BigDialogPage::scrolled_clamped(520, 420);
    let footer = BigDialogFooter::new(&BigDialogFooterSpec::new(i18n("Cancel"), i18n("Save")));
    let inputs = ProviderFormInputs::build(&initial);
    page.content().append(&inputs.content);
    let form_status = gtk::Label::builder()
        .wrap(true)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["caption"])
        .margin_top(6)
        .margin_start(12)
        .margin_end(12)
        .visible(false)
        .build();
    // Above the footer: the end of the scrolled form can be out of view.
    page.root().add_bottom_bar(&form_status);
    page.root().add_bottom_bar(footer.root());
    form.set_child(Some(&page.into_root()));

    footer.close_on_cancel(&form);
    inputs.clear_on_change(&form_status, footer.accept_button());

    let form_weak = form.downgrade();
    let status_weak = form_status.downgrade();
    let on_save = Rc::new(on_save);
    footer.accept_button().connect_clicked(move |button| {
        let mut provider = inputs.collect(&initial);
        if let Some(problem) = form_problem(&initial, &provider) {
            if let Some(status) = status_weak.upgrade() {
                show_form_status(&status, &problem, true);
            }
            return;
        }
        if provider.plaintext_secret().is_none() {
            // Closed first, so the focus is back in the list that saving fills.
            if let Some(f) = form_weak.upgrade() {
                f.close();
            }
            on_save(provider);
            return;
        }
        button.set_sensitive(false);
        // Closing now would leave the outcome to a form nobody sees: a later
        // success would still save what the person cancelled.
        if let Some(f) = form_weak.upgrade() {
            f.set_can_close(false);
        }
        if let Some(status) = status_weak.upgrade() {
            show_form_status(
                &status,
                &i18n("Saving the password in your keyring\u{2026}"),
                false,
            );
        }
        let button = button.downgrade();
        let status = status_weak.clone();
        let form = form_weak.clone();
        let on_save = on_save.clone();
        big_media_runtime::saving::acknowledged_task(
            true,
            move || {
                provider
                    .protect_secret(&SecretService)
                    .map(|()| provider)
            },
            move |result| {
                if let Some(f) = form.upgrade() {
                    f.set_can_close(true);
                }
                let problem = match result {
                    Ok(provider) => {
                        if let Some(f) = form.upgrade() {
                            f.close();
                        }
                        on_save(provider);
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => i18n(
                        "Your keyring cannot hold an address or password this long, so nothing was saved.",
                    ),
                    Err(_) => i18n(
                        "Could not save the password in your keyring, so nothing was saved. Unlock your keyring, then save again.",
                    ),
                };
                if let Some(status) = status.upgrade() {
                    show_form_status(&status, &problem, true);
                }
                if let Some(button) = button.upgrade() {
                    button.set_sensitive(true);
                }
            },
        );
    });

    form.present();
}

/// Show `text` above the form's buttons and have a screen reader say it.
fn show_form_status(status: &gtk::Label, text: &str, is_error: bool) {
    if is_error {
        status.add_css_class("error");
    } else {
        status.remove_css_class("error");
    }
    status.set_label(text);
    status.set_visible(true);
    announce_from_window(status, text, gtk::AccessibleAnnouncementPriority::Medium);
}

/// Field widgets of the provider form, kept together so the save handler can
/// read them and the type combo can toggle the relevant group's visibility.
struct ProviderFormInputs {
    content: gtk::Box,
    name_row: adw::EntryRow,
    type_row: gtk::DropDown,
    url_row: adw::EntryRow,
    path_row: adw::EntryRow,
    server_row: adw::EntryRow,
    username_row: adw::EntryRow,
    password_row: adw::PasswordEntryRow,
    ua_row: adw::EntryRow,
    referer_row: adw::EntryRow,
}

impl ProviderFormInputs {
    /// Hide `status` once a field changes: what it asks for may be there now.
    /// While `save` is off, it says that the saving goes on.
    fn clear_on_change(&self, status: &gtk::Label, save: &gtk::Button) {
        let clear = {
            let (status, save) = (status.downgrade(), save.downgrade());
            move || {
                if let (Some(status), Some(save)) = (status.upgrade(), save.upgrade())
                    && save.is_sensitive()
                {
                    status.set_visible(false);
                }
            }
        };
        for row in [
            self.name_row.upcast_ref::<gtk::Editable>(),
            self.url_row.upcast_ref(),
            self.path_row.upcast_ref(),
            self.server_row.upcast_ref(),
            self.username_row.upcast_ref(),
            self.password_row.upcast_ref(),
        ] {
            let clear = clear.clone();
            row.connect_changed(move |_| clear());
        }
        self.type_row.connect_selected_notify(move |_| clear());
    }

    fn build(initial: &IptvProvider) -> Self {
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .build();

        let name_group = BigPreferencesGroupSpec::untitled().build();
        let name_row = entry_row::build(adw::EntryRow::builder().title(i18n("Name")));
        name_row.set_text(&initial.name);
        name_group.add(&name_row);
        content.append(&name_group);

        let type_group = BigPreferencesGroupSpec::untitled().build();
        let initial_index = source_index(&initial.source);
        let (type_row_widget, type_row) = BigDropdownRow::new(
            BigDropdownRowSpec::new(
                i18n("Type"),
                [
                    i18n("M3U URL"),
                    i18n("Local M3U file"),
                    i18n("Xtream Codes"),
                ],
            )
            .selected(initial_index),
        )
        .into_parts();
        type_group.add(&type_row_widget);
        content.append(&type_group);

        let url_group = BigPreferencesGroupSpec::untitled().build();
        let url_row = entry_row::build(adw::EntryRow::builder().title(i18n("URL")));
        url_group.add(&url_row);

        let path_group = BigPreferencesGroupSpec::untitled().build();
        let path_row = entry_row::build(adw::EntryRow::builder().title(i18n("File path")));
        path_row.add_suffix(&choose_list_button(&path_row, &name_row));
        path_group.add(&path_row);

        let xtream_group = BigPreferencesGroupSpec::untitled().build();
        let server_row = entry_row::build(adw::EntryRow::builder().title(i18n("Server URL")));
        let username_row = entry_row::build(adw::EntryRow::builder().title(i18n("Username")));
        let password_row =
            entry_row::password(adw::PasswordEntryRow::builder().title(i18n("Password")));
        xtream_group.add(&server_row);
        xtream_group.add(&username_row);
        xtream_group.add(&password_row);

        match &initial.source {
            IptvKind::M3uUrl { url } => url_row.set_text(url),
            IptvKind::M3uLocal { path } => path_row.set_text(path),
            IptvKind::Xtream {
                server,
                username,
                password,
            } => {
                server_row.set_text(server);
                username_row.set_text(username);
                password_row.set_text(password);
            }
        }
        if !initial.secret_id.is_empty() {
            url_group.set_description(Some(&i18n(
                "The full address is saved in your keyring. Leave it as shown to keep it.",
            )));
            xtream_group.set_description(Some(&i18n(
                "The password is saved in your keyring. Leave Password empty to keep it.",
            )));
        }

        content.append(&url_group);
        content.append(&path_group);
        content.append(&xtream_group);

        let headers_group = BigPreferencesGroupSpec::new(i18n("HTTP Headers (Optional)")).build();
        let ua_row = entry_row::build(adw::EntryRow::builder().title(i18n("User-Agent")));
        ua_row.set_text(&initial.user_agent);
        let referer_row = entry_row::build(adw::EntryRow::builder().title(i18n("Referer")));
        referer_row.set_text(&initial.referer);
        headers_group.add(&ua_row);
        headers_group.add(&referer_row);
        content.append(&headers_group);

        wire_type_visibility(
            &type_row,
            &url_group,
            &path_group,
            &xtream_group,
            initial_index,
        );

        Self {
            content,
            name_row,
            type_row,
            url_row,
            path_row,
            server_row,
            username_row,
            password_row,
            ua_row,
            referer_row,
        }
    }

    /// Read the form into a provider. A typed password or address stays in
    /// plain text until saved.
    fn collect(&self, initial: &IptvProvider) -> IptvProvider {
        let source = match self.type_row.selected() {
            0 => IptvKind::M3uUrl {
                url: self.url_row.text().trim().to_string(),
            },
            1 => IptvKind::M3uLocal {
                path: self.path_row.text().trim().to_string(),
            },
            _ => IptvKind::Xtream {
                server: self.server_row.text().trim().to_string(),
                username: self.username_row.text().trim().to_string(),
                password: self.password_row.text().to_string(),
            },
        };
        IptvProvider {
            name: self.name_row.text().trim().to_string(),
            secret_id: kept_secret(initial, &source),
            source,
            user_agent: self.ua_row.text().trim().to_string(),
            referer: self.referer_row.text().trim().to_string(),
            order: 0,
        }
    }
}

/// Asks for the file of `path`, which names a provider that has no name yet.
fn choose_list_button(path: &adw::EntryRow, name: &adw::EntryRow) -> gtk::Button {
    let choose = tooltip::icon_button("folder-open-symbolic", &i18n("Choose File…"), &["flat"]);
    choose.set_valign(gtk::Align::Center);
    let (path, name) = (path.downgrade(), name.downgrade());
    choose.connect_clicked(move |choose| {
        let window = choose.root().and_downcast::<gtk::Window>();
        let request = FileRequest::open_file()
            .titled(i18n("Choose the M3U File"))
            .offering_suffixes(i18n("Playlist files"), M3U_EXTENSIONS);
        let (path, name) = (path.clone(), name.clone());
        file_dialog::present(window.as_ref(), request, move |answer| {
            let (Some(file), Some(path), Some(name)) = (
                file_dialog::local_path(answer),
                path.upgrade(),
                name.upgrade(),
            ) else {
                return;
            };
            let file = path_text(&file);
            if name.text().is_empty() {
                name.set_text(&file_stem_display_name(&file));
            }
            path.set_text(&file);
        });
    });
    choose
}

fn lost_login_text() -> String {
    i18n(
        "The address still shows *** in place of the username and password. Type the whole address again.",
    )
}

/// What to fill in or correct before `provider`, as typed over `initial`, can
/// be saved.
fn form_problem(initial: &IptvProvider, provider: &IptvProvider) -> Option<String> {
    if provider.name.is_empty() {
        return Some(i18n("Type a name for this provider."));
    }
    if let IptvKind::M3uLocal { path } = &provider.source
        && path.is_empty()
    {
        return Some(i18n("Choose the M3U file."));
    }
    address_problem(initial, provider)
}

/// Why the address of `provider`, as typed over `initial`, cannot be saved: it
/// lost the login it shows as `***`, is no web address, or puts a login where
/// it would be saved in plain text. An address left as it was keeps working.
fn address_problem(initial: &IptvProvider, provider: &IptvProvider) -> Option<String> {
    if provider.lost_its_login() {
        return Some(lost_login_text());
    }
    let (address, before) = match (&provider.source, &initial.source) {
        (IptvKind::M3uUrl { url }, IptvKind::M3uUrl { url: before }) => (url, before.as_str()),
        (IptvKind::Xtream { server, .. }, IptvKind::Xtream { server: before, .. }) => {
            (server, before.as_str())
        }
        (
            IptvKind::M3uUrl { url: address }
            | IptvKind::Xtream {
                server: address, ..
            },
            _,
        ) => (address, ""),
        (IptvKind::M3uLocal { .. }, _) => return None,
    };
    if !address.is_empty() && address == before {
        return None;
    }
    // The parser refuses a login with a raw slash, whose rest reads as a port.
    let parses = glib::Uri::parse(
        address,
        glib::UriFlags::PARSE_RELAXED | glib::UriFlags::ENCODED,
    )
    .is_ok();
    if !parses || !big_media_engines::url::is_http_url(address) {
        return Some(i18n(
            "Type a full web address, starting with http:// or https://.",
        ));
    }
    provider.server_has_login().then(|| {
        i18n("This program cannot keep a username and password written in the server address. Take them out, then save.")
    })
}

/// The keyring item `initial` names, while the form left its secret alone: the
/// redacted address as shown, or an empty Xtream password.
fn kept_secret(initial: &IptvProvider, source: &IptvKind) -> String {
    let kept = match (&initial.source, source) {
        (IptvKind::M3uUrl { url: before }, IptvKind::M3uUrl { url }) => url == before,
        (IptvKind::Xtream { .. }, IptvKind::Xtream { password, .. }) => password.is_empty(),
        _ => false,
    };
    if kept {
        initial.secret_id.clone()
    } else {
        String::new()
    }
}

/// Combo index for a source kind (URL = 0, local = 1, Xtream = 2).
fn source_index(source: &IptvKind) -> u32 {
    match source {
        IptvKind::M3uUrl { .. } => 0,
        IptvKind::M3uLocal { .. } => 1,
        IptvKind::Xtream { .. } => 2,
    }
}

/// Show only the input group matching the selected source type; re-sync on
/// every combo change.
fn wire_type_visibility(
    type_row: &gtk::DropDown,
    url_group: &adw::PreferencesGroup,
    path_group: &adw::PreferencesGroup,
    xtream_group: &adw::PreferencesGroup,
    initial_index: u32,
) {
    let url_weak = url_group.downgrade();
    let path_weak = path_group.downgrade();
    let xtream_weak = xtream_group.downgrade();
    let sync = move |selected: u32| {
        if let Some(g) = url_weak.upgrade() {
            g.set_visible(selected == 0);
        }
        if let Some(g) = path_weak.upgrade() {
            g.set_visible(selected == 1);
        }
        if let Some(g) = xtream_weak.upgrade() {
            g.set_visible(selected == 2);
        }
    };
    sync(initial_index);
    type_row.connect_selected_notify(move |row| sync(row.selected()));
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn saved(source: IptvKind) -> IptvProvider {
        IptvProvider {
            source,
            secret_id: SAVED.into(),
            ..IptvProvider::default()
        }
    }

    fn xtream(password: &str) -> IptvKind {
        IptvKind::Xtream {
            server: "http://panel".into(),
            username: "ana".into(),
            password: password.into(),
        }
    }

    #[test]
    fn untouched_secrets_stay_in_the_keyring() {
        let shown = "https://h/get.php?username=***&password=***";
        let list = saved(IptvKind::M3uUrl { url: shown.into() });
        assert_eq!(
            kept_secret(&list, &IptvKind::M3uUrl { url: shown.into() }),
            SAVED
        );
        assert_eq!(kept_secret(&saved(xtream("")), &xtream("")), SAVED);
    }

    #[test]
    fn unusable_addresses_are_refused() {
        let list = |url: &str| saved(IptvKind::M3uUrl { url: url.into() });
        let server = |server: &str| {
            saved(IptvKind::Xtream {
                server: server.into(),
                username: "ana".into(),
                password: "s3cret".into(),
            })
        };
        let lost = IptvProvider {
            secret_id: String::new(),
            ..list("https://h/get.php?password=***")
        };
        let kept = list("https://h/get.php?password=***");
        let proxied = server("http://ana:s3cret@panel:8080");
        for (before, typed, refused) in [
            (&kept, &kept, false),
            (&lost, &lost, true),
            (&kept, &list("https://new/get.php?password=s3cret"), false),
            (&kept, &list("ana:s3cret@h/list.m3u"), true),
            (&kept, &list(""), true),
            (&kept, &server("http://panel:8080"), false),
            (&kept, &server("http://panel:8080/#"), false),
            (&kept, &server("panel:8080"), true),
            (&kept, &server("http://ana:pa/ss@panel"), true),
            (&kept, &server("http://panel/get.php?password=s3cret"), true),
            (&kept, &proxied, true),
            (&proxied, &proxied, false),
        ] {
            let problem = address_problem(before, typed);
            assert_eq!(problem.is_some(), refused, "{:?}", typed.source.summary());
        }
    }

    #[test]
    fn unfilled_forms_are_refused() {
        let named = |name: &str, path: &str| IptvProvider {
            name: name.into(),
            source: IptvKind::M3uLocal { path: path.into() },
            ..IptvProvider::default()
        };
        let empty = IptvProvider::default();
        for (typed, refused) in [
            (named("", "/lists/tv.m3u"), true),
            (named("TV", ""), true),
            (named("TV", "/lists/tv.m3u"), false),
        ] {
            assert_eq!(form_problem(&empty, &typed).is_some(), refused);
        }
    }

    #[test]
    fn edited_secrets_drop_the_saved_item() {
        let list = saved(IptvKind::M3uUrl {
            url: "https://h/get.php?password=***".into(),
        });
        let edited = IptvKind::M3uUrl {
            url: "https://h/get.php?password=new".into(),
        };
        assert_eq!(kept_secret(&list, &edited), "");
        assert_eq!(kept_secret(&saved(xtream("")), &xtream("new")), "");
        assert_eq!(kept_secret(&saved(xtream("")), &edited), "");
        assert_eq!(kept_secret(&IptvProvider::default(), &xtream("")), "");
    }
}
