//! Saves the choices to a file for another computer, and reads one. The folder
//! and the originals of this computer stay out.

use std::mem::discriminant;

use big_converter_ui::settings_file::{Values, text};
use big_media_convert::FfmpegOptions;
use big_media_data::i18n::i18n;
use serde_json::Value;

use crate::choices::{Choices, OPTIONS, PRESET};

/// Bytes of a file that are read.
pub const MOST_BYTES: u64 = 1024 * 1024;

const APP: (&str, &str) = ("_app", "big-video-converter");
const VERSION: (&str, u64) = ("_profile_version", 1);
/// What [`Choices::write`] gives and does not go along.
const STAYS: [&str; 11] = [
    PRESET,
    "delete-original",
    "gpu",
    "gpu-device-index",
    "gpu-partial",
    "output-folder",
    "skip-trash",
    "use-custom-output-folder",
    "window-height",
    "window-maximized",
    "window-width",
];

/// Choices that came in a file.
#[derive(Debug, Clone)]
pub struct Imported(Values);

/// The file with `choices`.
#[must_use]
pub fn exported(choices: &Choices) -> String {
    let mut values = portable(choices);
    values.insert(APP.0.to_owned(), APP.1.into());
    values.insert(VERSION.0.to_owned(), VERSION.1.into());
    format!("{:#}", Value::Object(values))
}

fn portable(choices: &Choices) -> Values {
    let mut values = Values::new();
    choices.write(&mut values, &[]);
    values.retain(|key, _| !STAYS.contains(&key.as_str()));
    values
}

/// The choices in `file`, or why they cannot be used. Those this version does
/// not know are left out.
pub fn imported(file: &[u8]) -> Result<Imported, String> {
    let foreign = || i18n("This file has no settings of the video converter.");
    let mut values: Values = serde_json::from_slice(file).map_err(|_| foreign())?;
    if text(&values, APP.0) != APP.1 {
        return Err(foreign());
    }
    if values.get(VERSION.0).and_then(Value::as_u64) != Some(VERSION.1) {
        return Err(i18n("Another version of the program wrote this file."));
    }
    let known = portable(&Choices::default());
    values.retain(|key, _| known.contains_key(key));
    let is_right = |(key, value): (&String, &Value)| {
        discriminant(value) == discriminant(known.get(key).unwrap_or(&Value::Null))
    };
    if !values.iter().all(is_right) {
        return Err(foreign());
    }
    FfmpegOptions::parse(text(&values, OPTIONS)).map_err(|error| error.to_string())?;
    Ok(Imported(values))
}

impl Imported {
    /// The settings in them that may reach files or the network.
    pub fn reaching_out(&self) -> Vec<String> {
        let options = FfmpegOptions::parse(text(&self.0, OPTIONS));
        options.map_or_else(|_| Vec::new(), |options| options.reaching_out())
    }

    /// Choose what they say, and leave the rest of `choices`.
    pub fn apply(&self, choices: &mut Choices) {
        let mut values = Values::new();
        choices.write(&mut values, &[]);
        values.extend(self.0.clone());
        // Without the cards of this computer it is not told what encodes.
        let encoder = choices.encoder.clone();
        *choices = Choices {
            encoder,
            ..Choices::read(&values, &[])
        };
    }
}

#[cfg(test)]
mod tests {
    use big_media_convert::{Encoder, Quality};

    use super::*;
    use crate::choices::SoundUse;

    #[test]
    fn choices_go_to_another_computer() {
        let sent = Choices {
            quality: Quality::High,
            sound: SoundUse::None,
            options: FfmpegOptions::parse("-metadata title='My film'").unwrap(),
            folder: Some("/media/mine".into()),
            removes_originals: true,
            ..Choices::default()
        };
        let mut here = Choices {
            encoder: Encoder::Card("/dev/dri/renderD129".into()),
            folder: Some("/media/here".into()),
            only_subtitles: true,
            ..Choices::default()
        };
        let expected = Choices {
            quality: sent.quality,
            sound: sent.sound,
            options: sent.options.clone(),
            only_subtitles: false,
            ..here.clone()
        };
        let imported = imported(exported(&sent).as_bytes()).unwrap();
        imported.apply(&mut here);
        assert_eq!(here, expected);
        assert_eq!(imported.reaching_out(), [""; 0]);
    }

    /// Guards: a file from someone else brings only what is known.
    #[test]
    fn foreign_file_is_refused() {
        let with = |more: &str| {
            let head = r#"{"_app": "big-video-converter", "_profile_version": 1"#;
            format!("{head}{more}}}").into_bytes()
        };
        let deep = [&b"{\"a\":"[..], &[b'['; 100_000]].concat();
        for file in [
            &b""[..],
            b"\xff{}",
            b"[]",
            b"{}",
            br#"{"_app": "other", "_profile_version": 1}"#,
            br#"{"_app": "big-video-converter", "_profile_version": 2}"#,
            br#"{"_app": "big-video-converter", "_profile_version": "1"}"#,
            &deep,
            &with(r#", "noise-reduction": "yes""#),
            &with(r#", "video-quality": null"#),
            &with(r#", "additional-options": "-i /etc/passwd""#),
        ] {
            assert!(imported(file).is_err(), "{}", file.escape_ascii());
        }
        let known = with(r#", "delete-original": true, "of-tomorrow": [1]"#);
        let mut choices = Choices::default();
        imported(&known).unwrap().apply(&mut choices);
        assert_eq!(choices, Choices::default());
        let reaching = with(r#", "additional-options": "-vf movie=x""#);
        assert_eq!(imported(&reaching).unwrap().reaching_out(), ["movie=x"]);
    }
}
