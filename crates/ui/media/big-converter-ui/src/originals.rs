//! The sentence that tells which originals were removed and which stayed.

use big_media_data::i18n::ni18n;

/// A sentence for the `gone` originals and one for the `kept` ones, where there
/// are any.
#[must_use]
pub fn originals_told(gone: usize, kept: usize) -> Vec<String> {
    let mut told = Vec::new();
    if gone > 0 {
        let words = ni18n(
            "{count} original was deleted.",
            "{count} originals were deleted.",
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
