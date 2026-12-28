//! What became of the originals of a conversion, in words.

use big_media_data::i18n::ni18n;

/// A sentence for the `gone` originals and one for the `kept` ones, where there
/// are any.
#[must_use]
pub fn originals_told(gone: usize, kept: usize) -> Vec<String> {
    let mut told = Vec::new();
    if gone > 0 {
        let words = ni18n(
            "{count} original was removed.",
            "{count} originals were removed.",
            gone as u64,
        );
        told.push(words.replace("{count}", &gone.to_string()));
    }
    if kept > 0 {
        let words = ni18n(
            "{count} original was kept.",
            "{count} originals were kept.",
            kept as u64,
        );
        told.push(words.replace("{count}", &kept.to_string()));
    }
    told
}
