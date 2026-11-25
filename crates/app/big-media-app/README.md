# big-media-app

GTK/libadwaita app helpers shared by `big-audio-player` and `big-video-player`.
GTK-free pieces live in `big-media-app-core` and are re-exported here; file
pickers come from big-gtk-kit's `big_relm4_components::file_dialog`.

## Modules

- `actions`, `desktop`: GIO action/accelerator installers, file manager and
  power actions.
- `containment`: panic containment for Relm4 `update()` bodies and glib
  callbacks.
- `keybindings`: shortcut parsing, overrides and accelerator labels.
- `mpris`: MPRIS2 D-Bus service.
- `tray`: system tray icon (StatusNotifierItem) with a menu.
- `widgets`: file drag-and-drop helpers.
- Re-exported: `files`, `recent_files`, `zone_layout`, `remote_control`
  (feature `remote-control`).

## Features

- `remote-control`: local HTTP remote-control endpoint.

## Validate a change

```sh
cargo test --locked -p big-media-app --all-features
```

The `#[ignore]`d tray test needs a session bus of its own;
[CONTRIBUTING](../../../CONTRIBUTING.md#build-and-check) gives the command.

## License

MIT
