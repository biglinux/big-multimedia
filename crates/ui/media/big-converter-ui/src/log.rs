//! What FFmpeg said of one file, kept for whoever looks for a cause.

use std::cell::RefCell;

use gtk::glib;
use gtk::prelude::*;

/// Bytes of text a file may have: a damaged one makes a line of each frame.
const MOST_TEXT: usize = 1 << 20;
/// The commands are in the first bytes, which always stay.
const FIRST_KEPT: usize = 64 << 10;

/// The commands that ran for a file and what they printed.
#[derive(Debug, Default)]
pub struct Log {
    text: RefCell<String>,
    /// Shows the text while someone looks at it.
    shown: glib::WeakRef<gtk::TextBuffer>,
}

impl Log {
    /// Add `line`. A text that got too long loses some of its middle.
    pub fn push(&self, line: &str) {
        let mut text = self.text.borrow_mut();
        let before = text.len();
        // GTK takes no text with a NUL in it.
        text.extend(line.chars().filter(|character| *character != '\0'));
        text.push('\n');
        let is_cut = text.len() > MOST_TEXT;
        if is_cut {
            let from = text.floor_char_boundary(FIRST_KEPT);
            let to = text.floor_char_boundary(MOST_TEXT / 2);
            text.replace_range(from..to, "\n…\n");
        }
        let Some(buffer) = self.shown.upgrade() else {
            return;
        };
        if is_cut {
            buffer.set_text(&text);
        } else {
            buffer.insert(&mut buffer.end_iter(), &text[before..]);
        }
    }

    /// All of it.
    #[must_use]
    pub fn text(&self) -> String {
        self.text.borrow().clone()
    }

    /// Whether nothing ran yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.borrow().is_empty()
    }

    /// The text for a view, which grows with it until the next call.
    pub(crate) fn buffer(&self) -> gtk::TextBuffer {
        let buffer = gtk::TextBuffer::builder()
            .text(self.text.borrow().as_str())
            .build();
        self.shown.set(Some(&buffer));
        buffer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_log_keeps_its_ends() {
        let log = Log::default();
        log.push("$ ffmpeg");
        for frame in 0..200_000 {
            log.push(&format!("damaged frame é {frame}"));
        }
        let text = log.text();
        assert!(text.len() <= MOST_TEXT);
        assert!(text.starts_with("$ ffmpeg\ndamaged frame é 0\n"));
        assert!(text.ends_with("damaged frame é 199999\n"));
    }
}
