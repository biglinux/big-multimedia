//! How the conversion of a video goes, or went.

use std::iter::once;

use adw::prelude::*;
use big_converter_ui::{Details, Told};
use big_media_components::player_chrome::percent_text;
use big_media_convert::{EncodedBy, Error};
use big_media_data::i18n::i18n;
use big_media_widgets::time::{duration_hm, time_left};

use crate::queue::{EntryState, QueueEntry, Work};

/// Bytes of the technical words shown apart from the log, which has them all.
const MOST_TECHNICAL: usize = 1024;

/// Show over `parent` how the conversion of `entry` goes.
pub fn show(parent: &impl IsA<gtk::Widget>, entry: &QueueEntry) -> Details {
    let state = entry.state();
    let mut told = Vec::new();
    let mut tell = |title: String, text: String| {
        if !text.is_empty() {
            told.push(Told { title, text });
        }
    };
    match &state.outcome {
        Some(Ok(made)) => {
            if let Some(by) = &made.encoded_by {
                tell(i18n("Converted with"), encoder(by));
            }
            if let Some(took) = state.took {
                let time = duration_hm(took.as_secs_f64().max(1.0));
                let told: Vec<_> = once(time).chain(quickness(&state)).collect();
                tell(i18n("Time taken"), told.join(", "));
            }
            let subtitles = state.source().map(|source| source.subtitles());
            let losses: Vec<_> = (made.losses.iter())
                .map(|loss| loss.told(subtitles.unwrap_or_default()))
                .collect();
            tell(i18n("What changed"), losses.join("\n"));
            if let Some(original) = &made.original {
                tell(i18n("The original"), original.message.clone());
            }
            if let Some(EncodedBy::ProcessorInstead(Error::Failed { details, .. })) =
                &made.encoded_by
            {
                tell(i18n("Technical Details"), end_of(details).to_owned());
            }
        }
        Some(Err(Error::Failed { details, .. })) => {
            // Its last lines say what ended it.
            tell(i18n("Technical Details"), end_of(details).to_owned());
        }
        // Nobody is told of a conversion they cancelled.
        Some(Err(Error::Cancelled)) | None => {}
    }
    Details::show(parent, &state.title(), &text(&state), &told, &state.log)
}

/// How it goes, and why when it did not go well.
#[must_use]
pub fn text(state: &EntryState) -> String {
    match (&state.outcome, &state.work) {
        (Some(Ok(_)), _) => i18n("Converted"),
        (Some(Err(error)), _) => error.to_string(),
        (None, Some(Work::Running(_))) => running(state).join(", "),
        (None, _) => i18n("Waiting"),
    }
}

/// How far a running conversion got, how long it still takes and how quick it
/// is, as far as each can be told.
#[must_use]
pub fn running(state: &EntryState) -> Vec<String> {
    let Some(Work::Running(pace)) = &state.work else {
        return Vec::new();
    };
    let fraction = pace.fraction();
    if fraction >= 1.0 {
        return vec![i18n("Checking the new video")];
    }
    let mut told = vec![percent_text((fraction * 100.0).floor())];
    told.extend(pace.left().map(time_left));
    told.extend(quickness(state));
    told
}

/// How quick FFmpeg is, which counts none until it has something to count.
#[must_use]
pub fn quickness(state: &EntryState) -> Option<String> {
    let frames = state.frames_per_second.filter(|frames| *frames >= 1.0)?;
    let text = i18n("{count} frames per second");
    Some(text.replace("{count}", &format!("{frames:.0}")))
}

fn encoder(by: &EncodedBy) -> String {
    match by {
        EncodedBy::Card => i18n("The video card"),
        EncodedBy::Processor => i18n("The processor"),
        EncodedBy::ProcessorInstead(_) => i18n("The processor, because the video card failed"),
    }
}

fn end_of(details: &str) -> &str {
    let from = details.len().saturating_sub(MOST_TECHNICAL);
    &details[details.ceil_char_boundary(from)..]
}
