//! The video cards that encode, and what FFmpeg is told for each.
//!
//! What a card can do is asked of the card, by encoding two frames: its maker
//! and its age do not tell what its driver and this FFmpeg agree on.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use big_media_data::media_probe::LOCAL_INPUT_PROTOCOLS;

use super::picture::{Attempt, can_be_deep};
use super::source::{PictureTrack, VideoSource};
use super::{Encoder, PictureCodec};
use crate::error::{Error, Result};
use crate::process::{Cancel, run_within};
use crate::render::ffmpeg;

/// A driver that hangs says nothing, and a card waking up takes seconds.
const ANSWER_LIMIT: Duration = Duration::from_secs(30);
/// Name of the card in FFmpeg's options.
const CARD: &str = "card";
/// Name of the same card for what Quick Sync builds on.
const BELOW: &str = "below";
/// Name of the same card for OpenCL.
const MAPPER: &str = "mapper";

/// Who made a video card, in the order they are preferred from cards that do
/// the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CardMaker {
    /// NVIDIA.
    Nvidia,
    /// AMD.
    Amd,
    /// Intel.
    Intel,
}

/// A video card that [`Encoder::Card`] can ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoCard {
    /// Its render node.
    pub node: PathBuf,
    /// Who made it.
    pub maker: CardMaker,
}

/// Names of the devices of every maker, as the package `hwdata` has them.
const DEVICE_NAMES: &str = "/usr/share/hwdata/pci.ids";

/// The video cards of this computer, by their render nodes. No card is woken
/// for it.
#[must_use]
pub fn video_cards() -> Vec<VideoCard> {
    let mut found: Vec<_> = cards(Path::new("/sys"))
        .into_iter()
        .map(|card| VideoCard {
            node: card.node,
            maker: card.maker,
        })
        .collect();
    found.sort_unstable_by(|one, other| one.node.cmp(&other.node));
    found
}

impl VideoCard {
    /// What it is called, such as "NVIDIA GeForce GTX 1660 Ti". Reads a file of
    /// more than a megabyte.
    #[must_use]
    pub fn name(&self) -> String {
        let node = self.node.file_name().unwrap_or_default();
        let device = Path::new("/sys/class/drm").join(node).join("device/device");
        let names = std::fs::read(DEVICE_NAMES).unwrap_or_default();
        let device = std::fs::read_to_string(device).unwrap_or_default();
        self.maker.name_in(&names, device.trim())
    }
}

impl CardMaker {
    /// Its number on the bus, and its name.
    fn known_as(self) -> (&'static str, &'static str) {
        match self {
            Self::Nvidia => ("10de", "NVIDIA"),
            Self::Amd => ("1002", "AMD"),
            Self::Intel => ("8086", "Intel"),
        }
    }

    /// The name that `names` gives its `device`, written as `0x2182`; its own
    /// where there is none.
    fn name_in(self, names: &[u8], device: &str) -> String {
        let (number, maker) = self.known_as();
        let device = device.trim_start_matches("0x");
        // Devices follow their maker, each after a tab, and what a card has of
        // its own follows after two.
        let found = names
            .split(|byte| *byte == b'\n')
            .skip_while(|line| !line.starts_with(number.as_bytes()))
            .skip(1)
            .take_while(|line| line.starts_with(b"\t") || line.starts_with(b"#"))
            .find_map(|line| line.strip_prefix(b"\t")?.strip_prefix(device.as_bytes()))
            .filter(|_| !device.is_empty());
        let name = String::from_utf8_lossy(found.unwrap_or_default());
        // The chip, and between brackets the card people buy.
        let name = match name
            .split_once('[')
            .and_then(|(_, sold)| sold.split_once(']'))
        {
            Some((sold, _)) => sold,
            None => name.trim(),
        };
        format!("{maker} {name}").trim_end().to_owned()
    }
}

/// How FFmpeg reaches a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interface {
    Nvenc,
    QuickSync,
    Vaapi,
}

/// A video card, as it encodes one codec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Card {
    /// Its render node.
    node: PathBuf,
    maker: CardMaker,
    /// Its place among the cards of its maker, by where they are connected.
    place: usize,
    interface: Interface,
    /// It encodes in 10 bits, not 8.
    is_deep: bool,
    /// It decodes the source too.
    decodes: bool,
    /// It turns the high range of the source into the standard one.
    tone_maps: bool,
}

impl Card {
    /// The card that `encoder` says for `codec`, in 10 bits when `is_deep`, if
    /// one can.
    pub(super) fn choose(
        encoder: &Encoder,
        codec: PictureCodec,
        is_deep: bool,
        cancel: &Cancel,
    ) -> Result<Option<Self>> {
        let cards = match encoder {
            Encoder::Processor => return Ok(None),
            Encoder::Automatic => awake(Path::new("/sys")),
            Encoder::Card(node) => {
                let mut cards = cards(Path::new("/sys"));
                cards.retain(|card| card.node == *node);
                cards
            }
        };
        let able = |codec, is_deep| -> Result<Vec<Self>> {
            let mut able = Vec::with_capacity(cards.len());
            for card in &cards {
                able.extend(card.encoding(codec, is_deep, cancel)?);
            }
            Ok(able)
        };
        let mut chosen = able(codec, is_deep)?;
        if chosen.len() > 1 {
            // The one with the newest codecs is the better encoder of the others.
            for newer in [PictureCodec::Av1, PictureCodec::Vp9] {
                let able = able(newer, can_be_deep(newer))?;
                let nodes: Vec<_> = able.into_iter().map(|card| card.node).collect();
                if let [only] = &*nodes
                    && chosen.iter().any(|card| card.node == *only)
                {
                    chosen.retain(|card| card.node == *only);
                    break;
                }
            }
        }
        Ok(chosen.into_iter().min_by_key(|card| card.maker))
    }

    /// The ways to encode `source` on this card, the best first. One that
    /// decodes or maps tones where the card cannot fails before its first frame,
    /// so decoding is only tried before when `is_tried`. Damage inside the frames
    /// of the source is only sure to be told when `tells_damage`, since cards
    /// decode them without a word.
    pub(super) fn ways(
        &self,
        source: &VideoSource,
        needs_tone_map: bool,
        tells_damage: bool,
        is_tried: bool,
        cancel: &Cancel,
    ) -> Result<Vec<Self>> {
        let mapping = Self {
            tone_maps: needs_tone_map,
            ..self.clone()
        };
        let decoding = Self {
            decodes: true,
            ..mapping.clone()
        };
        let mut ways = Vec::with_capacity(3);
        if !tells_damage
            && source.picture.is_common()
            && (!is_tried || decoding.can_decode(source, cancel)?)
        {
            ways.push(decoding);
        }
        if needs_tone_map {
            ways.push(mapping);
        }
        ways.push(self.clone());
        Ok(ways)
    }

    /// This card as it encodes `codec`, in 10 bits when `is_deep`, if it does.
    fn encoding(
        &self,
        codec: PictureCodec,
        is_deep: bool,
        cancel: &Cancel,
    ) -> Result<Option<Self>> {
        let interfaces: &[_] = match self.maker {
            CardMaker::Nvidia => &[Interface::Nvenc],
            CardMaker::Amd => &[Interface::Vaapi],
            // What runs Quick Sync is seldom installed for the older ones.
            CardMaker::Intel => &[Interface::QuickSync, Interface::Vaapi],
        };
        for &interface in interfaces {
            let card = Self {
                interface,
                is_deep,
                ..self.clone()
            };
            if card.can_encode(codec, cancel)? {
                return Ok(Some(card));
            }
        }
        Ok(None)
    }

    fn can_encode(&self, codec: PictureCodec, cancel: &Cancel) -> Result<bool> {
        let Some(name) = self.interface.encoder(codec) else {
            return Ok(false);
        };
        let mut command = ffmpeg()?;
        self.prepare(&mut command);
        command
            .args(["-f", "lavfi", "-i", "color=gray:s=320x240:r=25:d=0.08"])
            .args(["-vf", &self.given().join(",")])
            .args(["-c:v", name, "-f", "null", "-"]);
        self.answers(command, cancel)
    }

    fn can_decode(&self, source: &VideoSource, cancel: &Cancel) -> Result<bool> {
        let mut command = ffmpeg()?;
        self.prepare(&mut command);
        command
            .args(self.input(true))
            .args(["-xerror", "-noautorotate"])
            .args(LOCAL_INPUT_PROTOCOLS)
            .arg("-i")
            .arg(&source.path)
            .args(["-map", &format!("0:{}", source.picture.index)])
            // Fails where FFmpeg decoded it without the card.
            .args(["-vf", &format!("format={}", self.interface.memory())])
            .args(["-frames:v", "1", "-f", "null", "-"]);
        self.answers(command, cancel)
    }

    fn answers(&self, command: Command, cancel: &Cancel) -> Result<bool> {
        match run_within(ANSWER_LIMIT, cancel, command) {
            Ok(_) => Ok(true),
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(Error::Failed { details, .. }) => {
                log::info!("{}: {details}", self.node.display());
                Ok(false)
            }
        }
    }

    /// Tell `command` of the card, before its inputs.
    pub(super) fn prepare(&self, command: &mut Command) {
        let node = self.node.display();
        let mut filters = CARD;
        let devices = match self.interface {
            Interface::Nvenc => {
                // Else the fastest comes first.
                command.env("CUDA_DEVICE_ORDER", "PCI_BUS_ID");
                let mut devices = vec![format!("cuda={CARD}:{}", self.place)];
                if self.tone_maps {
                    devices.push(format!("opencl={MAPPER}:,platform_vendor=NVIDIA"));
                    filters = MAPPER;
                }
                devices
            }
            Interface::Vaapi => vec![format!("vaapi={CARD}:{node}")],
            Interface::QuickSync => vec![
                format!("vaapi={BELOW}:{node}"),
                format!("qsv={CARD}@{BELOW}"),
            ],
        };
        for device in devices {
            command.args(["-init_hw_device", &device]);
        }
        command.args(["-filter_hw_device", filters]);
    }

    /// The options of an input it decodes. Its frames can stay in the card.
    pub(super) fn input(&self, stays: bool) -> Vec<&'static str> {
        if !self.decodes {
            return Vec::new();
        }
        let memory = self.interface.memory();
        if stays {
            return vec![
                "-hwaccel",
                memory,
                "-hwaccel_device",
                CARD,
                "-hwaccel_output_format",
                memory,
            ];
        }
        // Quick Sync keeps every frame in the card.
        let (memory, card) = match self.interface {
            Interface::QuickSync => (Interface::Vaapi.memory(), BELOW),
            Interface::Nvenc | Interface::Vaapi => (memory, CARD),
        };
        vec!["-hwaccel", memory, "-hwaccel_device", card]
    }

    pub(super) fn decodes(&self) -> bool {
        self.decodes
    }

    /// The filters that bring frames of a high range to the standard one and to
    /// `size`, where the card does that. They take and give them outside it.
    pub(super) fn tone_map(&self, size: Option<(u32, u32)>) -> Option<String> {
        let size = |filter, end| {
            size.map_or_else(String::new, |(width, height)| {
                format!("{filter}w={width}:h={height}{end}")
            })
        };
        self.tone_maps.then(|| match self.interface {
            // The hable of this filter is far darker than the others.
            Interface::Nvenc => format!(
                "{}format=p010le,hwupload,tonemap_opencl=tonemap=mobius:desat=0:\
                 p=bt709:t=bt709:m=bt709:r=tv:format=nv12,hwdownload,format=nv12,\
                 setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv",
                size("scale=", ",")
            ),
            // It finds the card by itself.
            Interface::QuickSync | Interface::Vaapi => format!(
                "libplacebo={}tonemapping=hable:color_primaries=bt709:color_trc=bt709:\
                 colorspace=bt709:range=tv:format=nv12",
                size("", ":")
            ),
        })
    }

    /// Whether it can take only a part of a frame.
    pub(super) fn crops(&self) -> bool {
        self.interface == Interface::Vaapi
    }

    /// The filter that turns a frame in the card to `direction`, as FFmpeg names
    /// it, where that gives the same picture as outside it.
    pub(super) fn turned(&self, direction: &str) -> Option<String> {
        // Those of AMD and Intel turn the padding of the frame along with it.
        (self.interface == Interface::Nvenc).then(|| format!("transpose_cuda=dir={direction}"))
    }

    /// The filter that joins the lines of an interlaced frame it decoded.
    pub(super) fn deinterlaced(&self) -> Option<&'static str> {
        (self.interface == Interface::Nvenc && self.decodes)
            .then_some("bwdif_cuda=mode=send_frame:deint=interlaced")
    }

    /// Whether the headers in the stream are others than those FFmpeg gives the
    /// file, with which some players show a green picture. FFmpeg finds the
    /// right ones only when it copies the picture from a file of its own.
    pub(super) fn changes_headers(&self) -> bool {
        self.maker == CardMaker::Amd
    }

    /// Whether it encodes the pixels it decodes `track` to.
    pub(super) fn takes(&self, track: &PictureTrack) -> bool {
        self.is_deep == track.is_deep()
    }

    /// The pixels it encodes.
    fn pixels(&self) -> &'static str {
        if self.is_deep { "p010le" } else { "nv12" }
    }

    /// The filters that bring a frame to the encoder.
    pub(super) fn given(&self) -> Vec<String> {
        match self.interface {
            Interface::Nvenc => vec![format!("format={}", self.pixels())],
            Interface::QuickSync | Interface::Vaapi => self.taken(),
        }
    }

    /// The filters that bring a frame to the filters of the card.
    pub(super) fn taken(&self) -> Vec<String> {
        let mut filters = vec![format!("format={}", self.pixels())];
        filters.extend(match self.interface {
            Interface::QuickSync => {
                vec![
                    "hwupload=extra_hw_frames=64".to_owned(),
                    "format=qsv".to_owned(),
                ]
            }
            Interface::Nvenc | Interface::Vaapi => vec!["hwupload".to_owned()],
        });
        filters
    }

    /// The filter that gives a frame in the card its pixels and `size`.
    pub(super) fn scaled(&self, size: Option<(u32, u32)>) -> String {
        let size = size.map_or_else(String::new, |(width, height)| {
            format!("w={width}:h={height}:")
        });
        let name = match self.interface {
            Interface::Nvenc => "scale_cuda",
            Interface::QuickSync => "scale_qsv",
            Interface::Vaapi => "scale_vaapi",
        };
        format!("{name}={size}format={}", self.pixels())
    }

    /// The options that encode on it. The values of H.264 are those whose files
    /// televisions are known to play, `level` ten times its number there.
    pub(super) fn encoder(&self, attempt: &Attempt<'_>, level: u32) -> Vec<(&'static str, String)> {
        let codec = attempt.encoding.codec;
        let by_quality = |values: [u8; 6]| values[attempt.encoding.quality as usize].to_string();
        let name = self.interface.encoder(codec).unwrap_or_default();
        let mut options = vec![("-c:v:0", name.to_owned())];
        let mut add = |option, value: &str| options.push((option, value.to_owned()));
        let bitrate = attempt.bitrate.map(f64::round);
        match self.interface {
            Interface::Nvenc => {
                let preset = ["p4", "p4", "p5", "p6"][attempt.encoding.speed as usize];
                add("-preset:v:0", preset);
                add("-tune:v:0", "hq");
                add("-rc:v:0", "vbr");
                add("-temporal-aq:v:0", "1");
                add("-rc-lookahead:v:0", "32");
                if codec != PictureCodec::H264 {
                    add("-spatial-aq:v:0", "1");
                    add("-b_ref_mode:v:0", "middle");
                }
                if bitrate.is_none() {
                    add("-cq:v:0", &by_quality([19, 24, 28, 31, 34, 38]));
                } else {
                    add("-multipass:v:0", "fullres");
                }
            }
            Interface::Vaapi => {
                let mode = match (bitrate, codec, self.maker) {
                    (Some(_), ..) => "VBR",
                    // The driver of AMD knows no other constant quality.
                    (None, PictureCodec::Hevc, CardMaker::Nvidia | CardMaker::Intel) => "ICQ",
                    (None, ..) => "CQP",
                };
                add("-rc_mode:v:0", mode);
                if bitrate.is_none() {
                    let step = match codec {
                        PictureCodec::H264 => by_quality([18, 21, 24, 27, 30, 33]),
                        PictureCodec::Hevc => by_quality([22, 25, 28, 31, 34, 37]),
                        PictureCodec::Av1 | PictureCodec::Vp9 | PictureCodec::ProRes => {
                            by_quality([76, 96, 112, 124, 136, 152])
                        }
                    };
                    add("-global_quality:v:0", &step);
                }
            }
            Interface::QuickSync => {
                let preset =
                    ["medium", "medium", "slow", "veryslow"][attempt.encoding.speed as usize];
                add("-preset:v:0", preset);
                if matches!(codec, PictureCodec::H264 | PictureCodec::Hevc) {
                    add("-low_delay_brc:v:0", "1");
                    add("-mbbrc:v:0", "1");
                    add("-adaptive_i:v:0", "1");
                    add("-adaptive_b:v:0", "1");
                }
                if bitrate.is_none() {
                    let step = by_quality([18, 21, 24, 27, 30, 33]);
                    add("-global_quality:v:0", &step);
                }
            }
        }
        if self.changes_headers() {
            add("-bsf:v:0", "extract_extradata");
        }
        if codec == PictureCodec::H264 && self.interface != Interface::Nvenc {
            add("-profile:v:0", "high");
            add("-level:v:0", &level.to_string());
        }
        if let Some(bitrate) = bitrate {
            add("-b:v:0", &bitrate.to_string());
            add("-maxrate:v:0", &(bitrate * 1.5).floor().to_string());
            if self.interface != Interface::Vaapi {
                add("-bufsize:v:0", &(bitrate * 2.0).to_string());
            }
        }
        options
    }
}

impl Interface {
    /// The name FFmpeg gives to frames in the card and to its decoders.
    fn memory(self) -> &'static str {
        match self {
            Self::Nvenc => "cuda",
            Self::QuickSync => "qsv",
            Self::Vaapi => "vaapi",
        }
    }

    fn encoder(self, codec: PictureCodec) -> Option<&'static str> {
        match (self, codec) {
            (Self::Nvenc, PictureCodec::H264) => Some("h264_nvenc"),
            (Self::Nvenc, PictureCodec::Hevc) => Some("hevc_nvenc"),
            (Self::Nvenc, PictureCodec::Av1) => Some("av1_nvenc"),
            (Self::QuickSync, PictureCodec::H264) => Some("h264_qsv"),
            (Self::QuickSync, PictureCodec::Hevc) => Some("hevc_qsv"),
            (Self::QuickSync, PictureCodec::Av1) => Some("av1_qsv"),
            (Self::QuickSync, PictureCodec::Vp9) => Some("vp9_qsv"),
            (Self::Vaapi, PictureCodec::H264) => Some("h264_vaapi"),
            (Self::Vaapi, PictureCodec::Hevc) => Some("hevc_vaapi"),
            (Self::Vaapi, PictureCodec::Av1) => Some("av1_vaapi"),
            (Self::Vaapi, PictureCodec::Vp9) => Some("vp9_vaapi"),
            (Self::Nvenc, PictureCodec::Vp9) | (_, PictureCodec::ProRes) => None,
        }
    }
}

/// The cards of the makers known, of a system whose `/sys` is at `system`.
fn cards(system: &Path) -> Vec<Card> {
    let Ok(entries) = std::fs::read_dir(system.join("class/drm")) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.file_name().as_encoded_bytes().starts_with(b"renderD"))
        .filter_map(|entry| {
            let device = entry.path().join("device");
            let maker = match std::fs::read_to_string(device.join("vendor")).ok()?.trim() {
                "0x10de" => CardMaker::Nvidia,
                "0x1002" => CardMaker::Amd,
                "0x8086" => CardMaker::Intel,
                _ => return None,
            };
            let slot = std::fs::canonicalize(&device).ok()?;
            Some((slot, maker, entry.file_name()))
        })
        .collect();
    found.sort_unstable();
    let mut placed: Vec<Card> = Vec::with_capacity(found.len());
    for (_, maker, name) in found {
        placed.push(Card {
            node: Path::new("/dev/dri").join(name),
            maker,
            place: placed.iter().filter(|card| card.maker == maker).count(),
            interface: Interface::Vaapi,
            is_deep: false,
            decodes: false,
            tone_maps: false,
        });
    }
    placed
}

/// [`cards`] without those that sleep, while the battery feeds one that does
/// not: waking a card costs more than it saves.
fn awake(system: &Path) -> Vec<Card> {
    let mut cards = cards(system);
    if cards.len() > 1 && is_on_battery(system) {
        let sleeps = |card: &Card| {
            let name = card.node.file_name().unwrap_or_default();
            let status = system
                .join("class/drm")
                .join(name)
                .join("device/power/runtime_status");
            std::fs::read_to_string(status).is_ok_and(|status| status.trim() == "suspended")
        };
        if !cards.iter().all(sleeps) {
            cards.retain(|card| !sleeps(card));
        }
    }
    cards
}

fn is_on_battery(system: &Path) -> bool {
    let Ok(supplies) = std::fs::read_dir(system.join("class/power_supply")) else {
        return false;
    };
    let mut has_battery = false;
    for supply in supplies.flatten() {
        let says = |name: &str, value: &str| {
            std::fs::read_to_string(supply.path().join(name)).is_ok_and(|text| text.trim() == value)
        };
        if says("online", "1") {
            return false;
        }
        // That of a mouse feeds nothing else.
        has_battery |= says("type", "Battery") && !says("scope", "Device");
    }
    has_battery
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    /// A `/sys` whose cards are `(render node, address, vendor, power)`.
    fn system(cards: &[(&str, &str, &str, &str)]) -> tempfile::TempDir {
        let system = tempfile::tempdir().unwrap();
        let drm = system.path().join("class/drm");
        for (node, address, vendor, power) in cards {
            let device = system.path().join("devices").join(address);
            fs::create_dir_all(device.join("power")).unwrap();
            fs::write(device.join("vendor"), format!("{vendor}\n")).unwrap();
            fs::write(device.join("power/runtime_status"), format!("{power}\n")).unwrap();
            fs::create_dir_all(drm.join(node)).unwrap();
            symlink(&device, drm.join(node).join("device")).unwrap();
        }
        system
    }

    fn names(cards: &[Card]) -> Vec<(&str, usize)> {
        let named = cards.iter().map(|card| {
            let name = card.node.strip_prefix("/dev/dri").unwrap();
            (name.to_str().unwrap(), card.place)
        });
        named.collect()
    }

    #[test]
    fn cards_count_by_where_they_are_connected() {
        let system = system(&[
            ("renderD128", "0000:0a:00.0", "0x10de", "active"),
            ("renderD129", "0000:01:00.0", "0x10de", "active"),
            ("renderD130", "0000:05:00.0", "0x1002", "active"),
            ("renderD131", "0000:06:00.0", "0x1af4", "active"),
            ("card0", "0000:0a:00.0", "0x10de", "active"),
        ]);
        let cards = cards(system.path());
        let expected = [("renderD129", 0), ("renderD130", 0), ("renderD128", 1)];
        assert_eq!(names(&cards), expected);
        assert!(super::cards(Path::new("/nonexistent")).is_empty());
    }

    #[test]
    fn a_card_is_called_what_it_is_sold_as() {
        let names = b"# List\n1002  AMD/ATI\n\t164c  Lucienne\n\t2182  Not this\n\
            10de  NVIDIA Corporation\n\t2182  TU116 [GeForce GTX 1660 Ti]\n\
            \t\t1043 86a5  Not this\n8086  Intel Corporation\n\t0116  Not this\n";
        for (maker, device, name) in [
            (CardMaker::Nvidia, "0x2182", "NVIDIA GeForce GTX 1660 Ti"),
            (CardMaker::Amd, "0x164c", "AMD Lucienne"),
            (CardMaker::Nvidia, "0x0116", "NVIDIA"),
            (CardMaker::Intel, "", "Intel"),
        ] {
            assert_eq!(maker.name_in(names, device), name);
        }
        assert_eq!(CardMaker::Intel.name_in(b"", "0x0116"), "Intel");
    }

    #[test]
    fn a_battery_wakes_no_card() {
        let both = [("renderD128", 0), ("renderD129", 0)];
        for (inner, mains, battery, expected) in [
            ("active", "0", "System", &both[..1]),
            ("suspended", "0", "System", &both),
            ("active", "1", "System", &both),
            // The battery of a mouse, in a computer without its own.
            ("active", "0", "Device", &both),
        ] {
            let system = system(&[
                ("renderD128", "0000:00:02.0", "0x8086", inner),
                ("renderD129", "0000:01:00.0", "0x10de", "suspended"),
            ]);
            let supplies = system.path().join("class/power_supply");
            for (name, file, value) in [
                ("AC", "type", "Mains"),
                ("AC", "online", mains),
                ("BAT0", "type", "Battery"),
                ("BAT0", "scope", battery),
            ] {
                fs::create_dir_all(supplies.join(name)).unwrap();
                fs::write(supplies.join(name).join(file), format!("{value}\n")).unwrap();
            }
            let cards = awake(system.path());
            assert_eq!(names(&cards), expected, "{inner} {mains} {battery}");
        }
    }
}
