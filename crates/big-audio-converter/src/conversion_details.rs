//! How the conversion of a file of the queue goes, or went.

use adw::prelude::*;
use big_converter_ui::{Details, Told};
use big_media_convert::{Error, Outcome};
use big_media_data::i18n::i18n;

use crate::queue::{EntryState, QueueEntry};

/// Bytes of the technical words shown apart from the log, which has them all.
const MOST_TECHNICAL: usize = 1024;

/// Show over `parent` how the conversion of `entry` goes.
pub fn show(parent: &impl IsA<gtk::Widget>, entry: &QueueEntry) -> Details {
    let state = entry.state();
    let technical = technical(&state).map(|text| Told {
        title: i18n("Technical Details"),
        text,
    });
    let told: Vec<_> = technical.into_iter().collect();
    Details::show(parent, state.title(), &text(&state), &told, &state.log)
}

/// How it goes, and what there is to know of how it went.
#[must_use]
pub fn text(state: &EntryState) -> String {
    let status = status(state);
    let more: Vec<_> = match &state.outcome {
        None => Vec::new(),
        Some(Ok(made)) => {
            let original = made.original.iter().map(|original| &original.message);
            made.warnings.iter().chain(original).cloned().collect()
        }
        Some(Err(error)) => vec![error.to_string()],
    };
    let lines = std::iter::once(status).chain(more);
    let lines: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
    lines.join("\n")
}

/// How it goes, in a few words.
#[must_use]
pub fn status(state: &EntryState) -> String {
    match (&state.outcome, state.progress) {
        (Some(Ok(made)), _) if !made.warnings.is_empty() => i18n("Converted with warnings"),
        (Some(Ok(made)), _) if made.original.as_ref().is_some_and(|it| it.is_kept) => {
            i18n("Converted, original kept")
        }
        (Some(Ok(_)), _) => i18n("Converted"),
        (Some(Err(Error::Cancelled)), _) => i18n("Cancelled"),
        (Some(Err(Error::Failed { .. })), _) => i18n("Failed"),
        (None, Some(progress)) if progress > 0.0 => {
            let percent = (progress * 100.0) as u32;
            i18n("Converting, {percent}%").replace("{percent}", &percent.to_string())
        }
        (None, _) => i18n("Waiting"),
    }
}

/// Whether all went as asked.
#[must_use]
pub fn went_well(outcome: &Outcome) -> bool {
    matches!(outcome, Ok(made) if made.warnings.is_empty()
        && !made.original.as_ref().is_some_and(|original| original.is_kept))
}

fn technical(state: &EntryState) -> Option<String> {
    let text = match state.outcome.as_ref()? {
        Ok(made) => made.notes.join("\n\n"),
        // Its last lines say what ended it.
        Err(Error::Failed { details, .. }) => {
            let from = details.len().saturating_sub(MOST_TECHNICAL);
            details[details.ceil_char_boundary(from)..].to_owned()
        }
        Err(Error::Cancelled) => String::new(),
    };
    Some(text).filter(|text| !text.is_empty())
}
