//! The choices of a converter, in the file the program before it had.
//!
//! A number or a switch may be there as text, and what this version does not
//! know stays in it.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use big_media_data::deferred::{Document, Phase};
use big_os_kit::file_io;
use serde_json::{Map, Value};

/// Values by their key.
pub type Values = Map<String, Value>;

/// The number under `key`, unless it is not one of `range`.
#[must_use]
pub fn number(values: &Values, key: &str, range: RangeInclusive<f64>) -> Option<f64> {
    let number = match values.get(key)? {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.parse().ok()?,
        _ => return None,
    };
    range.contains(&number).then_some(number)
}

/// Whether the switch under `key` is on; `default` where there is none.
#[must_use]
pub fn is_on(values: &Values, key: &str, default: bool) -> bool {
    match values.get(key) {
        Some(Value::Bool(is_on)) => *is_on,
        Some(Value::String(text)) if text == "true" => true,
        Some(Value::String(text)) if text == "false" => false,
        _ => default,
    }
}

/// The text under `key`; empty where there is none.
#[must_use]
pub fn text<'a>(values: &'a Values, key: &str) -> &'a str {
    values.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The equalizer's gains under `key`, in dB within `most` of 0.
#[must_use]
pub fn gains<const BANDS: usize>(values: &Values, key: &str, most: f64) -> Option<[f64; BANDS]> {
    let gains: Option<Vec<f64>> = text(values, key)
        .split(',')
        .map(|gain| {
            gain.trim()
                .parse()
                .ok()
                .filter(|gain: &f64| gain.is_finite())
        })
        .collect();
    let gains = <[f64; BANDS]>::try_from(gains?).ok()?;
    Some(gains.map(|gain| gain.clamp(-most, most)))
}

/// A file with choices.
pub struct SettingsFile {
    values: Values,
    path: PathBuf,
    document: Document,
    /// The file is there and could not be used. One that is not understood is
    /// kept under another name.
    pub was_unreadable: bool,
}

impl SettingsFile {
    /// The file at `path`, or a new one.
    #[must_use]
    pub fn open(path: PathBuf) -> Self {
        let mut is_refused = false;
        let (values, mut document) = Document::load(path.clone(), |bytes| {
            let values = serde_json::from_slice::<Values>(bytes).ok();
            is_refused = values.is_none();
            values
        });
        let was_unreadable = document.status().phase == Phase::Failed;
        if is_refused {
            match file_io::rename(&path, path.with_extension("invalid.json")) {
                Ok(()) => document = Document::reviewed(path.clone(), None),
                Err(error) => log::warn!("the unreadable settings stay in place: {error}"),
            }
        }
        Self {
            values,
            path,
            document: document.merging(merged),
            was_unreadable,
        }
    }

    /// What it holds.
    #[must_use]
    pub fn values(&self) -> &Values {
        &self.values
    }

    /// What the file has at this moment, other programs' changes included.
    #[must_use]
    pub fn on_disk(&self) -> Values {
        let bytes = std::fs::read(&self.path).unwrap_or_default();
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    /// Whether the last save did not reach the disk.
    #[must_use]
    pub fn is_failing(&self) -> bool {
        self.document.status().phase == Phase::Failed
    }

    /// Change what it holds, and save it in the background.
    pub fn save(&mut self, change: impl FnOnce(&mut Values)) {
        change(&mut self.values);
        let saved = serde_json::to_vec(&self.values)
            .map_err(std::io::Error::from)
            .and_then(|bytes| self.document.replace(bytes));
        if let Err(error) = saved {
            log::warn!("the settings were not saved: {error}");
        }
    }
}

/// The file of another process, `theirs`, with what `ours` changed since
/// `before`.
fn merged(before: Option<&[u8]>, ours: &[u8], theirs: Option<&[u8]>) -> Option<Vec<u8>> {
    let Some(theirs) = theirs else {
        return Some(ours.to_vec());
    };
    let read = |bytes| serde_json::from_slice::<Values>(bytes).ok();
    let before = before.map_or_else(|| Some(Values::new()), read)?;
    let (ours, mut all) = (read(ours)?, read(theirs)?);
    all.retain(|key, _| ours.contains_key(key) || !before.contains_key(key));
    for (key, value) in ours {
        if before.get(&key) != Some(&value) {
            all.insert(key, value);
        }
    }
    serde_json::to_vec(&all).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_until(done: impl Fn() -> bool) {
        let started = std::time::Instant::now();
        while !done() {
            assert!(started.elapsed().as_secs() < 10);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn saving_keeps_what_it_does_not_know() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.json");
        std::fs::write(&path, r#"{"strength": "40", "format": "ogg"}"#).unwrap();
        let mut file = SettingsFile::open(path.clone());
        file.save(|values| _ = values.insert("format".into(), "flac".into()));
        let saved =
            || -> Values { serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap() };
        wait_until(|| saved()["format"] == "flac");
        assert_eq!(saved()["strength"], "40");
    }

    #[test]
    fn two_programs_keep_what_each_changed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("edits.json");
        std::fs::write(&path, r#"{"old": 1, "both": 1}"#).unwrap();
        let mut files = [path.clone(), path.clone()].map(SettingsFile::open);
        let saved =
            || -> Values { serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap() };
        files[0].save(|values| {
            values.insert("first".into(), 1.into());
            values.insert("both".into(), 2.into());
            values.remove("old");
        });
        wait_until(|| saved().contains_key("first"));
        files[1].save(|values| _ = values.insert("second".into(), 1.into()));
        wait_until(|| saved().contains_key("second"));
        let told = serde_json::json!({"first": 1, "second": 1, "both": 2});
        assert_eq!(serde_json::Value::Object(saved()), told);
        assert!(!files[1].is_failing());
        assert!(files[0].on_disk().contains_key("second"));

        std::fs::remove_dir_all(folder.path()).unwrap();
        std::fs::write(folder.path(), "").unwrap();
        files[0].save(|values| _ = values.insert("first".into(), 2.into()));
        wait_until(|| files[0].is_failing());
        std::fs::remove_file(folder.path()).unwrap();
    }

    #[test]
    fn an_unreadable_file_is_set_aside() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.json");
        std::fs::write(&path, "{\"format\": ").unwrap();
        let mut file = SettingsFile::open(path.clone());
        assert!(file.was_unreadable && file.values().is_empty());
        file.save(|_| {});
        wait_until(|| path.exists());
        let aside = std::fs::read_to_string(folder.path().join("config.invalid.json")).unwrap();
        assert_eq!(aside, "{\"format\": ");
    }
}
