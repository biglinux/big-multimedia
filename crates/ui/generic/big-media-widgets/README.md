# big-media-widgets

Relm4/libadwaita widgets shared by `big-audio-player` and `big-video-player`
beyond big-gtk-kit's `big-relm4-components`, which holds the shared tooltip
buttons, dialog pages, preference groups, entry and spin rows, popover menus
and detail rows these build on.

The crate wraps libadwaita through Relm4/gtk-rs. It does not copy or vendor
libadwaita implementation code, CSS, screenshots, icons, or demo assets.
Before adding a component, check whether `relm4`, `relm4-components` or a
GTK/libadwaita widget already solves it.

## Modules

- `display`: sleep timer dialog and texture conversion.
- `feedback`: context and hover popovers.
- `input`: slider, dropdown rows, the spin button row, shortcut
  capture/dialog, and the zone-layout editor.
- `layout`: media window chrome and sidebar, dialogs, flat action popovers,
  toolbar panes, zone applier.
- `list`: `AdwActionRow` derivatives.
- `time`, `theme`, `i18n`: small shared helpers.

## Validate a change

```sh
cargo test --locked -p big-media-widgets
```

The `#[ignore]`d widget tests need an isolated Wayland session;
[CONTRIBUTING](../../../../CONTRIBUTING.md#build-and-check) shows how to run them.

## License

MIT
