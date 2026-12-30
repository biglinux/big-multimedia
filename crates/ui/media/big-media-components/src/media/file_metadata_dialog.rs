//! Copyable media file metadata dialog.

use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use big_media_widgets::layout::secondary_window::secondary_window;
use big_relm4_components::feedback::announce::announce_from_window;
use big_relm4_components::layout::dialog_page::BigDialogPage;
use big_relm4_components::layout::preferences::BigPreferencesGroupSpec;
use big_relm4_components::list::copyable_detail_row::{
    BigCopyableDetailRow, BigCopyableDetailRowSpec, BigDetailLines, copy_all_button,
};
use big_relm4_components::text::file_size;
use relm4::gtk::{self, glib};

use crate::time::duration_hms;

type OpenContainingFolderCallback = Rc<dyn Fn(PathBuf)>;
type CopyableMetadataLines = BigDetailLines;

/// Translated labels rendered by the media file information dialog.
#[expect(missing_docs, reason = "each field is named for the text it holds")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigMediaFileMetadataDialogLabels {
    pub title: String,
    pub copy: String,
    pub copied: String,
    pub copy_all: String,
    pub open_folder: String,
    pub track_title: String,
    pub artist: String,
    pub album: String,
    pub missing: String,
    pub unreadable: String,
    pub file_size: String,
    pub duration: String,
    pub container: String,
    pub format: String,
    pub bitrate: String,
    pub video_stream: String,
    pub audio_stream: String,
    pub subtitle_stream: String,
    pub codec: String,
    pub language: String,
    pub resolution: String,
    pub pixel_format: String,
    pub frame_rate: String,
    pub sample_rate: String,
    pub channels: String,
}

impl BigMediaFileMetadataDialogLabels {
    /// Translate every label through `text` and return a populated set.
    #[must_use]
    pub fn translated(mut text: impl FnMut(&str) -> String) -> Self {
        Self {
            title: text("File Information"),
            copy: text("Copy"),
            copied: text("Copied"),
            copy_all: text("Copy All"),
            open_folder: text("Open Folder"),
            track_title: text("Title"),
            artist: text("Artist"),
            album: text("Album"),
            missing: text(
                "This file was not found. It may have been moved, renamed or deleted, or its drive may be disconnected.",
            ),
            unreadable: text(
                "The format of this file could not be read. It may be damaged, or you may not have permission to open it.",
            ),
            file_size: text("File Size"),
            duration: text("Duration"),
            container: text("Container"),
            format: text("Format"),
            bitrate: text("Bitrate"),
            video_stream: text("Video Stream"),
            audio_stream: text("Audio Stream"),
            subtitle_stream: text("Subtitle Stream"),
            codec: text("Codec"),
            language: text("Language"),
            resolution: text("Resolution"),
            pixel_format: text("Pixel Format"),
            frame_rate: text("Frame Rate"),
            sample_rate: text("Sample Rate"),
            channels: text("Channels"),
        }
    }
}

/// Builder spec for [`show_media_file_metadata_dialog`].
///
/// Build with [`BigMediaFileMetadataDialogSpec::new`], then add what is known
/// before the file is read.
#[expect(missing_docs, reason = "each field is named for the text it holds")]
#[derive(Clone)]
pub struct BigMediaFileMetadataDialogSpec {
    pub file_path: PathBuf,
    pub labels: BigMediaFileMetadataDialogLabels,
    pub track_title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<f64>,
    pub open_folder: Option<OpenContainingFolderCallback>,
}

impl BigMediaFileMetadataDialogSpec {
    /// Build a spec that names only the file; empty words get no row.
    #[must_use]
    pub fn new(file_path: PathBuf, labels: BigMediaFileMetadataDialogLabels) -> Self {
        Self {
            file_path,
            labels,
            track_title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration_secs: None,
            open_folder: None,
        }
    }

    /// Add a duration row; non-positive durations are stored as [`None`].
    #[must_use]
    pub fn duration_secs(mut self, duration_secs: f64) -> Self {
        self.duration_secs = (duration_secs > 0.0).then_some(duration_secs);
        self
    }
}

/// What reading the file gave, for [`BigMediaFileMetadataDialog::show_report`].
#[derive(Debug, Clone, PartialEq)]
pub enum BigMediaFileReport {
    /// A stream, not a file on this computer: nothing more to show.
    Stream,
    /// No file is at the path.
    Missing,
    /// The file is there, but its format could not be read.
    Unreadable {
        /// The file's size in bytes, when that much could be read.
        size: Option<u64>,
    },
    /// The file was read.
    Read {
        /// The file's size in bytes.
        size: u64,
        /// ffprobe's JSON report: `format` and `streams`.
        media_metadata: serde_json::Value,
    },
}

/// An open file information dialog, waiting for what the file holds. It does
/// not keep the dialog's widgets once the dialog is closed.
pub struct BigMediaFileMetadataDialog {
    content: glib::WeakRef<gtk::Box>,
    basic_group: glib::WeakRef<adw::PreferencesGroup>,
    spinner: glib::WeakRef<adw::Spinner>,
    labels: BigMediaFileMetadataDialogLabels,
    copyable_metadata_lines: CopyableMetadataLines,
}

impl BigMediaFileMetadataDialog {
    /// Replace the spinner by `report`; nothing once the dialog is closed.
    pub fn show_report(self, report: &BigMediaFileReport) {
        let (Some(content), Some(basic_group)) =
            (self.content.upgrade(), self.basic_group.upgrade())
        else {
            return;
        };
        if let Some(spinner) = self.spinner.upgrade() {
            content.remove(&spinner);
        }
        let (size, problem) = match report {
            BigMediaFileReport::Stream => (None, None),
            BigMediaFileReport::Missing => (None, Some(&self.labels.missing)),
            BigMediaFileReport::Unreadable { size } => (*size, Some(&self.labels.unreadable)),
            BigMediaFileReport::Read { size, .. } => (Some(*size), None),
        };
        if let Some(size) = size {
            basic_group.add(&copyable_metadata_row(
                &self.labels.file_size,
                &file_size(size),
                &self.labels,
                &self.copyable_metadata_lines,
            ));
        }
        if let Some(problem) = problem {
            let label = gtk::Label::builder()
                .label(problem)
                .wrap(true)
                .xalign(0.0)
                .build();
            content.append(&label);
            announce_from_window(&label, problem, gtk::AccessibleAnnouncementPriority::Medium);
        }
        if let BigMediaFileReport::Read { media_metadata, .. } = report {
            append_container_group(
                &content,
                media_metadata,
                &self.labels,
                &self.copyable_metadata_lines,
            );
            append_stream_groups(
                &content,
                media_metadata,
                &self.labels,
                &self.copyable_metadata_lines,
            );
        }
    }
}

/// Present a copyable media file information dialog as a transient child of
/// `parent`, with a spinner until the returned handle shows the file's report.
#[must_use]
pub fn show_media_file_metadata_dialog(
    parent: &impl IsA<gtk::Window>,
    spec: BigMediaFileMetadataDialogSpec,
) -> BigMediaFileMetadataDialog {
    let dialog = secondary_window(|builder| {
        builder
            .title(&spec.labels.title)
            .modal(true)
            .transient_for(parent)
            .default_width(500)
            .default_height(600)
    });

    let page = BigDialogPage::scrolled();
    let copyable_metadata_lines = CopyableMetadataLines::new();
    let copy_all_button = copy_all_button(&spec.labels.copy_all, copyable_metadata_lines.clone());
    page.header().pack_end(&copy_all_button);

    let content = page.content().clone();
    content.set_spacing(12);
    let basic_group = append_basic_group(&content, &spec, &copyable_metadata_lines);
    let spinner = adw::Spinner::builder().height_request(32).build();
    content.append(&spinner);

    let root = page.into_root();
    dialog.set_content(Some(&root));
    dialog.present();
    BigMediaFileMetadataDialog {
        content: content.downgrade(),
        basic_group: basic_group.downgrade(),
        spinner: spinner.downgrade(),
        labels: spec.labels,
        copyable_metadata_lines,
    }
}

fn copyable_metadata_row(
    title: &str,
    value: &str,
    labels: &BigMediaFileMetadataDialogLabels,
    copyable_metadata_lines: &CopyableMetadataLines,
) -> adw::ActionRow {
    BigCopyableDetailRow::new(
        // Values come from the file and its tags: "Tom & Jerry" is text.
        BigCopyableDetailRowSpec::new(title, value, &labels.copy, &labels.copied),
        Some(copyable_metadata_lines),
    )
    .into_row()
}

fn append_basic_group(
    list: &gtk::Box,
    spec: &BigMediaFileMetadataDialogSpec,
    copyable_metadata_lines: &CopyableMetadataLines,
) -> adw::PreferencesGroup {
    let filename = spec
        .file_path
        .file_name()
        .map_or_default(|name| name.to_string_lossy().to_string());
    copyable_metadata_lines.push_line(filename.clone());

    let group = BigPreferencesGroupSpec::new(gtk::glib::markup_escape_text(&filename)).build();
    if spec.file_path.parent().is_some() {
        append_open_folder_button(&group, spec);
    }

    for (title, value) in [
        (&spec.labels.track_title, &spec.track_title),
        (&spec.labels.artist, &spec.artist),
        (&spec.labels.album, &spec.album),
    ] {
        if !value.is_empty() {
            group.add(&copyable_metadata_row(
                title,
                value,
                &spec.labels,
                copyable_metadata_lines,
            ));
        }
    }

    if let Some(duration) = spec.duration_secs {
        group.add(&copyable_metadata_row(
            &spec.labels.duration,
            &duration_hms(duration),
            &spec.labels,
            copyable_metadata_lines,
        ));
    }

    list.append(&group);
    group
}

fn append_open_folder_button(group: &adw::PreferencesGroup, spec: &BigMediaFileMetadataDialogSpec) {
    let Some(open_folder) = &spec.open_folder else {
        return;
    };
    let open_button = gtk::Button::builder()
        .label(&spec.labels.open_folder)
        .css_classes(["flat"])
        .build();
    let target = spec.file_path.clone();
    let open_folder_callback = open_folder.clone();
    open_button.connect_clicked(move |_| {
        open_folder_callback(target.clone());
    });
    group.set_header_suffix(Some(&open_button));
}

fn append_container_group(
    list: &gtk::Box,
    media_metadata: &serde_json::Value,
    labels: &BigMediaFileMetadataDialogLabels,
    copyable_metadata_lines: &CopyableMetadataLines,
) {
    let Some(fmt) = media_metadata.get("format") else {
        return;
    };
    push_section_header(copyable_metadata_lines, &labels.container);

    let group = BigPreferencesGroupSpec::new(&labels.container).build();
    if let Some(name) = fmt
        .get("format_long_name")
        .and_then(serde_json::Value::as_str)
    {
        group.add(&copyable_metadata_row(
            &labels.format,
            // FFmpeg's word for sound without a container around it.
            name.trim_prefix("raw "),
            labels,
            copyable_metadata_lines,
        ));
    }
    if let Some(bitrate) = fmt
        .get("bit_rate")
        .and_then(serde_json::Value::as_str)
        .and_then(|raw| raw.parse::<u64>().ok())
        .and_then(|bits| i64::try_from(bits).ok())
    {
        group.add(&copyable_metadata_row(
            &labels.bitrate,
            &crate::audio::labels::bitrate_kbps_label_from_bps(bitrate),
            labels,
            copyable_metadata_lines,
        ));
    }
    list.append(&group);
}

fn append_stream_groups(
    list: &gtk::Box,
    media_metadata: &serde_json::Value,
    labels: &BigMediaFileMetadataDialogLabels,
    copyable_metadata_lines: &CopyableMetadataLines,
) {
    let Some(streams) = media_metadata
        .get("streams")
        .and_then(serde_json::Value::as_array)
    else {
        return;
    };
    for stream in streams {
        append_stream_group(list, stream, labels, copyable_metadata_lines);
    }
}

fn append_stream_group(
    list: &gtk::Box,
    stream: &serde_json::Value,
    labels: &BigMediaFileMetadataDialogLabels,
    copyable_metadata_lines: &CopyableMetadataLines,
) {
    let codec_type = stream
        .get("codec_type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");
    let codec_name = stream
        .get("codec_long_name")
        .or_else(|| stream.get("codec_name"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown");

    let title = match codec_type {
        "video" => labels.video_stream.clone(),
        "audio" => labels.audio_stream.clone(),
        "subtitle" => labels.subtitle_stream.clone(),
        _ => codec_type.to_string(),
    };
    push_section_header(copyable_metadata_lines, &title);

    let group = BigPreferencesGroupSpec::new(&title).build();
    group.add(&copyable_metadata_row(
        &labels.codec,
        codec_name,
        labels,
        copyable_metadata_lines,
    ));

    match codec_type {
        "video" => append_video_stream_rows(&group, stream, labels, copyable_metadata_lines),
        "audio" => append_audio_stream_rows(&group, stream, labels, copyable_metadata_lines),
        _ => {}
    }
    if let Some(lang) = stream
        .get("tags")
        .and_then(|tags| tags.get("language"))
        .and_then(serde_json::Value::as_str)
    {
        group.add(&copyable_metadata_row(
            &labels.language,
            lang,
            labels,
            copyable_metadata_lines,
        ));
    }
    list.append(&group);
}

fn append_video_stream_rows(
    group: &adw::PreferencesGroup,
    stream: &serde_json::Value,
    labels: &BigMediaFileMetadataDialogLabels,
    copyable_metadata_lines: &CopyableMetadataLines,
) {
    if let (Some(width), Some(height)) = (
        stream.get("width").and_then(serde_json::Value::as_u64),
        stream.get("height").and_then(serde_json::Value::as_u64),
    ) {
        let label = resolution_label(width, height);
        group.add(&copyable_metadata_row(
            &labels.resolution,
            &format!("{width}x{height} ({label})"),
            labels,
            copyable_metadata_lines,
        ));
    }
    if let Some(pix_fmt) = stream.get("pix_fmt").and_then(serde_json::Value::as_str) {
        group.add(&copyable_metadata_row(
            &labels.pixel_format,
            pix_fmt,
            labels,
            copyable_metadata_lines,
        ));
    }
    if let Some(fps) = stream
        .get("r_frame_rate")
        .and_then(serde_json::Value::as_str)
    {
        group.add(&copyable_metadata_row(
            &labels.frame_rate,
            &format_fps(fps),
            labels,
            copyable_metadata_lines,
        ));
    }
}

fn append_audio_stream_rows(
    group: &adw::PreferencesGroup,
    stream: &serde_json::Value,
    labels: &BigMediaFileMetadataDialogLabels,
    copyable_metadata_lines: &CopyableMetadataLines,
) {
    if let Some(sample_rate) = stream
        .get("sample_rate")
        .and_then(serde_json::Value::as_str)
    {
        let rate = sample_rate.parse().unwrap_or(0);
        group.add(&copyable_metadata_row(
            &labels.sample_rate,
            &format!(
                "{sample_rate} Hz ({})",
                crate::text::text(sample_rate_label(rate))
            ),
            labels,
            copyable_metadata_lines,
        ));
    }
    if let Some(channels) = stream.get("channels").and_then(serde_json::Value::as_u64) {
        group.add(&copyable_metadata_row(
            &labels.channels,
            &channel_label(channels),
            labels,
            copyable_metadata_lines,
        ));
    }
}

fn push_section_header(copyable_metadata_lines: &CopyableMetadataLines, title: &str) {
    copyable_metadata_lines.push_line("");
    copyable_metadata_lines.push_line(format!("[{title}]"));
}

/// A picture's size as people call it: "4K", "1080p". Either side reaching a
/// size gives its name, since a wide film stored without its black bars keeps
/// only the width.
fn resolution_label(width: u64, height: u64) -> String {
    const NAMES: [(u64, u64, &str); 5] = [
        (7680, 4320, "8K"),
        (3840, 2160, "4K"),
        (2560, 1440, "1440p"),
        (1920, 1080, "1080p"),
        (1280, 720, "720p"),
    ];
    let (long, short) = (width.max(height), width.min(height));
    NAMES
        .iter()
        .find(|(least_long, least_short, _)| long >= *least_long || short >= *least_short)
        .map_or_else(|| format!("{short}p"), |(.., name)| (*name).to_owned())
}

/// Classify a sample rate as `Low`/`CD`/`Studio`/`Hi-Res`; pass it through
/// `text` to show it.
fn sample_rate_label(rate: u64) -> &'static str {
    match rate {
        0..=22050 => crate::text::gettext_noop("Low"),
        22051..=44100 => "CD",
        44101..=48000 => crate::text::gettext_noop("Studio"),
        _ => "Hi-Res",
    }
}

/// Render an ffmpeg rational frame-rate string (`num/den`) as `"<fps> fps"`.
fn format_fps(raw: &str) -> String {
    let Some((num, den)) = raw.split_once('/') else {
        return format!("{raw} fps");
    };
    let (Ok(n), Ok(d)) = (num.parse::<f64>(), den.parse::<f64>()) else {
        return format!("{raw} fps");
    };
    if d > 0.0 {
        format!("{} fps", crate::text::decimal_text(n / d, 2))
    } else {
        format!("{raw} fps")
    }
}

/// "Mono", "Stereo", "5.1" and "7.1", and the bare number of others.
fn channel_label(channels: u64) -> String {
    match channels {
        1 => crate::text::text("Mono"),
        2 => crate::text::text("Stereo"),
        6 => "5.1".to_owned(),
        8 => "7.1".to_owned(),
        _ => channels.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_named_by_either_side() {
        for (width, height, label) in [
            (640, 480, "480p"),
            (1920, 1080, "1080p"),
            (1440, 1080, "1080p"),
            (1080, 1920, "1080p"),
            (1920, 800, "1080p"),
            (1280, 534, "720p"),
            (3840, 1600, "4K"),
            (2560, 1440, "1440p"),
            (3840, 2160, "4K"),
            (2160, 3840, "4K"),
            (7680, 4320, "8K"),
        ] {
            assert_eq!(resolution_label(width, height), label, "{width}x{height}");
        }
    }

    #[test]
    fn media_labels_classify_known_values() {
        assert_eq!(sample_rate_label(44_100), "CD");
        assert_eq!(sample_rate_label(96_000), "Hi-Res");
    }

    #[test]
    fn media_values_format_for_dialog_rows() {
        assert_eq!(duration_hms(3_661.5), "1:01:01");
        assert_eq!(format_fps("30000/1001"), "29.97 fps");
        assert_eq!(format_fps("bad"), "bad fps");
        assert_eq!(channel_label(2), "Stereo");
        assert_eq!(channel_label(3), "3");
    }
}
