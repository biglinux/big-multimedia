// SPDX-FileCopyrightText: 2026 BigLinux contributors
// SPDX-License-Identifier: MIT

//! System tray icon: a StatusNotifierItem with a `com.canonical.dbusmenu`
//! menu, the protocol of KDE Plasma's tray and GNOME's AppIndicator extension.
//!
//! The item lives on its own session-bus connection, like the MPRIS service:
//! dropping [`Tray`] closes it, and the tray host removes the icon when the
//! connection's name vanishes.

mod menu;

use std::cell::{OnceCell, RefCell};
use std::rc::Rc;

use glib::variant::{ObjectPath, ToVariant};
use gtk::{gio, glib};
use log::{debug, info, warn};

const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const MENU_INTERFACE: &str = "com.canonical.dbusmenu";

const ITEM_XML: &str = include_str!("item.xml");
const MENU_XML: &str = include_str!("menu.xml");

/// One entry of the tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayMenuItem {
    /// A clickable entry; clicking it sends [`TrayCommand::Menu`] with `action`.
    Action {
        /// Name the owner matches in [`TrayCommand::Menu`].
        action: String,
        /// Text shown in the menu.
        label: String,
        /// Optional themed icon next to the label.
        icon_name: Option<String>,
    },
    /// A line between groups of entries.
    Separator,
}

impl TrayMenuItem {
    /// A clickable entry without an icon.
    pub fn action(action: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Action {
            action: action.into(),
            label: label.into(),
            icon_name: None,
        }
    }

    /// The same entry with a themed icon.
    #[must_use]
    pub fn with_icon(self, icon: impl Into<String>) -> Self {
        match self {
            Self::Action { action, label, .. } => Self::Action {
                action,
                label,
                icon_name: Some(icon.into()),
            },
            Self::Separator => Self::Separator,
        }
    }
}

/// What the tray icon shows.
#[derive(Debug, Clone)]
pub struct TraySpec {
    /// Stable application id, e.g. the binary name.
    pub id: String,
    /// Name shown by the host, also the tooltip.
    pub title: String,
    /// Themed icon; a `-symbolic` name follows the panel's colors.
    pub icon_name: String,
    /// The menu opened by a right click.
    pub items: Vec<TrayMenuItem>,
}

/// A request from the tray host, delivered on the GTK main thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCommand {
    /// Primary (left) click on the icon.
    Activate,
    /// Secondary (middle) click on the icon.
    SecondaryActivate,
    /// A menu entry was clicked: its [`TrayMenuItem::Action`] `action`.
    Menu(String),
}

/// Receives the host's requests.
pub type TrayCallback = Rc<dyn Fn(TrayCommand)>;

fn interface(xml: &str) -> Result<gio::DBusInterfaceInfo, String> {
    let node = gio::DBusNodeInfo::for_xml(xml).map_err(|e| e.to_string())?;
    node.interfaces()
        .iter()
        .next()
        .cloned()
        .ok_or_else(|| "XML has no interface".to_owned())
}

fn no_pixmaps() -> glib::Variant {
    Vec::<(i32, i32, Vec<u8>)>::new().to_variant()
}

fn item_property(spec: &TraySpec, property: &str) -> Option<glib::Variant> {
    Some(match property {
        "Category" => "ApplicationStatus".to_variant(),
        "Id" => spec.id.to_variant(),
        "Title" => spec.title.to_variant(),
        "Status" => "Active".to_variant(),
        "WindowId" => 0_i32.to_variant(),
        "IconName" => spec.icon_name.to_variant(),
        "IconThemePath" | "OverlayIconName" | "AttentionIconName" | "AttentionMovieName" => {
            "".to_variant()
        }
        "IconPixmap" | "OverlayIconPixmap" | "AttentionIconPixmap" => no_pixmaps(),
        "ToolTip" => (
            String::new(),
            Vec::<(i32, i32, Vec<u8>)>::new(),
            spec.title.clone(),
            String::new(),
        )
            .to_variant(),
        "ItemIsMenu" => false.to_variant(),
        "Menu" => ObjectPath::try_from(MENU_PATH).ok()?.to_variant(),
        _ => return None,
    })
}

fn export_item(
    connection: &gio::DBusConnection,
    spec: &Rc<TraySpec>,
    command: &TrayCallback,
) -> Result<(), String> {
    let (spec, command) = (spec.clone(), command.clone());
    connection
        .register_object(ITEM_PATH, &interface(ITEM_XML)?)
        .method_call(move |_, _, _, _, method, _, invocation| {
            match method {
                "Activate" => command(TrayCommand::Activate),
                "SecondaryActivate" => command(TrayCommand::SecondaryActivate),
                // The host opens the menu itself; scrolling does nothing.
                "ContextMenu" | "Scroll" => {}
                _ => {
                    invocation.return_dbus_error(
                        "org.freedesktop.DBus.Error.UnknownMethod",
                        "Unknown StatusNotifierItem method",
                    );
                    return;
                }
            }
            invocation.return_value(None);
        })
        .property(move |_, _, _, _, property| {
            item_property(&spec, property).unwrap_or_else(|| "".to_variant())
        })
        .build()
        .map(drop)
        .map_err(|e| format!("item interface: {e}"))
}

fn menu_property(property: &str) -> glib::Variant {
    match property {
        "Version" => 3_u32.to_variant(),
        "TextDirection" => "ltr".to_variant(),
        "Status" => "normal".to_variant(),
        _ => Vec::<String>::new().to_variant(),
    }
}

/// Answer one dbusmenu call; the actions of clicked entries go to `clicked`,
/// sent once the menu is no longer borrowed.
fn handle_menu_method(
    items: &[TrayMenuItem],
    method: &str,
    params: &glib::Variant,
    clicked: &mut Vec<String>,
) -> Result<Option<glib::Variant>, &'static str> {
    let invalid = "Invalid arguments";
    match method {
        "GetLayout" => {
            let (parent, depth, names) = params.get::<(i32, i32, Vec<String>)>().ok_or(invalid)?;
            let node = menu::layout(items, parent, depth, &names).ok_or("Unknown menu id")?;
            Ok(Some((menu::REVISION, node).to_variant()))
        }
        "GetGroupProperties" => {
            let (ids, names) = params.get::<(Vec<i32>, Vec<String>)>().ok_or(invalid)?;
            let found: Vec<_> = ids
                .into_iter()
                .filter_map(|id| Some((id, menu::properties(items, id, &names)?)))
                .collect();
            Ok(Some((found,).to_variant()))
        }
        "GetProperty" => {
            let (id, name) = params.get::<(i32, String)>().ok_or(invalid)?;
            let value = menu::properties(items, id, &[name])
                .and_then(|properties| properties.into_values().next())
                .ok_or("Unknown menu property")?;
            Ok(Some((value,).to_variant()))
        }
        "Event" => {
            let (id, event, _, _) = params
                .get::<(i32, String, glib::Variant, u32)>()
                .ok_or(invalid)?;
            menu_event(items, id, &event, clicked);
            Ok(None)
        }
        "EventGroup" => {
            let events = params
                .get::<(Vec<(i32, String, glib::Variant, u32)>,)>()
                .ok_or(invalid)?
                .0;
            let mut errors = Vec::new();
            for (id, event, _, _) in events {
                if menu::item(items, id).is_none() {
                    errors.push(id);
                }
                menu_event(items, id, &event, clicked);
            }
            Ok(Some((errors,).to_variant()))
        }
        // Changes reach the host as ItemsPropertiesUpdated: nothing to
        // refresh before the menu opens.
        "AboutToShow" => Ok(Some((false,).to_variant())),
        "AboutToShowGroup" => Ok(Some((Vec::<i32>::new(), Vec::<i32>::new()).to_variant())),
        _ => Err("Unknown dbusmenu method"),
    }
}

fn menu_event(items: &[TrayMenuItem], id: i32, event: &str, clicked: &mut Vec<String>) {
    if event != "clicked" {
        return;
    }
    if let Some(TrayMenuItem::Action { action, .. }) = menu::item(items, id) {
        clicked.push(action.clone());
    }
}

fn export_menu(
    connection: &gio::DBusConnection,
    items: &Rc<RefCell<Vec<TrayMenuItem>>>,
    command: &TrayCallback,
) -> Result<(), String> {
    let (items, command) = (items.clone(), command.clone());
    connection
        .register_object(MENU_PATH, &interface(MENU_XML)?)
        .method_call(move |_, _, _, _, method, params, invocation| {
            let mut clicked = Vec::new();
            match handle_menu_method(&items.borrow(), method, &params, &mut clicked) {
                Ok(reply) => invocation.return_value(reply.as_ref()),
                Err(message) => {
                    invocation.return_dbus_error("org.freedesktop.DBus.Error.InvalidArgs", message);
                }
            }
            for action in clicked {
                command(TrayCommand::Menu(action));
            }
        })
        .property(|_, _, _, _, property| menu_property(property))
        .build()
        .map(drop)
        .map_err(|e| format!("menu interface: {e}"))
}

/// Announce the item to the tray host. The object path alone is enough: the
/// watcher pairs it with this connection's unique name.
fn register_with_watcher(connection: &gio::DBusConnection, shown: Rc<std::cell::Cell<bool>>) {
    connection.call(
        Some(WATCHER_NAME),
        WATCHER_PATH,
        WATCHER_NAME,
        "RegisterStatusNotifierItem",
        Some(&(ITEM_PATH,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
        move |result| match result {
            Ok(_) => {
                debug!("tray: registered with {WATCHER_NAME}");
                shown.set(true);
            }
            Err(e) => warn!("tray: {WATCHER_NAME} refused the icon: {e}"),
        },
    );
}

/// A tray icon; dropping it removes the icon.
pub struct Tray {
    /// Set once the connection is up and the icon is exported; its Drop
    /// removes the icon.
    service: Rc<OnceCell<TrayService>>,
    /// Whether a tray host took the icon and still runs.
    shown: Rc<std::cell::Cell<bool>>,
    /// The menu as the host reads it; [`Self::replace_item`] changes entries.
    items: Rc<RefCell<Vec<TrayMenuItem>>>,
    /// Aborted in Drop, which cancels a connection still being made.
    connecting: glib::JoinHandle<()>,
}

struct TrayService {
    connection: gio::DBusConnection,
    /// Stops watching for the tray host; run in Drop before the connection
    /// closes. gio does not export the watcher id's type, so it stays captured.
    unwatch: Option<Box<dyn FnOnce()>>,
}

impl Tray {
    /// Export the icon and its menu and show it in the tray, now or as soon as
    /// a tray host starts. The session bus is reached in the background; a
    /// failure is logged and leaves [`Self::is_shown`] false.
    pub fn new(spec: TraySpec, command: TrayCallback) -> Self {
        let service = Rc::new(OnceCell::new());
        let shown = Rc::new(std::cell::Cell::new(false));
        let items = Rc::new(RefCell::new(spec.items.clone()));
        let menu_items = items.clone();
        let slot = Rc::downgrade(&service);
        let watched = shown.clone();
        let connecting = glib::spawn_future_local(async move {
            let connection = match crate::mpris::private_session_bus().await {
                Ok(connection) => connection,
                Err(e) => {
                    warn!("tray: failed to connect a private session bus: {e}");
                    return;
                }
            };
            let Some(slot) = slot.upgrade() else {
                return;
            };
            let spec = Rc::new(spec);
            let exported = export_item(&connection, &spec, &command)
                .and_then(|()| export_menu(&connection, &menu_items, &command));
            if let Err(e) = exported {
                warn!("tray: failed to export {e}");
                connection.close(gio::Cancellable::NONE, |_| {});
                return;
            }
            // The host may start, restart or never run (GNOME without the
            // AppIndicator extension): register each time the watcher appears.
            let watcher = gio::bus_watch_name_on_connection(
                &connection,
                WATCHER_NAME,
                gio::BusNameWatcherFlags::NONE,
                {
                    let shown = watched.clone();
                    move |connection, _, _| register_with_watcher(&connection, shown.clone())
                },
                move |_, _| {
                    debug!("tray: no {WATCHER_NAME} on the session bus");
                    watched.set(false);
                },
            );
            info!("tray: icon {} exported", spec.icon_name);
            let _ = slot.set(TrayService {
                connection,
                unwatch: Some(Box::new(move || gio::bus_unwatch_name(watcher))),
            });
        });
        Self {
            service,
            shown,
            items,
            connecting,
        }
    }

    /// Put `item` in place of the entry with the same action; the host hears
    /// only of a real change. A separator, or an action the menu lacks,
    /// changes nothing.
    pub fn replace_item(&self, item: TrayMenuItem) {
        let TrayMenuItem::Action {
            action, icon_name, ..
        } = &item
        else {
            return;
        };
        let mut items = self.items.borrow_mut();
        let Some((index, slot)) = items.iter_mut().enumerate().find(
            |(_, old)| matches!(old, TrayMenuItem::Action { action: name, .. } if name == action),
        ) else {
            return;
        };
        if *slot == item {
            return;
        }
        let lost_icon = icon_name.is_none()
            && matches!(
                slot,
                TrayMenuItem::Action {
                    icon_name: Some(_),
                    ..
                }
            );
        let changed = menu::item_properties(&item);
        *slot = item;
        drop(items);
        // Before the icon is exported there is no host to tell: it reads the
        // new entry when it asks.
        let Some(service) = self.service.get() else {
            return;
        };
        let id = menu::id(index);
        let removed: Vec<(i32, Vec<String>)> = if lost_icon {
            vec![(id, vec!["icon-name".to_owned()])]
        } else {
            Vec::new()
        };
        if let Err(e) = service.connection.emit_signal(
            None,
            MENU_PATH,
            MENU_INTERFACE,
            "ItemsPropertiesUpdated",
            Some(&(vec![(id, changed)], removed).to_variant()),
        ) {
            warn!("tray: failed to announce the changed menu entry: {e}");
        }
    }

    /// Whether a tray host shows the icon now: with none (GNOME without the
    /// AppIndicator extension), a window hidden to the tray could not come
    /// back.
    #[must_use]
    pub fn is_shown(&self) -> bool {
        self.shown.get()
    }

    /// [`Self::is_shown`], readable where the tray itself is not at hand.
    #[must_use]
    pub fn shown_flag(&self) -> Rc<std::cell::Cell<bool>> {
        self.shown.clone()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.connecting.abort();
    }
}

impl Drop for TrayService {
    fn drop(&mut self) {
        // Unwatch before closing: a closed connection would call the vanished
        // handler with a NULL connection.
        if let Some(unwatch) = self.unwatch.take() {
            unwatch();
        }
        self.connection.close(gio::Cancellable::NONE, |_| {});
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    fn spec() -> TraySpec {
        TraySpec {
            id: "big-audio-player".into(),
            title: "Big Audio Player".into(),
            icon_name: "big-audio-player-tray-symbolic".into(),
            items: vec![
                TrayMenuItem::action("show", "Show"),
                TrayMenuItem::Separator,
                TrayMenuItem::action("quit", "Quit"),
            ],
        }
    }

    #[test]
    fn interface_xml_parses() {
        assert_eq!(
            interface(ITEM_XML).unwrap().name(),
            "org.kde.StatusNotifierItem"
        );
        assert_eq!(
            interface(MENU_XML).unwrap().name(),
            "com.canonical.dbusmenu"
        );
    }

    /// Each property of the XML and its type: gio offers no list to walk.
    fn declared_properties(xml: &str) -> Vec<(String, String)> {
        xml.lines()
            .filter_map(|line| {
                let line = line.trim().strip_prefix("<property name='")?;
                let (name, rest) = line.split_once('\'')?;
                let signature = rest.split("type='").nth(1)?.split('\'').next()?;
                Some((name.to_owned(), signature.to_owned()))
            })
            .collect()
    }

    #[test]
    fn every_item_property_matches_its_declared_type() {
        let spec = spec();
        let declared = declared_properties(ITEM_XML);
        assert_eq!(declared.len(), 16);
        for (name, signature) in declared {
            let value =
                item_property(&spec, &name).unwrap_or_else(|| panic!("{name} has no value"));
            assert_eq!(value.type_().as_str(), signature, "{name}");
        }
    }

    #[test]
    fn every_menu_property_matches_its_declared_type() {
        let declared = declared_properties(MENU_XML);
        assert_eq!(declared.len(), 4);
        for (name, signature) in declared {
            assert_eq!(menu_property(&name).type_().as_str(), signature, "{name}");
        }
    }

    #[test]
    fn clicking_an_entry_sends_its_action() {
        let mut clicked = Vec::new();
        let items = spec().items;
        let mut click = |id: i32, event: &str| {
            let params = (id, event, "".to_variant(), 0_u32).to_variant();
            handle_menu_method(&items, "Event", &params, &mut clicked).unwrap();
        };
        click(3, "clicked");
        click(1, "hovered");
        click(2, "clicked");
        click(9, "clicked");
        assert_eq!(clicked, ["quit"]);
    }

    #[test]
    fn menu_replies_match_the_declared_signatures() {
        let items = spec().items;
        let menu_interface = interface(MENU_XML).unwrap();
        // The out arguments of menu.xml.
        let calls = [
            (
                "GetLayout",
                (0_i32, -1_i32, Vec::<String>::new()).to_variant(),
                "(u(ia{sv}av))",
            ),
            (
                "GetGroupProperties",
                (vec![1_i32, 2], Vec::<String>::new()).to_variant(),
                "(a(ia{sv}))",
            ),
            ("GetProperty", (1_i32, "label").to_variant(), "(v)"),
            ("AboutToShow", (0_i32,).to_variant(), "(b)"),
            ("AboutToShowGroup", (vec![0_i32],).to_variant(), "(aiai)"),
            (
                "EventGroup",
                (vec![(1_i32, "opened", "".to_variant(), 0_u32)],).to_variant(),
                "(ai)",
            ),
        ];
        for (method, params, reply_type) in calls {
            assert!(
                menu_interface.lookup_method(method).is_some(),
                "{method} is not declared"
            );
            let reply = handle_menu_method(&items, method, &params, &mut Vec::new())
                .unwrap()
                .unwrap();
            assert_eq!(reply.type_().as_str(), reply_type, "{method}");
        }
    }

    const WATCHER_XML: &str = "<node><interface name='org.kde.StatusNotifierWatcher'>\
        <method name='RegisterStatusNotifierItem'><arg type='s' direction='in'/></method>\
        </interface></node>";

    pub(crate) fn iterate_until(done: impl Fn() -> bool) {
        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done() {
            assert!(std::time::Instant::now() < deadline, "timed out");
            // What `done` asks the bus about can change with nothing to iterate.
            if !context.iteration(false) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }

    pub(crate) fn call(
        connection: &gio::DBusConnection,
        dest: &str,
        path: &str,
        interface: &str,
        method: &str,
        params: glib::Variant,
    ) -> glib::Variant {
        let reply = Rc::new(RefCell::new(None));
        let slot = reply.clone();
        connection.call(
            Some(dest),
            path,
            interface,
            method,
            Some(&params),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
            move |result| *slot.borrow_mut() = Some(result),
        );
        iterate_until(|| reply.borrow().is_some());
        let result = reply.borrow_mut().take().unwrap();
        result.unwrap_or_else(|e| panic!("{interface}.{method}: {e}"))
    }

    /// A tray host registers the icon, reads it and clicks a menu entry.
    #[test]
    #[ignore = "needs its own session bus: dbus-run-session -- cargo test -p big-media-app tray -- --ignored"]
    fn tray_host_reads_and_clicks_icon() {
        let host = glib::MainContext::default()
            .block_on(crate::mpris::private_session_bus())
            .unwrap();
        let registered = Rc::new(RefCell::new(Vec::<(String, String)>::new()));
        let slot = registered.clone();
        host.register_object("/StatusNotifierWatcher", &interface(WATCHER_XML).unwrap())
            .method_call(move |_, sender, _, _, _, params, invocation| {
                let (service,) = params.get::<(String,)>().unwrap();
                slot.borrow_mut()
                    .push((sender.unwrap_or_default().to_owned(), service));
                invocation.return_value(None);
            })
            .build()
            .unwrap();
        let owned = Rc::new(RefCell::new(false));
        let flag = owned.clone();
        let owner = gio::bus_own_name_on_connection(
            &host,
            WATCHER_NAME,
            gio::BusNameOwnerFlags::NONE,
            move |_, _| *flag.borrow_mut() = true,
            |_, _| {},
        );
        iterate_until(|| *owned.borrow());

        let sent = Rc::new(RefCell::new(Vec::new()));
        let command: TrayCallback = {
            let sent = sent.clone();
            Rc::new(move |command| sent.borrow_mut().push(command))
        };
        // Dropped while still connecting: it never reaches the host.
        drop(Tray::new(spec(), Rc::new(|_| {})));
        let tray = Tray::new(spec(), command);
        // Changed before the icon is exported: the host reads it when it asks.
        tray.replace_item(TrayMenuItem::action("show", "Open"));
        iterate_until(|| !registered.borrow().is_empty());
        let (item, path) = registered.borrow()[0].clone();
        assert_eq!(path, ITEM_PATH);
        iterate_until(|| tray.is_shown());

        let all = call(
            &host,
            &item,
            ITEM_PATH,
            "org.freedesktop.DBus.Properties",
            "GetAll",
            ("org.kde.StatusNotifierItem",).to_variant(),
        );
        let properties = glib::VariantDict::new(Some(&all.child_value(0)));
        let icon = properties.lookup::<String>("IconName").unwrap();
        assert_eq!(icon.as_deref(), Some("big-audio-player-tray-symbolic"));

        let layout = call(
            &host,
            &item,
            MENU_PATH,
            MENU_INTERFACE,
            "GetLayout",
            (0_i32, -1_i32, Vec::<String>::new()).to_variant(),
        );
        assert_eq!(layout.child_value(1).child_value(2).n_children(), 3);
        call(
            &host,
            &item,
            MENU_PATH,
            MENU_INTERFACE,
            "Event",
            (3_i32, "clicked", "".to_variant(), 0_u32).to_variant(),
        );
        call(
            &host,
            &item,
            ITEM_PATH,
            "org.kde.StatusNotifierItem",
            "Activate",
            (0_i32, 0_i32).to_variant(),
        );
        assert_eq!(
            *sent.borrow(),
            [TrayCommand::Menu("quit".into()), TrayCommand::Activate]
        );
        // Every registration is kept, so a cancelled tray that still reached
        // the host shows up here.
        assert_eq!(registered.borrow().len(), 1);

        let updates = Rc::new(RefCell::new(Vec::new()));
        let subscription = {
            let updates = updates.clone();
            host.subscribe_to_signal(
                Some(&item),
                Some(MENU_INTERFACE),
                Some("ItemsPropertiesUpdated"),
                Some(MENU_PATH),
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| updates.borrow_mut().push(signal.parameters.clone()),
            )
        };
        // The bus has the match rule once a later call on the same
        // connection returns.
        call(
            &host,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetId",
            ().to_variant(),
        );
        let quit = |label: &str, icon: Option<&str>| {
            let item = TrayMenuItem::action("quit", label);
            match icon {
                Some(icon) => item.with_icon(icon),
                None => item,
            }
        };
        let update = |n: usize| {
            iterate_until(|| updates.borrow().len() > n);
            updates.borrow()[n]
                .get::<(
                    Vec<(i32, HashMap<String, glib::Variant>)>,
                    Vec<(i32, Vec<String>)>,
                )>()
                .unwrap()
        };
        tray.replace_item(quit("Leave", Some("application-exit-symbolic")));
        let (changed, removed) = update(0);
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].0, 3);
        assert_eq!(
            changed[0].1.get("label").and_then(glib::Variant::str),
            Some("Leave")
        );
        assert!(removed.is_empty());
        tray.replace_item(quit("Leave", None));
        let (_, removed) = update(1);
        assert_eq!(removed, [(3, vec!["icon-name".to_owned()])]);
        // An unchanged entry, a separator and an unknown action send nothing.
        tray.replace_item(quit("Leave", None));
        tray.replace_item(TrayMenuItem::Separator);
        tray.replace_item(TrayMenuItem::action("missing", "Missing"));
        let labels = call(
            &host,
            &item,
            MENU_PATH,
            MENU_INTERFACE,
            "GetGroupProperties",
            (vec![1_i32, 3], vec!["label".to_owned()]).to_variant(),
        );
        let labels: Vec<(i32, HashMap<String, glib::Variant>)> =
            labels.child_value(0).get().unwrap();
        let labels: Vec<_> = labels
            .iter()
            .map(|(id, properties)| (*id, properties["label"].str().unwrap().to_owned()))
            .collect();
        assert_eq!(labels, [(1, "Open".to_owned()), (3, "Leave".to_owned())]);
        assert_eq!(updates.borrow().len(), 2);
        drop(subscription);

        drop(tray);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let owned = call(
                &host,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "NameHasOwner",
                (item.as_str(),).to_variant(),
            );
            if !owned.child_value(0).get::<bool>().unwrap() {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the icon outlived its tray"
            );
        }
        gio::bus_unown_name(owner);
        let _ = host.close_sync(gio::Cancellable::NONE);
    }
}
