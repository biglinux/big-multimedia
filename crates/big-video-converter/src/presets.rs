//! Presets: those of the program, and those a person keeps in a folder.

use std::io;
use std::path::{Path, PathBuf};

use big_media_convert::{Preset, preset_text, renamed_preset};
use big_media_data::i18n::i18n;
use big_os_kit::file_io::{create_dir_all, directory_file_paths_with_extension, read_bounded};
use big_os_kit::file_name::is_hidden;
use big_os_kit::storage::atomic_create_document;
use big_os_kit::text_fold::{fold, words};

use crate::choices::TARGETS;

/// Those of the program by their id, in the order they are listed.
const BUNDLED: [(&str, &str); 10] = [
    ("archive-av1", include_str!("../presets/archive-av1.toml")),
    (
        "davinci-resolve",
        include_str!("../presets/davinci-resolve.toml"),
    ),
    (
        "instagram-reels",
        include_str!("../presets/instagram-reels.toml"),
    ),
    ("telegram", include_str!("../presets/telegram.toml")),
    (
        "telegram-premium",
        include_str!("../presets/telegram-premium.toml"),
    ),
    ("whatsapp", include_str!("../presets/whatsapp.toml")),
    ("x-twitter", include_str!("../presets/x-twitter.toml")),
    (
        "youtube-1080p",
        include_str!("../presets/youtube-1080p.toml"),
    ),
    (
        "youtube-1440p-hevc",
        include_str!("../presets/youtube-1440p-hevc.toml"),
    ),
    (
        "youtube-4k-hevc",
        include_str!("../presets/youtube-4k-hevc.toml"),
    ),
];
/// Characters of an id.
const LONGEST_ID: usize = 64;

/// A preset to choose.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    /// The name of its file, without `.toml`.
    pub id: String,
    pub preset: Preset,
    /// Its file, unless it is the program's.
    pub file: Option<PathBuf>,
}

/// What the folder and the program have.
#[derive(Debug, Default)]
pub struct Found {
    /// The person's own go first, each kind by its name.
    pub presets: Vec<Listed>,
    /// Files that are no preset, and why.
    pub refused: Vec<(PathBuf, String)>,
}

impl Listed {
    fn read(id: &str, text: &str, file: Option<PathBuf>) -> Result<Self, String> {
        let is_right = |byte: u8| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-');
        if !id.bytes().all(is_right) || !(1..=LONGEST_ID).contains(&id.len()) {
            return Err(i18n("Invalid preset identifier: {0}").replace("{0}", id));
        }
        let preset = Preset::parse(text).map_err(|error| error.to_string())?;
        let is_known = |key: &str| TARGETS.iter().any(|target| target.key == key);
        if !preset.target().is_none_or(is_known) {
            return Err(
                i18n("“{key}” has a value that cannot be used.").replace("{key}", "[size] target")
            );
        }
        Ok(Self {
            id: id.to_owned(),
            preset,
            file,
        })
    }

    fn open(file: &Path) -> Result<Self, String> {
        let id = file.file_stem().unwrap_or_default().to_string_lossy();
        Self::read(&id, &read(file)?, Some(file.to_owned()))
    }

    fn bundled(id: &str) -> Option<Result<Self, String>> {
        let (id, text) = BUNDLED.iter().find(|(other, _)| *other == id)?;
        Some(Self::read(id, text, None))
    }

    /// What it is called.
    pub fn name(&self) -> String {
        self.told(&self.preset.about.name)
    }

    /// What it is good for; often empty.
    pub fn description(&self) -> String {
        self.told(&self.preset.about.description)
    }

    /// `text` in the person's language, where the program wrote it.
    fn told(&self, text: &str) -> String {
        if self.file.is_none() && !text.is_empty() {
            i18n(text)
        } else {
            text.to_owned()
        }
    }

    /// Its file, or what would be in it.
    pub fn text(&self) -> Result<String, String> {
        if let Some(file) = &self.file {
            return read(file);
        }
        let found = BUNDLED.iter().find(|(id, _)| *id == self.id);
        Ok(found.map_or("", |(_, text)| text).to_owned())
    }

    /// Everything a search looks at, folded.
    pub fn searched(&self) -> String {
        let Preset { about, video, .. } = &self.preset;
        let mut text = [
            &self.name(),
            &about.name,
            &self.description(),
            &about.description,
            video.codec.as_deref().unwrap_or_default(),
            self.preset.format().unwrap_or_default(),
        ]
        .join(" ");
        for tag in &about.tags {
            text = format!("{text} {tag} {}", self.told(tag));
        }
        fold(&text)
    }
}

/// Whether [`Listed::searched`] has every word of `typed`.
pub fn has_words(searched: &str, typed: &str) -> bool {
    words(&fold(typed)).all(|word| searched.contains(word))
}

/// Where a person's presets are.
pub fn folder() -> PathBuf {
    big_os_kit::settings::config_home().join("big-video-converter/presets")
}

/// What `file` says. Blocks while it is read.
pub fn read(file: &Path) -> Result<String, String> {
    let refused = |error: String| i18n("Could not read the preset: {0}").replace("{0}", &error);
    let bytes = read_bounded(file, Preset::MOST_BYTES as u64)
        .map_err(|error| refused(error.to_string()))?;
    String::from_utf8(bytes).map_err(|_| i18n("The preset is not UTF-8 text."))
}

/// Every preset. Blocks while files are read.
pub fn list(folder: &Path) -> Found {
    let mut found = Found::default();
    // Without the folder there are none.
    let mut files = directory_file_paths_with_extension(folder, "toml").unwrap_or_default();
    files.retain(|file| {
        !file
            .file_name()
            .is_some_and(|name| is_hidden(&name.to_string_lossy()))
    });
    for file in files {
        match Listed::open(&file) {
            Ok(preset) => found.presets.push(preset),
            Err(problem) => found.refused.push((file, problem)),
        }
    }
    let by_name = |preset: &Listed| (fold(&preset.name()), preset.id.clone());
    found.presets.sort_by_cached_key(by_name);
    // One of the person's takes the place of the program's with its id.
    let own: Vec<_> = found.presets.iter().map(|own| own.id.clone()).collect();
    let bundled = BUNDLED
        .iter()
        .filter(|(id, _)| !own.iter().any(|own| own == id));
    let mut bundled: Vec<_> = bundled
        .filter_map(|(id, text)| Listed::read(id, text, None).ok())
        .collect();
    bundled.sort_by_cached_key(by_name);
    found.presets.extend(bundled);
    found
}

/// The preset `id`, or why there is none.
pub fn find(folder: &Path, id: &str) -> Result<Listed, String> {
    let file = folder.join(format!("{id}.toml"));
    match Listed::bundled(id) {
        Some(bundled) if !file.exists() => bundled,
        _ => Listed::open(&file),
    }
}

/// Keep the preset in `text`, as it is written, in a file of its own in
/// `folder`. Its id is `id` or, without one, its name.
pub fn save(folder: &Path, text: &str, id: Option<&str>) -> Result<Listed, String> {
    let text = preset_text(text).trim_end();
    let preset = Preset::parse(text).map_err(|error| error.to_string())?;
    let id = id.map_or_else(|| slug(&preset.about.name), str::to_owned);
    Listed::read(&id, text, None)?;
    create_dir_all(folder).map_err(|error| error.to_string())?;
    let mut number = 1;
    loop {
        let name = if number == 1 {
            id.clone()
        } else {
            let end = format!("-{number}");
            let room = LONGEST_ID.min(id.len()).min(LONGEST_ID - end.len());
            format!("{}{end}", &id[..room])
        };
        let file = folder.join(format!("{name}.toml"));
        match atomic_create_document(&file, format!("{text}\n").as_bytes()) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error.to_string()),
            Ok(()) => return Listed::open(&file),
        }
    }
}

/// Keep a copy of `preset` in `folder`, for a person to change.
pub fn duplicate(folder: &Path, preset: &Listed) -> Result<Listed, String> {
    let name = i18n("{0} (copy)").replace("{0}", &preset.name());
    let text = renamed_preset(&preset.text()?, &name).map_err(|error| error.to_string())?;
    let id = &preset.id[..preset.id.len().min(LONGEST_ID - 5)];
    save(folder, &text, Some(&format!("{id}-copy")))
}

/// `name` as an id.
fn slug(name: &str) -> String {
    let name = fold(name);
    let is_right = |character: char| character.is_ascii_alphanumeric();
    let parts: Vec<_> = name
        .split(|character| !is_right(character))
        .filter(|part| !part.is_empty())
        .collect();
    let mut id = parts.join("-");
    id.truncate(LONGEST_ID);
    if id.is_empty() {
        id.push_str("preset");
    }
    id
}

#[cfg(test)]
mod tests {
    use big_media_data::i18n::gettext_noop;

    use super::*;

    /// What the catalogs have of the program's presets.
    const TOLD: [&str; 28] = [
        gettext_noop("Archive (AV1 + Opus)"),
        gettext_noop(
            "High-quality AV1 with Opus audio in MKV. The slowest option here and the smallest files; meant for keeping, not for sharing.",
        ),
        gettext_noop("DaVinci Resolve (ProRes)"),
        gettext_noop(
            "ProRes 422 Standard in MOV with the audio copied. Imports into DaVinci Resolve on Linux without transcoding; large files.",
        ),
        gettext_noop("Instagram Reels"),
        gettext_noop(
            "Vertical 1080x1920 at 30 fps, H.264 with AAC stereo 128 kbps in MP4. Also right for Stories and TikTok.",
        ),
        gettext_noop("Telegram"),
        gettext_noop(
            "1080p H.264 with AAC stereo in MP4, kept under 2 GB so it plays in the chat while it downloads.",
        ),
        gettext_noop("Telegram Premium"),
        gettext_noop(
            "1080p H.264 with AAC stereo in MP4, kept under 4 GB so it plays in the chat while it downloads.",
        ),
        gettext_noop("WhatsApp"),
        gettext_noop(
            "720p H.264 with light AAC audio in MP4: small enough to send in chat, plays on any phone.",
        ),
        gettext_noop("X / Twitter"),
        gettext_noop("720p at 30 fps in H.264 with AAC stereo, MP4. Sized for X's upload limits."),
        gettext_noop("YouTube 1080p"),
        gettext_noop(
            "H.264 High profile with YouTube's recommended GOP and B-frame settings, AAC stereo 48 kHz, MP4 ready for upload.",
        ),
        gettext_noop("YouTube 1440p (H.265)"),
        gettext_noop(
            "H.265 upload for 2560x1440 footage. Smaller files than H.264 at the same quality, and YouTube keeps a sharper stream than it does for 1080p uploads.",
        ),
        gettext_noop("YouTube 4K (H.265)"),
        gettext_noop(
            "H.265 10-bit friendly upload for 2160p footage. Smaller files than H.264 at the same quality; YouTube re-encodes on its side.",
        ),
        gettext_noop("archive"),
        gettext_noop("small"),
        gettext_noop("editing"),
        gettext_noop("intermediate"),
        gettext_noop("vertical"),
        gettext_noop("social"),
        gettext_noop("chat"),
        gettext_noop("upload"),
    ];

    #[test]
    fn bundled_presets_are_valid_and_translated() {
        let folder = tempfile::tempdir().unwrap();
        let found = list(folder.path());
        assert_eq!(found.presets.len(), BUNDLED.len());
        let abouts = || found.presets.iter().map(|listed| &listed.preset.about);
        for about in abouts() {
            assert!(TOLD.contains(&&*about.name), "{}", about.name);
            assert!(TOLD.contains(&&*about.description), "{}", about.description);
        }
        for told in &TOLD[20..] {
            let mut tags = abouts().flat_map(|about| &about.tags);
            assert!(tags.any(|tag| tag == told), "{told}");
        }
    }

    #[test]
    fn an_own_preset_takes_the_place_of_a_bundled_one() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("presets");
        assert!(find(&folder, "whatsapp").unwrap().file.is_none());
        let text = "# Mine\n[preset]\nname = \"WhatsApp\"\n[video]\ncodec = \"h265\"";
        let answer = format!("Here:\n```toml\n{text}\n```\n");
        let first = save(&folder, &answer, None).unwrap();
        let second = save(&folder, text, None).unwrap();
        assert_eq!((&*first.id, &*second.id), ("whatsapp", "whatsapp-2"));
        assert_eq!(first.text().unwrap(), format!("{text}\n"));
        assert_eq!(find(&folder, "whatsapp").unwrap(), first);

        std::fs::write(folder.join("torn.toml"), "[preset").unwrap();
        std::fs::write(folder.join(".hidden.toml"), "[preset").unwrap();
        std::fs::write(folder.join("Not an id.toml"), text).unwrap();
        let found = list(&folder);
        assert_eq!(found.presets[..2], [first, second]);
        assert_eq!(found.presets.len(), BUNDLED.len() + 1);
        assert_eq!(found.refused.len(), 2);
    }

    #[test]
    fn a_copy_is_the_persons_own() {
        let folder = tempfile::tempdir().unwrap();
        let bundled = find(folder.path(), "youtube-1080p").unwrap();
        let copy = duplicate(folder.path(), &bundled).unwrap();
        assert_eq!(copy.id, "youtube-1080p-copy");
        assert_ne!(copy.name(), bundled.name());
        assert_eq!(copy.preset.video, bundled.preset.video);
        assert!(copy.text().unwrap().contains("# YouTube upload, 1080p."));
    }

    #[test]
    fn names_become_ids() {
        for (name, id) in [
            ("Vídeos da Aula #2", "videos-da-aula-2"),
            ("日本語", "preset"),
            (&"x".repeat(90), &"x".repeat(64)),
        ] {
            assert_eq!(slug(name), id);
        }
    }

    #[test]
    fn a_search_reads_names_codecs_and_tags() {
        let folder = tempfile::tempdir().unwrap();
        let ids = |typed| {
            let found = list(folder.path()).presets.into_iter();
            let found = found.filter(|listed| has_words(&listed.searched(), typed));
            found.map(|listed| listed.id).collect::<Vec<_>>()
        };
        assert_eq!(ids("  PRORES resolve"), ["davinci-resolve"]);
        assert_eq!(ids("tiktok"), ["instagram-reels"]);
        assert_eq!(ids("").len(), BUNDLED.len());
        assert!(ids("nothing-like-it").is_empty());
    }
}
