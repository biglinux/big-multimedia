//! Translated texts, and the names of languages and countries.

use std::ffi::OsString;
#[cfg(not(miri))]
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

#[cfg(not(miri))]
use gettextrs::{gettext, ngettext, pgettext};

#[must_use]
pub fn i18n(s: &str) -> String {
    #[cfg(miri)]
    {
        s.to_string()
    }
    #[cfg(not(miri))]
    {
        gettext(s)
    }
}

/// `msgid` within `context`, for an English word that means different things
/// in different places (the "Light" of picture quality is not a light color).
#[must_use]
pub fn pi18n(context: &str, msgid: &str) -> String {
    #[cfg(miri)]
    {
        let _ = context;
        msgid.to_string()
    }
    #[cfg(not(miri))]
    {
        pgettext(context, msgid)
    }
}

/// The domain of this program's texts and the folder of its catalogs, for a
/// program it starts; `None` before they are set.
#[must_use]
pub fn catalogs() -> Option<(OsString, PathBuf)> {
    #[cfg(miri)]
    {
        None
    }
    #[cfg(not(miri))]
    {
        let domain = gettextrs::getters::current_textdomain().ok()?;
        let folder = gettextrs::getters::domain_directory(domain.clone()).ok()?;
        Some((OsString::from_vec(domain), folder))
    }
}

/// Marks a msgid literal for `xgettext` extraction (keyword `gettext_noop`)
/// without translating it, for strings defined as `&'static str` in a const
/// or struct field and translated later via `i18n(var)`. Without this the
/// literal never reaches the catalog and renders untranslated.
#[must_use]
pub const fn gettext_noop(msgid: &'static str) -> &'static str {
    msgid
}

/// `singular`/`plural` are English forms; locale picks one based on `n`. Result
/// keeps `{}` placeholders for the caller to fill in.
#[must_use]
pub fn ni18n(singular: &str, plural: &str, n: u64) -> String {
    #[cfg(miri)]
    {
        if n == 1 {
            singular.to_string()
        } else {
            plural.to_string()
        }
    }
    #[cfg(not(miri))]
    {
        ngettext(singular, plural, u32::try_from(n).unwrap_or(u32::MAX))
    }
}

/// Gettext domain of the iso-codes package's country names.
#[cfg(not(miri))]
const ISO_3166_DOMAIN: &str = "iso_3166-1";

/// `country`, an English name from Radio Browser, in the person's language
/// through the iso-codes catalog when it is installed; otherwise as given.
#[must_use]
pub fn country_name(country: &str) -> String {
    for msgid in [country.to_owned(), iso_spelling(country)] {
        #[cfg(not(miri))]
        let translated = gettextrs::dgettext(ISO_3166_DOMAIN, msgid.as_str());
        #[cfg(miri)]
        let translated = msgid.clone();
        if translated != msgid {
            return translated;
        }
    }
    country.to_owned()
}

/// Gettext domain of the iso-codes package's language names.
#[cfg(not(miri))]
const ISO_639_DOMAIN: &str = "iso_639-3";

/// Languages media tracks commonly carry: iso-codes' English name, the
/// two-letter code, and the three-letter codes (terminology, then
/// bibliographic where it differs).
const TRACK_LANGUAGES: [(&str, &str, &str, &str); 70] = [
    ("Portuguese", "pt", "por", ""),
    ("English", "en", "eng", ""),
    ("Spanish", "es", "spa", ""),
    ("French", "fr", "fra", "fre"),
    ("German", "de", "deu", "ger"),
    ("Italian", "it", "ita", ""),
    ("Japanese", "ja", "jpn", ""),
    ("Chinese", "zh", "zho", "chi"),
    ("Korean", "ko", "kor", ""),
    ("Russian", "ru", "rus", ""),
    ("Arabic", "ar", "ara", ""),
    ("Hindi", "hi", "hin", ""),
    ("Dutch", "nl", "nld", "dut"),
    ("Polish", "pl", "pol", ""),
    ("Turkish", "tr", "tur", ""),
    ("Swedish", "sv", "swe", ""),
    ("Norwegian", "no", "nor", ""),
    ("Norwegian Bokmål", "nb", "nob", ""),
    ("Danish", "da", "dan", ""),
    ("Finnish", "fi", "fin", ""),
    ("Hebrew", "he", "heb", ""),
    ("Czech", "cs", "ces", "cze"),
    ("Hungarian", "hu", "hun", ""),
    ("Romanian", "ro", "ron", "rum"),
    ("Ukrainian", "uk", "ukr", ""),
    ("Thai", "th", "tha", ""),
    ("Vietnamese", "vi", "vie", ""),
    ("Indonesian", "id", "ind", ""),
    ("Catalan", "ca", "cat", ""),
    ("Galician", "gl", "glg", ""),
    ("Basque", "eu", "eus", "baq"),
    ("Croatian", "hr", "hrv", ""),
    ("Serbian", "sr", "srp", ""),
    ("Slovak", "sk", "slk", "slo"),
    ("Slovenian", "sl", "slv", ""),
    ("Bulgarian", "bg", "bul", ""),
    ("Lithuanian", "lt", "lit", ""),
    ("Latvian", "lv", "lav", ""),
    ("Estonian", "et", "est", ""),
    ("Persian", "fa", "fas", "per"),
    ("Tagalog", "tl", "tgl", ""),
    ("Bengali", "bn", "ben", ""),
    ("Tamil", "ta", "tam", ""),
    ("Icelandic", "is", "isl", "ice"),
    ("Modern Greek (1453-)", "el", "ell", "gre"),
    ("Malay (macrolanguage)", "ms", "msa", "may"),
    ("Filipino", "", "fil", ""),
    ("Telugu", "te", "tel", ""),
    ("Malayalam", "ml", "mal", ""),
    ("Kannada", "kn", "kan", ""),
    ("Marathi", "mr", "mar", ""),
    ("Gujarati", "gu", "guj", ""),
    ("Panjabi", "pa", "pan", ""),
    ("Urdu", "ur", "urd", ""),
    ("Armenian", "hy", "hye", "arm"),
    ("Georgian", "ka", "kat", "geo"),
    ("Macedonian", "mk", "mkd", "mac"),
    ("Albanian", "sq", "sqi", "alb"),
    ("Bosnian", "bs", "bos", ""),
    ("Belarusian", "be", "bel", ""),
    ("Kazakh", "kk", "kaz", ""),
    ("Azerbaijani", "az", "aze", ""),
    ("Mongolian", "mn", "mon", ""),
    ("Khmer", "km", "khm", ""),
    ("Lao", "lo", "lao", ""),
    ("Burmese", "my", "mya", "bur"),
    ("Afrikaans", "af", "afr", ""),
    ("Irish", "ga", "gle", ""),
    ("Welsh", "cy", "cym", "wel"),
    ("Latin", "la", "lat", ""),
];

/// The language a track's tag names (`pt`, `por`, `pt-BR`, `ger`), in the
/// person's language through the iso-codes catalog; a region follows in
/// parentheses. A tag outside `TRACK_LANGUAGES` comes back as it is; `None` for
/// an empty one or `und`, undetermined.
#[must_use]
pub fn language_name(tag: &str) -> Option<String> {
    let (base, region) = match tag.split_once(['-', '_']) {
        Some((base, region)) => (base, Some(region)),
        None => (tag, None),
    };
    let base = base.to_ascii_lowercase();
    if base.is_empty() || base == "und" {
        return None;
    }
    let Some((english, ..)) = TRACK_LANGUAGES
        .iter()
        .find(|(_, two, three, old)| [*two, *three, *old].contains(&base.as_str()))
    else {
        return Some(tag.to_owned());
    };
    #[cfg(not(miri))]
    let name = gettextrs::dgettext(ISO_639_DOMAIN, *english);
    #[cfg(miri)]
    let name = (*english).to_owned();
    // iso-codes adds what tells apart codes no one meets in a track:
    // "Modern Greek (1453-)", "Malay (macrolanguage)".
    let name = name.split(" (").next().unwrap_or(&name);
    Some(match region.filter(|region| !region.is_empty()) {
        Some(region) => format!("{name} ({})", region.to_ascii_uppercase()),
        None => name.to_owned(),
    })
}

/// Radio Browser writes some names with a leading "The" and a capital "Of",
/// "And" or "The" inside, where iso-codes writes them in lower case.
fn iso_spelling(country: &str) -> String {
    country
        .strip_prefix("The ")
        .unwrap_or(country)
        .replace(" Of ", " of ")
        .replace(" And ", " and ")
        .replace(" The ", " the ")
}

#[cfg(test)]
mod tests {
    use super::{iso_spelling, language_name};

    #[test]
    fn track_tags_name_languages() {
        // Untranslated in tests: iso-codes' English names come back.
        assert_eq!(language_name("por").as_deref(), Some("Portuguese"));
        assert_eq!(language_name("pt").as_deref(), Some("Portuguese"));
        assert_eq!(language_name("ger").as_deref(), Some("German"));
        assert_eq!(language_name("ENG").as_deref(), Some("English"));
        assert_eq!(language_name("pt-BR").as_deref(), Some("Portuguese (BR)"));
        assert_eq!(language_name("pt_br").as_deref(), Some("Portuguese (BR)"));
        assert_eq!(language_name("may").as_deref(), Some("Malay"));
        assert_eq!(language_name("qaa").as_deref(), Some("qaa"));
        assert_eq!(language_name("und"), None);
        assert_eq!(language_name(""), None);
    }

    #[test]
    fn country_names_take_iso_spelling() {
        assert_eq!(
            iso_spelling("The United States Of America"),
            "United States of America"
        );
        assert_eq!(
            iso_spelling("The United Kingdom Of Great Britain And Northern Ireland"),
            "United Kingdom of Great Britain and Northern Ireland"
        );
        assert_eq!(iso_spelling("The Russian Federation"), "Russian Federation");
        assert_eq!(iso_spelling("Brazil"), "Brazil");
        assert_eq!(iso_spelling(""), "");
    }
}
