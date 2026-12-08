# big-media-app-core

The display-free half of `big-media-app`: shortcut tables, recent files, file
names and the button-zone layout model.

## Entry points

- `keybindings`: `ShortcutDef` tables, `resolve_accels` and the parser of
  the `custom-keybindings` setting (`parse_custom`, `serialize_custom`).
- `recent_files::RecentStore`: the recent-files list kept between sessions.
- `zone_layout`: `ZoneLayoutSpec` (which controls exist and how the bars are
  laid out) and `ZoneLayout` (the controls in each zone, in order, and the
  hidden ones).
- `files`: file-name sanitizing and display names.

## Where it fits

`big-media-app` re-exports these modules unchanged and adds the GTK pieces (the
accelerator labels, dialogs, MPRIS, the tray). `big-media-widgets` uses
`zone_layout` and `keybindings` for its editors. The crate builds on
`big-os-kit` and links no GTK.

## Validate a change

```sh
cargo test --locked -p big-media-app-core
```

## License

MIT
