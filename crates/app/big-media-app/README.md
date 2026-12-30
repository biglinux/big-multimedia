# big-media-app

GTK/libadwaita app helpers shared by `big-audio-player` and `big-video-player`.
File pickers come from big-gtk-kit's `big_gtk_kit::file_dialog`.

## Modules

- `actions`, `desktop`: GIO action/accelerator installers, file manager and
  power actions.
- `files`: file-name sanitizing and display names.
- `keybindings`: `ShortcutDef` tables, the parser of the `custom-keybindings`
  setting (`parse_custom`, `serialize_custom`) and accelerator labels.
- `mpris`: MPRIS2 D-Bus service.
- `recent_files::RecentStore`: the recent-files list kept between sessions.
- `tray`: system tray icon (StatusNotifierItem) with a menu.
- `widgets`: file drag-and-drop helpers.
- `zone_layout`: `ZoneLayoutSpec` (which controls exist and how the bars are
  laid out) and `ZoneLayout` (the controls in each zone, in order, and the
  hidden ones).

## Validate a change

```sh
cargo test --locked -p big-media-app
```

The `#[ignore]`d tray and media key tests need a session bus of their own;
[Testing](../../../docs/testing.md#tray-and-media-keys) gives the command.

## License

MIT
