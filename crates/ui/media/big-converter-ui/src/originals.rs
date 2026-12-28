//! The originals of a conversion: what became of them, and what has to be true
//! before one leaves.

use std::io::ErrorKind;
use std::path::PathBuf;

use big_media_data::i18n::{i18n, ni18n};
use big_media_data::staging::sync;

/// Wait until `outputs` would outlive a power cut, before a person deletes the
/// file they were made from. One that is gone is nobody's copy.
///
/// # Errors
///
/// Why the file has to stay, in words.
pub fn synchronize(outputs: &[PathBuf]) -> Result<(), String> {
    for output in outputs {
        match sync(output) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                log::warn!("an output was not synchronized: {error}");
                return Err(i18n(
                    "The converted file could not be verified, so the original was kept.",
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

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

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn an_unreadable_output_keeps_its_source() {
        let folder = tempfile::tempdir().unwrap();
        let output = folder.path().join("a.mp4");
        assert_eq!(synchronize(std::slice::from_ref(&output)), Ok(()));
        std::fs::write(&output, "video").unwrap();
        assert_eq!(synchronize(std::slice::from_ref(&output)), Ok(()));
        std::fs::set_permissions(&output, PermissionsExt::from_mode(0o000)).unwrap();
        assert!(synchronize(&[output]).is_err());
    }
}
