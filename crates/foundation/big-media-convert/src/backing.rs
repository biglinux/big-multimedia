//! A song heard along with other sound.

use std::path::Path;
use std::process::Command;

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

/// Seconds in which it fades away, so that it ends with the other sound.
const FADE: f64 = 3.0;

/// The song, and the sound it goes along with.
pub(crate) struct Backing<'a> {
    pub(crate) path: &'a Path,
    /// FFmpeg's index of its stream.
    pub(crate) stream: u32,
    /// 1 is as it was recorded.
    pub(crate) volume: f64,
    /// It makes room while someone speaks.
    pub(crate) is_lower_under_voices: bool,
    pub(crate) repeats: bool,
    /// How long the other sound lasts, 0 when unknown.
    pub(crate) seconds: f64,
    /// Of the other sound, and of both together.
    pub(crate) rate: u32,
    /// Two at least.
    pub(crate) channels: u32,
}

impl Backing<'_> {
    /// Have `command` open it.
    pub(crate) fn open(&self, command: &mut Command) {
        if self.repeats {
            command.args(["-stream_loop", "-1"]);
        }
        command.args(LOCAL_INPUT_PROTOCOLS).arg("-i").arg(self.path);
    }

    /// The graph that joins it, which is the input `number`, to the sound
    /// `[alone]`, as long as that is.
    pub(crate) fn graph(&self, number: usize) -> String {
        let Self {
            stream,
            volume,
            rate,
            channels,
            ..
        } = self;
        let mut song = format!(
            "[{number}:{stream}]aformat=sample_fmts=fltp:sample_rates={rate}:\
             channel_layouts=stereo,volume={volume}"
        );
        if self.seconds > 0.0 {
            let fade = FADE.min(self.seconds / 4.0);
            let start = self.seconds - fade;
            song += &format!(",afade=t=out:st={start:.6}:d={fade:.6}");
        }
        let format =
            format!("aformat=sample_fmts=fltp:sample_rates={rate}:channel_layouts={channels}c");
        let (other, song) = if self.is_lower_under_voices {
            let lower = "sidechaincompress=threshold=0.02:ratio=6:attack=40:release=900";
            (
                format!("[alone]{format},asplit[other][heard]"),
                format!(
                    "[heard]highpass=f=200,lowpass=f=3400[voices];\
                     {song},apad[loud];[loud][voices]{lower}[song]"
                ),
            )
        } else {
            (
                format!("[alone]{format}[other]"),
                format!("{song},apad[song]"),
            )
        };
        // `amix` would bring the other sound to the channels of the song.
        let both = (0..*channels).map(|channel| match channel {
            0 | 1 => format!("|c{channel}=c{channel}+c{}", channels + channel),
            _ => format!("|c{channel}=c{channel}"),
        });
        let both: String = both.collect();
        format!(
            "{other};{song};[other][song]amerge=inputs=2,pan={channels}c{both},\
             alimiter=limit=0.98:level=0:latency=1"
        )
    }
}
