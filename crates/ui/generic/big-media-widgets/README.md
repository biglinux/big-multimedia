# big-media-widgets

Relm4 and libadwaita widgets that `big-audio-player` and `big-video-player`
share. They build on `big-relm4-components` of big-gtk-kit, which holds the
simpler ones: tooltip buttons, dialog pages, preference groups, rows and menus.

The crate wraps libadwaita through Relm4/gtk-rs. It does not copy or vendor
libadwaita implementation code, CSS, screenshots, icons, or demo assets.
Before adding a component, check whether `relm4`, `relm4-components` or a
GTK/libadwaita widget already solves it.

## Modules

- `display`: the sleep timer dialog.
- `feedback`: context and hover popovers.
- `input`: button content, dropdown and spin rows, shortcut capture and its
  dialog, and the zone-layout editor.
- `layout`: media window chrome, dialogs, flat action popovers, menu sections,
  zone applier.
- `list`: `AdwActionRow` derivatives, and the focus of a list filled again.
- `time`, `theme`, `i18n`: small shared helpers.

## Validate a change

```sh
cargo test --locked -p big-media-widgets
```

The `#[ignore]`d widget tests need an isolated Wayland session;
[Testing](../../../../docs/testing.md) shows how to run them.

## License

MIT
