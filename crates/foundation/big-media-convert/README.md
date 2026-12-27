# big-media-convert

The engine of the BigLinux media converters: it turns a job (files, output
format, effects, marked parts) into finished files with FFmpeg as a separate
process. It uses no GTK.

## What it promises

- An output appears under its name only when it is complete, was decoded and
  has the rate, channels and precision asked for. It never replaces a file: a
  taken name gets a number.
- A source is removed only when every entry made from it was converted, FFmpeg
  read all of it, its sound and chapters are in the outputs and it holds nothing
  else but images. Anything else keeps it and says why. Tags and images the
  format cannot hold do not keep it: a note names them.
- A video keeps every track the new format has a place for, with its date, place,
  chapters and languages. `VideoSource::outlook` names the rest before anything
  runs, and a loss nobody accepted keeps the source.
- Parts of an encoded picture begin and end where its frames meet, and the sound,
  chapters and text subtitles follow them. A cut video always keeps its source.
- A video with a `SizeLimit` is never larger, or it is refused. Several files
  begin at key frames and together hold every frame and sound of the video.
- Parts of a decoded sound are exact to the sample where the file tells the exact
  time of its packets. Raw AC-3, ADPCM and Matroska round it: up to 3 ms. A copy
  of encoded sound can only be cut between its packets.
- `Cancel` ends the running programs at once and leaves no file behind.

## Modules

- `job`: what a job is, the public vocabulary.
- `batch`: files side by side, and what each one is told.
- `render`: the FFmpeg commands of one output, and the check of its result.
- `media`: what a source holds, and the marked parts within it.
- `encoding`: what each format takes.
- `filters`: the effects as FFmpeg filters.
- `output`: names, and putting files in place all or none.
- `originals`: when a source may go.
- `video`: whole videos. `source` reads what one holds, `streams` chooses what
  goes into the new file and what is lost, `parts` places the marked parts,
  `look` has the effects, light and colors, `picture` the order of the filters
  and the encoders, `sound` writes the sounds that change, `limit` finds how a
  video fits in a size, `command` has the FFmpeg runs and the check, `queue` one
  after another. `estimate` tells the size and time by encoding a tenth of a
  video, `borders` finds black borders and `still` takes one picture.
- `video_cut`: parts of a video saved without encoding all of it again.
- `peaks`: how loud a sound is all along it, to draw it.
- `pauses`: where a recording has speech.
- `process`: child processes, their progress, stalls and cancellation.

## Validate a change

```sh
cargo nextest run --locked -p big-media-convert
```

The tests in `tests/` run the installed FFmpeg.

## License

MIT
