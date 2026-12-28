//! What is heard along with other sound: the sound of videos on top of the
//! picture, and a song.

use std::path::Path;
use std::process::Command;

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

/// Seconds in which a song fades away at its end.
const FADE: f64 = 3.0;
/// Seconds in which an insert begins and ends, or it would click.
const EDGE: f64 = 0.01;

/// Sounds that go along with another.
pub(crate) struct Added<'a> {
    pub(crate) inserts: Vec<Insert<'a>>,
    pub(crate) song: Option<Song<'a>>,
    /// How long the other sound lasts, 0 when unknown.
    pub(crate) seconds: f64,
    /// Of the other sound, and of all together.
    pub(crate) rate: u32,
    /// Two at least.
    pub(crate) channels: u32,
}

/// A part of the sound of a file, heard at some moment.
pub(crate) struct Insert<'a> {
    pub(crate) path: &'a Path,
    /// FFmpeg's index of its stream.
    pub(crate) stream: u32,
    /// The second of the file that is heard first.
    pub(crate) from: f64,
    pub(crate) lasts: f64,
    /// The second of the other sound at which it begins.
    pub(crate) at: f64,
    /// 1 is as it was recorded.
    pub(crate) volume: f64,
}

/// A song under the other sound.
pub(crate) struct Song<'a> {
    pub(crate) path: &'a Path,
    /// FFmpeg's index of its stream.
    pub(crate) stream: u32,
    /// 1 is as it was recorded.
    pub(crate) volume: f64,
    /// It makes room while someone speaks.
    pub(crate) is_lower_under_voices: bool,
    pub(crate) repeats: bool,
    /// The second of the other sound at which it begins.
    pub(crate) at: f64,
    /// Seconds until it has faded away. `None` when the other sound does not
    /// tell how long it is.
    pub(crate) lasts: Option<f64>,
}

impl Added<'_> {
    pub(crate) fn is_empty(&self) -> bool {
        self.inserts.is_empty() && self.song.is_none()
    }

    /// Have `command` open them.
    pub(crate) fn open(&self, command: &mut Command) {
        for insert in &self.inserts {
            let (from, lasts) = (insert.from.max(0.0), insert.lasts);
            command
                .args(["-ss", &format!("{from:.6}"), "-t", &format!("{lasts:.6}")])
                .args(LOCAL_INPUT_PROTOCOLS)
                .arg("-i")
                .arg(insert.path);
        }
        if let Some(song) = &self.song {
            if song.repeats {
                command.args(["-stream_loop", "-1"]);
            }
            command.args(LOCAL_INPUT_PROTOCOLS).arg("-i").arg(song.path);
        }
    }

    /// The graph that joins them, which are the inputs from `number` on, to the
    /// sound `[alone]`, as long as that is.
    pub(crate) fn graph(&self, number: usize) -> String {
        let Self {
            inserts,
            song,
            rate,
            channels,
            ..
        } = self;
        let mut graph = format!(
            "[alone]aformat=sample_fmts=fltp:sample_rates={rate}:channel_layouts={channels}c"
        );
        if !inserts.is_empty() {
            let mut heard = String::new();
            for (place, insert) in inserts.iter().enumerate() {
                heard += &self.insert(insert, number + place);
                heard += &format!("[insert{place}];");
            }
            graph += &format!("[main];{heard}[main]");
            for place in 0..inserts.len() {
                graph += &format!("[insert{place}]");
            }
            let count = inserts.len() + 1;
            graph += &format!("amix=inputs={count}:duration=first:normalize=0");
        }
        if let Some(song) = song {
            graph += &self.under(song, number + inserts.len());
        }
        graph + ",alimiter=limit=0.98:level=0:latency=1"
    }

    /// The filters of `insert`, which is the input `number`.
    fn insert(&self, insert: &Insert<'_>, number: usize) -> String {
        let Self { rate, channels, .. } = self;
        let Insert {
            stream,
            lasts,
            at,
            volume,
            ..
        } = insert;
        let edge = EDGE.min(lasts / 4.0);
        let end = lasts - edge;
        let samples = (at * f64::from(*rate)).round();
        // Beside the front ones, the channels of the other sound hear nothing.
        let wide = if *channels > 2 {
            format!(",pan={channels}c|c0=c0|c1=c1")
        } else {
            String::new()
        };
        format!(
            "[{number}:{stream}]aresample=async=1:first_pts=0,\
             aformat=sample_fmts=fltp:sample_rates={rate}:channel_layouts=stereo,\
             volume={volume},afade=t=in:d={edge:.6},afade=t=out:st={end:.6}:d={edge:.6},\
             adelay={samples}S:all=1{wide}"
        )
    }

    /// The filters that go on with `song`, the input `number`, under the sound
    /// before them.
    fn under(&self, song: &Song<'_>, number: usize) -> String {
        let Self { rate, channels, .. } = self;
        let Song {
            stream,
            volume,
            at,
            lasts,
            ..
        } = song;
        let mut heard = format!(
            "[{number}:{stream}]aformat=sample_fmts=fltp:sample_rates={rate}:\
             channel_layouts=stereo,volume={volume}"
        );
        if let Some(lasts) = lasts {
            let fade = FADE.min(lasts / 4.0);
            let start = lasts - fade;
            heard += &format!(",afade=t=out:st={start:.6}:d={fade:.6}");
        }
        if *at > 0.0 {
            let samples = (at * f64::from(*rate)).round();
            heard += &format!(",adelay={samples}S:all=1");
        }
        let both = if song.is_lower_under_voices {
            let lower = "sidechaincompress=threshold=0.02:ratio=6:attack=40:release=900";
            format!(
                ",asplit[other][heard];[heard]highpass=f=200,lowpass=f=3400[voices];\
                 {heard},apad[loud];[loud][voices]{lower}[song]"
            )
        } else {
            format!("[other];{heard},apad[song]")
        };
        // `amix` would bring the other sound to the channels of the song.
        let sums = (0..*channels).map(|channel| match channel {
            0 | 1 => format!("|c{channel}=c{channel}+c{}", channels + channel),
            _ => format!("|c{channel}=c{channel}"),
        });
        let sums: String = sums.collect();
        format!("{both};[other][song]amerge=inputs=2,pan={channels}c{sums}")
    }
}
