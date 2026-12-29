# Releasing widgets

What keeps a closed GTK widget in memory in these programs, and the test that
checks each case.

A widget that is closed must be finalized (its memory released), and every timer
it started must be removed. Neither shows when the program ends, so the tests
watch the finalization itself, through data attached to the object. A weak
reference that went away only proves the widget was disposed. Run the tests as
[Testing](testing.md#tests-that-open-windows) says.

## Closures

A closure connected to a widget lives as long as the widget. When it also holds
the widget, neither ever goes.

- **Timeline controllers** take their widget from the signal's argument. Holding
  the drawing area would also keep the list of segments:
  `crates/ui/media/big-player-ui/tests/timeline_lifetime.rs`.
- **An entry and its accept button** must not hold each other. A check shared by
  both holds them weakly; in Open URL and Go to Time it holds the button weakly,
  because the button already holds the entry. A dialog that asks for one name uses
  `big_media_widgets::layout::name_prompt::prompt_name`:
  `closed_prompts_finalize_their_entry_and_buttons`.
- **Filters** hold their slider or list weakly, since that control holds the
  closure that applies it: `filter_controls_release_the_backend`.
- **The sleep timer** must not clone `BigSleepTimerSetupPage`, which owns the
  button the closure is connected to: `wired_sleep_timer_pages_finalize`.
- **The video sidebar** keeps its filter in the state the filter reads, so the
  filter holds that state weakly: `closed_sidebar_releases_its_state`.
- **A handler on the application** outlives the window: disconnect it when the
  window goes. A weak reference still keeps the memory of an `Arc` until then.

## Timers and late answers

- Closing the audio player removes its sleep timer even while it counts:
  `closing_audio_releases_the_sleep_timer`.
- Closing the downloads removes their progress timer; hiding the panel does not:
  `dropping_download_panel_removes_progress_source`.
- A radio search may answer after the panel closed. Send answers with the fallible
  `input_sender().send`.
- The radio panel asks the network for nothing until it is shown the first time, and
  not again after that: `radio_discovery_waits_for_first_map`.
- Preparing a recording runs in a worker. Its answer is dropped when a newer request
  or another station came meanwhile.

## What GTK also holds

- **A context menu** uses `big_gtk_kit::popover::auto_unparent_on_close`. It
  detaches once the chosen action has run, and holds the parent until then, so an
  action may close the window.
- **The preview over the seek bar** is removed in `Drop`, before `GtkStack` disposes
  its pages. A `destroy` handler is too late: GTK 4.22 loops on a child that is not a
  page. `embedded_video_finalizes_after_close` checks it.
- **A style sheet** for one widget uses
  `big_gtk_kit::css::add_provider_for_widget_lifetime`. One rewritten while the
  widget lives (colors, contrast, the background) uses
  `big_media_widgets::theme::CssSlot`, which replaces its rules in place.
- **The playlist window** of the audio player is hidden, not closed, and destroyed with
  its component, even when it was never shown:
  `hidden_playlist_window_finalizes_with_its_controller`.

## Files being written

A download goes to a `StagedFile` and gets its name only when complete. The worker
that writes it removes what is left of a cancelled one; closing the panel cancels
it.
