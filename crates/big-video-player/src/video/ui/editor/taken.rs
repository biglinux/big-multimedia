//! When a photo or a video was made, which is the order files come in.

use std::path::Path;
use std::time::UNIX_EPOCH;

use big_media_convert::VideoSource;
use gtk::glib;

/// When the file at `path`, which holds `source`, was made, as its camera or
/// its name tells.
pub(super) fn taken(source: &VideoSource, path: &Path) -> Option<glib::DateTime> {
    let time = source.taken().and_then(time).or_else(|| named(path))?;
    time.to_local().ok()
}

/// About when the file at `path` was made, in seconds since 1970, without
/// opening it: as its name tells, or else when it was last changed.
pub(super) fn about(path: &Path) -> i64 {
    named(path).map_or_else(|| changed(path), |time| time.to_unix())
}

fn named(path: &Path) -> Option<glib::DateTime> {
    let name = path.file_stem()?.to_string_lossy();
    time(&in_name(&name)?)
}

fn time(text: &str) -> Option<glib::DateTime> {
    glib::DateTime::from_iso8601(text, Some(&glib::TimeZone::local())).ok()
}

/// When the file at `path` was last changed, in seconds since 1970: the nearest
/// to when it was made where nothing tells that.
pub(super) fn changed(path: &Path) -> i64 {
    let changed = std::fs::metadata(path).and_then(|file| file.modified());
    let since = changed
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |since| since.as_secs().cast_signed())
}

/// The time phones, cameras and messengers put into the name of a file, in
/// ISO 8601: "VID_20241224_204105", "IMG-20241224-WA0012" or
/// "WhatsApp Image 2024-12-24 at 20.41.05".
fn in_name(name: &str) -> Option<String> {
    let numbers: Vec<&str> = name
        .split(|letter: char| !letter.is_ascii_digit())
        .filter(|number| !number.is_empty())
        .collect();
    (0..numbers.len()).find_map(|at| {
        let numbers = &numbers[at..];
        let lengths = |count: usize| numbers.iter().take(count).map(|number| number.len());
        let (day, then) = if lengths(3).eq([4, 2, 2]) {
            (numbers[..3].concat(), &numbers[3..])
        } else if matches!(numbers[0].len(), 8 | 14) {
            (numbers[0][..8].to_owned(), &numbers[1..])
        } else {
            return None;
        };
        let year: u16 = day[..4].parse().ok()?;
        if !(1990..2100).contains(&year) {
            return None;
        }
        let hour = match then {
            _ if numbers[0].len() == 14 => numbers[0][8..].to_owned(),
            // Thousandths may follow the seconds.
            [hour, ..] if hour.len() >= 6 => hour[..6].to_owned(),
            [hour, minute, second, ..] if [hour, minute, second].iter().all(|it| it.len() == 2) => {
                [*hour, *minute, *second].concat()
            }
            _ => "000000".to_owned(),
        };
        Some(format!("{day}T{hour}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_tell_the_time() {
        let cases = [
            ("VID_20241224_204105", Some("20241224T204105")),
            ("PXL_20241224_204105123", Some("20241224T204105")),
            ("IMG-20241224-WA0012", Some("20241224T000000")),
            (
                "WhatsApp Image 2024-12-24 at 20.41.05",
                Some("20241224T204105"),
            ),
            ("20241224204105", Some("20241224T204105")),
            ("Screenshot 2 2024-12-24", Some("20241224T000000")),
            ("DSC_12345678", None),
            ("aula 3", None),
            ("çã 2024", None),
        ];
        for (name, time) in cases {
            assert_eq!(in_name(name).as_deref(), time, "{name}");
            let is_time = |time: &str| {
                let here = glib::TimeZone::utc();
                glib::DateTime::from_iso8601(time, Some(&here)).is_ok()
            };
            assert!(time.is_none_or(is_time), "{name}");
        }
    }
}
