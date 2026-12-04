//! Process-local text hook for reusable GTK components.
//!
//! Components inside this crate never bind a gettext domain directly so
//! they can ship in a shared crate. Each app installs a translator
//! function via [`install_media_components_translator`] at startup, and
//! [`text`] funnels every UI string through it.

use std::cell::RefCell;
use std::rc::Rc;

type Translator = Rc<dyn Fn(&str) -> String>;

thread_local! {
    static TRANSLATOR: RefCell<Option<Translator>> = RefCell::new(None);
}

/// Install a translator callback for the current thread.
///
/// Subsequent calls to [`text`] route through `translator`. The closure
/// is stored as an `Rc<dyn Fn>` so it must be cheap to share. Repeated
/// calls replace the previously installed translator.
///
/// # Examples
///
/// ```
/// use big_media_components::install_media_components_translator;
///
/// install_media_components_translator(|message| {
///     // Hand off to gettext, fluent, or any other backend.
///     message.to_string()
/// });
/// ```
pub fn install_media_components_translator<F>(translator: F)
where
    F: Fn(&str) -> String + 'static,
{
    replace_media_components_translator(Some(Rc::new(translator)));
}

fn replace_media_components_translator(translator: Option<Translator>) {
    TRANSLATOR.with(|slot| {
        *slot.borrow_mut() = translator;
    });
}

#[cfg(test)]
fn clear_media_components_translator_for_tests() {
    replace_media_components_translator(None);
}

/// Marks a literal for `xgettext` without translating it, for text kept in a
/// const and shown later through [`text`].
#[must_use]
pub const fn gettext_noop(message: &'static str) -> &'static str {
    message
}

/// `value` with `places` decimals, written with the decimal separator of the
/// interface language ("1,5" in Portuguese). The players run with the C
/// numeric locale that libmpv requires, so the separator comes from the catalog.
#[must_use]
pub fn decimal_text(value: f64, places: usize) -> String {
    let separator = ptext("decimal separator", ".");
    format!("{value:.places$}").replace('.', &separator)
}

/// `text` read as a number written as [`decimal_text`] writes it; a point is
/// read as the separator too, as people type either.
#[must_use]
pub fn parse_decimal_text(text: &str) -> Option<f64> {
    let separator = ptext("decimal separator", ".");
    text.trim().replace(separator.as_str(), ".").parse().ok()
}

/// `msgid` within `context`, as gettext's `pgettext` looks it up: the catalog
/// keys it as `context` and `msgid` joined by U+0004, and an untranslated key
/// gives back `msgid` alone.
#[must_use]
pub fn ptext(context: &str, msgid: &str) -> String {
    let key = format!("{context}\u{4}{msgid}");
    let translated = text(&key);
    if translated == key {
        msgid.to_string()
    } else {
        translated
    }
}

/// Translate `message` through the currently installed translator.
///
/// Returns `message.to_string()` when no translator has been installed,
/// keeping widgets usable in plain English during early startup and in
/// crate-local unit tests.
#[must_use]
pub fn text(message: &str) -> String {
    TRANSLATOR.with(|slot| {
        slot.borrow()
            .as_ref()
            .map_or_else(|| message.to_string(), |translator| translator(message))
    })
}

#[cfg(test)]
mod tests {
    use super::{
        clear_media_components_translator_for_tests, decimal_text,
        install_media_components_translator, parse_decimal_text, ptext, text,
    };

    #[test]
    fn text_returns_original_message_without_installed_translator() {
        clear_media_components_translator_for_tests();

        assert_eq!(text("Volume"), "Volume");
    }

    #[test]
    fn installed_translator_receives_message_text() {
        clear_media_components_translator_for_tests();
        install_media_components_translator(|message| format!("translated:{message}"));

        assert_eq!(text("Volume"), "translated:Volume");
    }

    #[test]
    fn repeated_install_replaces_previous_translator() {
        clear_media_components_translator_for_tests();
        install_media_components_translator(|message| format!("first:{message}"));
        install_media_components_translator(|message| format!("second:{message}"));

        assert_eq!(text("Volume"), "second:Volume");
    }

    #[test]
    fn context_text_falls_back_to_msgid() {
        clear_media_components_translator_for_tests();
        install_media_components_translator(|message| match message {
            "decimal separator\u{4}." => ",".to_string(),
            other => other.to_string(),
        });

        let (context, other, msgid) = ("decimal separator", "other context", ".");
        assert_eq!(ptext(context, msgid), ",");
        assert_eq!(ptext(other, msgid), ".");
        clear_media_components_translator_for_tests();
    }

    #[test]
    fn decimals_follow_interface_separator() {
        clear_media_components_translator_for_tests();
        install_media_components_translator(|message| match message {
            "decimal separator\u{4}." => ",".to_string(),
            other => other.to_string(),
        });

        assert_eq!(decimal_text(-2.5, 1), "-2,5");
        assert_eq!(parse_decimal_text(" -2,5 "), Some(-2.5));
        assert_eq!(parse_decimal_text("2.5"), Some(2.5));
        assert_eq!(parse_decimal_text("dois"), None);
        clear_media_components_translator_for_tests();
    }
}
