# big-media-convert

The engine of the BigLinux media converters: it turns a job (files, output
format, effects, marked segments) into finished files with FFmpeg as a separate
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

## Where to start

Every file opens with what it holds. `job` is the vocabulary: what is asked for and
what is told back. A sound goes through `batch`, which runs files side by side, and
`render`, which writes the FFmpeg commands and checks the result.

A whole video goes through `video`: `source` reads what it holds, `streams` chooses
what the new file takes and what is lost, `picture` and `sound` write the filters,
`command` runs FFmpeg and checks the result, and `queue` takes one video after
another. `film` joins several, and `limit` fits one in a size. `video_cut` saves
parts of a video without encoding all of it again.

`output` puts the files in place, all or none, and `originals` decides when a source
may go. `process` owns every child process, and `apart` runs a job in the program
without a window.

## Validate a change

```sh
cargo nextest run --locked -p big-media-convert
```

The tests in `tests/` run the installed FFmpeg.

## License

MIT
