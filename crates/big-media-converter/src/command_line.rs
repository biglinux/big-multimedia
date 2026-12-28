//! `big-video-converter` at a terminal: one video, and what becomes of it in
//! environment variables.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::fmt::Display;
use std::io::{self, IsTerminal, Write};
use std::mem::MaybeUninit;
use std::ops::RangeInclusive;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use big_media_convert::names::{
    self, CODECS, FORMATS, NOISE_MODELS, SOUND_CODECS, SUBTITLES, named, parse_kilobits,
    parse_rate, parse_size,
};
use big_media_convert::{
    Brightness, Cancel, CardMaker, ConvertedVideo, Cut, CutUse, Cuts, Effects, Encoder, Error,
    FfmpegOptions, Fitting, FrameRate, News, Noise, Originals, Pace, Picture, PictureCodec,
    PictureEncoding, Preset, Quality, SizeLimit, Sound, SoundCodec, SoundEncoding, Speed,
    Subtitles, VideoCard, VideoEntry, VideoFormat, VideoJob, VideoOutput, VideoSource,
    convert_videos, video_cards,
};
use big_os_kit::subprocess::find_program;

/// What the program is called when a person starts it.
pub const NAME: &str = "big-video-converter";

const HELP: &str = include_str!("help.txt");
/// What the program ends with.
type Status = u8;
const DONE: Status = 0;
const FAILED: Status = 1;
/// A setting cannot be used.
const MISUSED: Status = 2;
/// Files that FFmpeg could write and this program does not.
const OTHER_FORMATS: [&str; 6] = ["avi", "flv", "m4v", "mpeg", "mpg", "wmv"];
/// Settings of the program before this one that nothing needs.
const WITHOUT_EFFECT: [&str; 4] = [
    "ffprobe_executable",
    "gpu_probe_timeout",
    "gpu_smoke_test",
    "stall_timeout",
];

type Result<T> = std::result::Result<T, String>;

/// The settings, by name. An empty one counts as unset.
struct Settings(HashMap<String, OsString>);

impl Settings {
    fn new(variables: impl IntoIterator<Item = (OsString, OsString)>) -> Self {
        let set = variables.into_iter().filter(|(_, value)| !value.is_empty());
        Self(
            set.filter_map(|(name, value)| Some((name.into_string().ok()?, value)))
                .collect(),
        )
    }

    fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    fn path(&self, name: &str) -> Option<&Path> {
        self.0.get(name).map(Path::new)
    }

    /// The setting `name` as `read` understands it.
    fn read<T>(&self, name: &str, read: impl FnOnce(&str) -> Option<T>) -> Result<Option<T>> {
        let Some(value) = self.0.get(name) else {
            return Ok(None);
        };
        match value.to_str().and_then(read) {
            Some(read) => Ok(Some(read)),
            None => Err(format!("{name}={} cannot be used", value.display())),
        }
    }

    fn is_on(&self, name: &str) -> Result<bool> {
        let is_on = self.read(name, |value| match value {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        })?;
        Ok(is_on.unwrap_or(false))
    }

    fn number(&self, name: &str, range: RangeInclusive<f64>) -> Result<Option<f64>> {
        self.read(name, |value| {
            let number = value.parse().ok()?;
            range.contains(&number).then_some(number)
        })
    }

    /// The number `name`, or its `usual` one, when `switch` is on.
    fn strength(
        &self,
        switch: &str,
        name: &str,
        range: RangeInclusive<f64>,
        usual: f64,
    ) -> Result<Option<f64>> {
        let strength = self.number(name, range)?.unwrap_or(usual);
        Ok(self.is_on(switch)?.then_some(strength))
    }

    /// Take from `preset` what is unset.
    fn fill(&mut self, preset: &Preset) {
        let (video, audio) = (&preset.video, &preset.audio);
        let is_copy = video.codec.as_deref() == Some("copy");
        let is_open = !self.has("video_encoder") && !self.has("force_copy_video");
        let rate = preset.rate().filter(|_| !is_copy);
        let channels = audio
            .channels
            .filter(|count| names::channels(*count).is_some());
        let target = preset.target().and_then(names::target);
        for (name, value) in [
            (
                "force_copy_video",
                (is_copy && is_open).then(|| "1".to_owned()),
            ),
            (
                "video_encoder",
                video.codec.clone().filter(|_| !is_copy && is_open),
            ),
            ("video_quality", video.quality.clone()),
            ("preset", video.speed.clone()),
            ("gpu", video.gpu.clone()),
            (
                "video_resolution",
                video.resolution.clone().filter(|_| !is_copy),
            ),
            (
                "video_fps",
                rate.map(|rate| format!("{}/{}", rate.frames, rate.seconds)),
            ),
            ("audio_handling", audio.mode.clone()),
            ("audio_codec", audio.codec.clone()),
            (
                "audio_bitrate",
                preset.kilobits().map(|rate| format!("{rate}k")),
            ),
            ("audio_channels", channels.map(|count| count.to_string())),
            (
                "normalize_enabled",
                audio.normalize.map(|is_on| u8::from(is_on).to_string()),
            ),
            ("subtitle_extract", preset.subtitles().map(str::to_owned)),
            ("size_limit", target.map(|target| target.bytes.to_string())),
        ] {
            if let Some(value) = value {
                self.0.entry(name.to_owned()).or_insert(value.into());
            }
        }
    }
}

/// Where the new file goes and what it is.
#[derive(Debug, PartialEq)]
struct Destination {
    folder: Option<PathBuf>,
    /// Without its extension.
    name: Option<PathBuf>,
    format: Option<VideoFormat>,
}

impl Destination {
    fn read(settings: &Settings) -> Result<Self> {
        let chosen = settings.read("output_format", |name| named(&FORMATS, name))?;
        let absolute = |path: &Path| {
            std::path::absolute(path).map_err(|error| format!("{}: {error}", path.display()))
        };
        let Some(file) = settings.path("output_file") else {
            return Ok(Self {
                folder: settings.path("output_folder").map(absolute).transpose()?,
                name: None,
                format: chosen,
            });
        };
        let refused = |why: &str| Err(format!("output_file={}: {why}", file.display()));
        if file.is_dir() || file.as_os_str().as_bytes().ends_with(b"/") {
            return refused("this is a folder, which output_folder takes");
        }
        let extension = file
            .extension()
            .map(|extension| extension.to_string_lossy().to_lowercase());
        let extension = extension.as_deref().unwrap_or_default();
        let own = named(&FORMATS, extension);
        if chosen.is_none() && OTHER_FORMATS.contains(&extension) {
            return refused("only mp4, mkv, mov and webm files are written");
        }
        let has_extension = own.is_some() || chosen.is_some();
        let name = if has_extension {
            file.file_stem()
        } else {
            file.file_name()
        };
        let Some(name) = name else {
            return refused("this is no file name");
        };
        Ok(Self {
            folder: absolute(file)?.parent().map(Path::to_owned),
            name: Some(name.into()),
            format: chosen.or(own),
        })
    }
}

/// A conversion as the settings ask for it.
struct Asked {
    entry: VideoEntry,
    /// What the person may not expect.
    notes: Vec<String>,
}

impl Asked {
    /// What `settings` ask of the video at `path`, whose pictures change at
    /// `rate`, on a computer with `cards`.
    fn read(
        path: PathBuf,
        mut settings: Settings,
        rate: Option<FrameRate>,
        cards: &[VideoCard],
    ) -> Result<Self> {
        let mut notes = Vec::new();
        for name in WITHOUT_EFFECT {
            if settings.has(name) {
                notes.push(format!("{name} has no effect"));
            }
        }
        let preset = match settings.path("preset_file") {
            Some(file) => {
                let preset = Preset::text_of(file)
                    .and_then(|text| Preset::parse(&text))
                    .map_err(|error| format!("{}: {error}", file.display()))?;
                // Who wrote it may be another person.
                let reaching = preset.reaching_out();
                if !reaching.is_empty() {
                    return Err(format!(
                        "{}: it may open or write other files: {}; give this in options instead if you trust it",
                        file.display(),
                        reaching.join(", ")
                    ));
                }
                Some(preset)
            }
            None => None,
        };
        let mut destination = Destination::read(&settings)?;
        if let Some(preset) = &preset
            && !settings.is_on("BVC_PRESET_SETTINGS_RESOLVED")?
        {
            settings.fill(preset);
            let format = preset.format().and_then(|name| named(&FORMATS, name));
            destination.format = destination.format.or(format);
        }
        let settings = &settings;
        let is_copied = settings.is_on("force_copy_video")?;
        let codec = settings.read("video_encoder", |name| named(&CODECS, name))?;
        let format = destination.format.unwrap_or(match codec {
            Some(PictureCodec::ProRes) if !is_copied => VideoFormat::Mov,
            _ => VideoFormat::Mp4,
        });

        let picture = if is_copied {
            Picture::Kept
        } else {
            Picture::Encoded(encoding(settings, codec, format, &mut notes)?)
        };
        let cuts = settings.read("segments", segments)?.unwrap_or_default();
        if settings.is_on("keep_timecode")? && format != VideoFormat::Mov {
            return Err("keep_timecode needs output_format=mov".to_owned());
        }
        let effects = effects(settings)?;
        let sound = sound(
            settings,
            format,
            effects != Effects::NONE || !(cuts.is_empty() || is_copied),
        )?;
        let subtitles = if settings.is_on("only_extract_subtitles")? {
            Subtitles::Alone
        } else if cuts.is_empty() {
            let kept = settings.read("subtitle_extract", |name| named(&SUBTITLES, name))?;
            kept.unwrap_or(Subtitles::Beside)
        } else {
            Subtitles::None
        };
        let limit = settings.read("size_limit", |text| {
            let bytes = text.parse().ok()?;
            (100_000..=9_999_999_999_999)
                .contains(&bytes)
                .then_some(bytes)
        })?;
        let decoder = settings.read("force_decoder", |name| {
            let known = ["cuda", "vaapi", "qsv", "vulkan", "software"];
            known.into_iter().find(|known| *known == name)
        })?;
        let options = options(settings, rate)?;
        if is_copied && options.changes_picture() {
            notes.push("The picture is copied, so the options for it do nothing".to_owned());
        }
        let mut output = VideoOutput {
            format,
            picture,
            encoder: encoder(settings, cards, &mut notes)?,
            is_decoded_apart: settings.is_on("gpu_partial")? || decoder == Some("software"),
            effects: if sound == Sound::None {
                Effects::NONE
            } else {
                effects
            },
            sound,
            subtitles,
            marked: Cuts {
                used_for: CutUse::Together,
                in_marked_order: true,
            },
            folder: destination.folder,
            name: destination.name,
            limit: limit.map(|bytes| SizeLimit {
                bytes,
                fitting: Fitting::Detail,
            }),
            options,
            encoder_options: BTreeMap::new(),
        };
        if let Some(preset) = &preset {
            preset.add_to(&mut output);
        }
        let mut entry = VideoEntry::new(path, output);
        entry.clip.cuts = cuts;
        entry.clip.look.is_steady = settings.is_on("video_stabilize")?;
        entry.clip.sound_delay = settings.number("audio_delay", -10.0..=10.0)?.unwrap_or(0.0);
        let brightness = settings.read("source_hdr", |name| match name {
            "auto" => Some(Brightness::AsWritten),
            "pq" => Some(Brightness::Pq),
            "hlg" => Some(Brightness::Hlg),
            "sdr" => Some(Brightness::Standard),
            _ => None,
        })?;
        entry.clip.brightness = brightness.unwrap_or(Brightness::AsWritten);
        Ok(Self { entry, notes })
    }
}

/// How the picture is encoded, with the `codec` chosen or one for `format`.
fn encoding(
    settings: &Settings,
    codec: Option<PictureCodec>,
    format: VideoFormat,
    notes: &mut Vec<String>,
) -> Result<PictureEncoding> {
    let codec = match codec {
        Some(codec) if format.takes(codec) => codec,
        _ if format == VideoFormat::Webm => {
            notes.push("A webm file takes no such picture: it becomes VP9".to_owned());
            PictureCodec::Vp9
        }
        Some(_) => return Err("The output_format does not take this video_encoder".to_owned()),
        None => PictureCodec::H264,
    };
    let fit = settings.read("video_resolution", parse_size)?;
    Ok(PictureEncoding {
        codec,
        is_large_in_hevc: settings.is_on("uhd_h265")?,
        is_forced: true,
        quality: settings
            .read("video_quality", names::quality)?
            .unwrap_or(Quality::Medium),
        speed: settings
            .read("preset", names::speed)?
            .unwrap_or(Speed::Fast),
        fit: fit.map(|(width, height)| (width.max(height), width.min(height))),
        rate: settings.read("video_fps", parse_rate)?,
    })
}

/// What becomes of the sound. One that `changes` is encoded.
fn sound(settings: &Settings, format: VideoFormat, changes: bool) -> Result<Sound> {
    /// What the person asked for.
    enum Handling {
        Copied,
        Encoded,
        None,
    }
    let handling = settings.read("audio_handling", |name| match name {
        "copy" => Some(Handling::Copied),
        "reencode" => Some(Handling::Encoded),
        "none" => Some(Handling::None),
        _ => None,
    })?;
    let codec = settings.read("audio_codec", |name| named(&SOUND_CODECS, name))?;
    let bitrate = settings.read("audio_bitrate", parse_kilobits)?;
    let channels = settings.read("audio_channels", |count| {
        names::channels(count.parse().ok()?)
    })?;
    match handling.unwrap_or(Handling::Copied) {
        Handling::Copied if !changes => return Ok(Sound::Kept),
        Handling::None => return Ok(Sound::None),
        Handling::Copied | Handling::Encoded => {}
    }
    let codec = match codec.unwrap_or(SoundCodec::Aac) {
        codec if format.takes_sound(codec) => codec,
        _ if format == VideoFormat::Webm => SoundCodec::Opus,
        _ => return Err("The output_format does not take this audio_codec".to_owned()),
    };
    Ok(Sound::Encoded(SoundEncoding {
        codec,
        bitrate,
        channels,
    }))
}

fn effects(settings: &Settings) -> Result<Effects> {
    let model = settings.read("noise_model", |number| {
        NOISE_MODELS.get(number.parse::<usize>().ok()?).copied()
    })?;
    let (model, full) = model.unwrap_or(NOISE_MODELS[0]);
    let strength = settings.strength("noise_reduction", "noise_strength", 0.0..=1.0, 1.0)?;
    let sensitivity = settings.read("voice_only_sensitivity", |number| {
        number
            .parse()
            .ok()
            .filter(|number| (1..=5).contains(number))
    })?;
    let voice_only = settings
        .is_on("voice_only")?
        .then_some(sensitivity.unwrap_or(3));
    settings.read("eq_octaves", |width| {
        (width.parse() == Ok(1.0)).then_some(())
    })?;
    let is_equalized = settings.is_on("eq_enabled")?;
    let gains = settings.read("eq_bands", |text| {
        let gains: Vec<f64> = text
            .split(',')
            .map(|gain| gain.parse().ok())
            .collect::<Option<_>>()?;
        <[f64; 10]>::try_from(gains).ok()
    })?;
    Ok(Effects {
        low_cut: settings.strength("hpf_enabled", "hpf_frequency", 20.0..=500.0, 80.0)?,
        compressor: settings.strength(
            "compressor_enabled",
            "compressor_intensity",
            0.0..=1.0,
            1.0,
        )?,
        noise: strength.map(|strength| Noise {
            model,
            strength: model.strength(strength * full),
            voice_only,
        }),
        gate: settings.strength("noise_gate", "gate_intensity", 0.0..=1.0, 0.5)?,
        equalizer: gains.filter(|_| is_equalized).unwrap_or_default(),
        standard_volume: settings.is_on("normalize_enabled")?,
        ..Effects::NONE
    })
}

/// What encodes the picture.
fn encoder(settings: &Settings, cards: &[VideoCard], notes: &mut Vec<String>) -> Result<Encoder> {
    /// What the person named.
    enum Named {
        Any,
        Vulkan,
        Processor,
        Card(&'static [CardMaker]),
    }
    let forced = settings.read("force_encoder", |name| match name {
        "nvenc" => Some(Named::Card(&[CardMaker::Nvidia])),
        "vaapi" => Some(Named::Card(&[CardMaker::Amd, CardMaker::Intel])),
        "qsv" => Some(Named::Card(&[CardMaker::Intel])),
        "vulkan" => Some(Named::Vulkan),
        "software" => Some(Named::Processor),
        _ => None,
    })?;
    let chosen = settings.read("gpu", |name| match name {
        "auto" => Some(Named::Any),
        "nvidia" => Some(Named::Card(&[CardMaker::Nvidia])),
        "amd" => Some(Named::Card(&[CardMaker::Amd])),
        "intel" => Some(Named::Card(&[CardMaker::Intel])),
        "vulkan" => Some(Named::Vulkan),
        "software" => Some(Named::Processor),
        _ => None,
    })?;
    let node = settings.path("gpu_device");
    if let Some(node) = node
        && !cards.iter().any(|card| card.node == node)
    {
        return Err(format!(
            "gpu_device={}: no video card is there",
            node.display()
        ));
    }
    if settings.is_on("force_software")? {
        return Ok(Encoder::Processor);
    }
    Ok(match forced.or(chosen).unwrap_or(Named::Any) {
        Named::Processor => Encoder::Processor,
        _ if let Some(node) = node => Encoder::Card(node.to_owned()),
        Named::Any => Encoder::Automatic,
        Named::Vulkan => {
            notes.push("Nothing is encoded with Vulkan: the best card is chosen".to_owned());
            Encoder::Automatic
        }
        Named::Card(makers) => {
            let of = |maker: &CardMaker| cards.iter().find(|card| card.maker == *maker);
            if let Some(card) = makers.iter().find_map(of) {
                Encoder::Card(card.node.clone())
            } else {
                notes.push("This computer has no such video card: the best is chosen".to_owned());
                Encoder::Automatic
            }
        }
    })
}

/// More for FFmpeg, on a picture that changes at `rate` when nothing else is
/// chosen.
fn options(settings: &Settings, rate: Option<FrameRate>) -> Result<FfmpegOptions> {
    let mut words = Vec::new();
    let bitrate = settings.read("video_bitrate", |text| {
        let bits: u64 = text.parse().ok()?;
        (10_000..=9_999_999_999).contains(&bits).then_some(bits)
    })?;
    if let Some(bits) = bitrate {
        for (name, bits) in [
            ("-b:v", bits),
            ("-maxrate:v", bits * 3 / 2),
            ("-bufsize:v", bits * 2),
        ] {
            words.extend([name.to_owned(), bits.to_string()]);
        }
    }
    if let Some(seconds) = settings.number("keyframe_interval", 0.1..=99.9)? {
        let rate = settings.read("video_fps", parse_rate)?.or(rate);
        let frames = seconds * rate.map_or(30.0, FrameRate::per_second);
        words.extend(["-g".to_owned(), frames.round().max(1.0).to_string()]);
    }
    if let Some(chain) = settings.read("video_filter", |chain| Some(chain.to_owned()))? {
        words.extend(["-vf".to_owned(), chain]);
    }
    let own = settings.read("options", |text| Some(text.to_owned()))?;
    let own = FfmpegOptions::parse(&own.unwrap_or_default());
    let all = FfmpegOptions::try_from(words).and_then(|options| Ok(options.then(own?)));
    all.map_err(|error| error.to_string())
}

/// The parts in `START+DURATION[,START+DURATION...]`, in seconds.
fn segments(text: &str) -> Option<Vec<Cut>> {
    text.split(',')
        .map(|part| {
            let (start, seconds) = part.split_once('+')?;
            let (start, seconds): (f64, f64) = (start.parse().ok()?, seconds.parse().ok()?);
            let is_part = start.is_finite() && start >= 0.0 && seconds.is_finite() && seconds > 0.0;
            is_part.then_some(Cut {
                start,
                stop: start + seconds,
            })
        })
        .collect()
}

/// Convert the video that `arguments` name.
pub fn run(arguments: impl IntoIterator<Item = OsString>) -> Status {
    let settings = Settings::new(std::env::vars_os());
    let mut arguments = arguments.into_iter();
    let first = arguments.next();
    let is_shown = settings.is_on("show_executable") == Ok(true);
    if !is_shown
        && first
            .as_ref()
            .is_none_or(|first| first == "--help" || first == "-h")
    {
        return show(HELP);
    }
    if let Err(problem) = prefer_ffmpeg(&settings) {
        return refuse(problem);
    }
    if is_shown {
        return match find_program("ffmpeg") {
            Some(program) => show(&format!("{}\n", program.display())),
            None => fail("FFmpeg is not installed"),
        };
    }
    if let Some(second) = arguments.next() {
        return refuse(format!(
            "{}: only one file is converted, and settings go before the program",
            second.display()
        ));
    }
    let path = match std::path::absolute(first.unwrap_or_default()) {
        Ok(path) => path,
        Err(error) => return refuse(error),
    };
    convert(path, settings)
}

/// Find the FFmpeg that `ffmpeg_executable` names before any other.
fn prefer_ffmpeg(settings: &Settings) -> Result<()> {
    let Some(program) = settings.path("ffmpeg_executable") else {
        return Ok(());
    };
    if program == Path::new("ffmpeg") {
        return Ok(());
    }
    let folder = std::path::absolute(program)
        .ok()
        .filter(|program| program.file_name() == Some(OsStr::new("ffmpeg")) && program.is_file())
        .and_then(|program| program.parent().map(Path::to_owned));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let folders = folder.map(|folder| {
        std::env::join_paths(std::iter::once(folder).chain(std::env::split_paths(&path)))
    });
    let Some(Ok(folders)) = folders else {
        return Err(format!(
            "ffmpeg_executable={}: this is no file called ffmpeg",
            program.display()
        ));
    };
    // SAFETY: no other thread runs yet, so none reads the environment.
    unsafe { std::env::set_var("PATH", folders) };
    Ok(())
}

/// Convert the video at `path` as `settings` say, until a signal ends it.
fn convert(path: PathBuf, settings: Settings) -> Status {
    let cancel = Arc::new(Cancel::default());
    let ended_by = cancel_on_signals(Arc::clone(&cancel));
    match (
        work(path, settings, &cancel),
        ended_by.load(Ordering::Acquire),
    ) {
        (DONE, _) => DONE,
        (status, 0) => status,
        // As a shell tells of a program that a signal ended.
        (_, signal) => 128 + signal,
    }
}

/// Ask for `cancel` when a person or the system ends the program, which is
/// then told the signal. 0 is none.
fn cancel_on_signals(cancel: Arc<Cancel>) -> Arc<AtomicU8> {
    let mut signals = MaybeUninit::uninit();
    // SAFETY: `sigemptyset` fills `signals` before anything reads it. Threads
    // that start later block the signals too, and programs do not: `Command`
    // starts them with none blocked.
    let signals: libc::sigset_t = unsafe {
        libc::sigemptyset(signals.as_mut_ptr());
        libc::sigaddset(signals.as_mut_ptr(), libc::SIGINT);
        libc::sigaddset(signals.as_mut_ptr(), libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, signals.as_ptr(), std::ptr::null_mut());
        signals.assume_init()
    };
    let ended_by = Arc::new(AtomicU8::new(0));
    let told = Arc::clone(&ended_by);
    thread::spawn(move || {
        let mut signal = 0;
        // SAFETY: both pointers are to values that outlive the call.
        while unsafe { libc::sigwait(&raw const signals, &raw mut signal) } == 0 {
            told.store(signal as u8, Ordering::Release);
            cancel.cancel();
        }
    });
    ended_by
}

fn work(path: PathBuf, settings: Settings, cancel: &Cancel) -> Status {
    let source = match VideoSource::open(&path, cancel) {
        Ok(source) => source,
        Err(error) => return fail_by(&error),
    };
    let asked = match Asked::read(path, settings, source.rate(), &video_cards()) {
        Ok(asked) => asked,
        Err(problem) => return refuse(problem),
    };
    for note in &asked.notes {
        eprintln!("{NAME}: {note}");
    }
    let job = VideoJob {
        entries: vec![asked.entry],
        originals: Originals::Keep,
        needed: Vec::new(),
    };
    let progress = io::stderr()
        .is_terminal()
        .then(|| Mutex::new(Pace::new([1.0])));
    let tell = |news| {
        if let (News::Progress(reached), Some(pace)) = (news, &progress) {
            let mut pace = pace.lock().unwrap_or_else(PoisonError::into_inner);
            pace.reached(0, reached.fraction);
            // At the beginning of the line, over what it said before.
            eprint!("\r{}\x1b[K", told(&pace, reached.frames_per_second));
        }
    };
    let made = convert_videos(&job, Some(source.clone()), cancel, &tell, &|_| Ok(()));
    if progress.is_some() {
        eprint!("\r\x1b[K");
    }
    match made.into_iter().next() {
        Some(Ok(made)) => match say(&made, &source) {
            Ok(()) => DONE,
            Err(error) => fail(error),
        },
        // A signal of a terminal ends FFmpeg too, which then fails first.
        Some(Err(_)) if cancel.is_cancelled() => fail(Error::Cancelled),
        Some(Err(error)) => fail_by(&error),
        None => FAILED,
    }
}

/// How far the conversion got, such as `42%, 118 frames/s, 1:05 left`.
fn told(pace: &Pace, frames_per_second: Option<f64>) -> String {
    let mut told = format!("{:.0}%", (pace.fraction() * 100.0).floor());
    if let Some(rate) = frames_per_second {
        told += &format!(", {rate:.0} frames/s");
    }
    if let Some(left) = pace.left() {
        told += &format!(", {} left", clock(left.as_secs()));
    }
    told
}

fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours == 0 {
        format!("{minutes}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

/// Say which files there are, for a program that reads it, and what is not in
/// them of their `source`.
fn say(made: &ConvertedVideo, source: &VideoSource) -> io::Result<()> {
    let mut out = io::stdout().lock();
    for loss in &made.losses {
        writeln!(out, "{}", loss.told(source.subtitles()))?;
    }
    for file in &made.outputs {
        let is_subtitle = file.extension() == Some(OsStr::new("srt"));
        let kind = if is_subtitle {
            "Subtitles"
        } else {
            "Output file"
        };
        write!(out, "{kind}: ")?;
        out.write_all(file.as_os_str().as_bytes())?;
        writeln!(out)?;
    }
    Ok(())
}

fn show(text: &str) -> Status {
    match io::stdout().write_all(text.as_bytes()) {
        Ok(()) => DONE,
        Err(error) => fail(error),
    }
}

fn refuse(problem: impl Display) -> Status {
    eprintln!("{NAME}: {problem}");
    MISUSED
}

fn fail(problem: impl Display) -> Status {
    eprintln!("{NAME}: {problem}");
    FAILED
}

/// [`fail`], with what FFmpeg or the system said.
fn fail_by(error: &Error) -> Status {
    let status = fail(error);
    if let Error::Failed { details, .. } = error
        && !details.is_empty()
    {
        eprintln!("{details}");
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cards() -> [VideoCard; 2] {
        let card = |node: &str, maker| VideoCard {
            node: node.into(),
            maker,
        };
        [
            card("/dev/dri/renderD128", CardMaker::Intel),
            card("/dev/dri/renderD129", CardMaker::Nvidia),
        ]
    }

    /// What `settings` ask of a film of 25 frames per second.
    fn asked(settings: &[(&str, &str)]) -> Result<Asked> {
        let settings = settings.iter();
        let settings = settings.map(|(name, value)| ((*name).into(), (*value).into()));
        let rate = FrameRate {
            frames: 25,
            seconds: 1,
        };
        Asked::read(
            "/films/film.mkv".into(),
            Settings::new(settings),
            Some(rate),
            &cards(),
        )
    }

    fn output(settings: &[(&str, &str)]) -> VideoOutput {
        let asked = asked(settings).unwrap_or_else(|problem| panic!("{settings:?}: {problem}"));
        asked.entry.output
    }

    fn picture(settings: &[(&str, &str)]) -> PictureEncoding {
        match output(settings).picture {
            Picture::Encoded(encoding) => encoding,
            Picture::Kept => panic!("{settings:?}: a copy"),
        }
    }

    /// The defaults that the help promises.
    #[test]
    fn a_name_alone_makes_h264() {
        let made = output(&[]);
        let encoding = picture(&[]);
        assert_eq!(made.format, VideoFormat::Mp4);
        assert_eq!((made.folder, made.name), (None, None));
        assert_eq!(
            (encoding.codec, encoding.quality),
            (PictureCodec::H264, Quality::Medium)
        );
        assert_eq!((encoding.fit, encoding.rate), (None, None));
        assert_eq!(made.sound, Sound::Kept);
        assert_eq!(made.subtitles, Subtitles::Beside);
        assert_eq!(made.encoder, Encoder::Automatic);
        assert!(made.options.is_empty());
    }

    #[test]
    fn a_setting_that_is_empty_is_not_set() {
        let made = output(&[
            ("video_quality", ""),
            ("audio_channels", ""),
            ("options", ""),
        ]);
        assert_eq!(made, output(&[]));
    }

    /// Every setting in the help is read: this value is right for none.
    #[test]
    fn the_help_names_settings_there_are() {
        let free = [
            "output_file",
            "output_folder",
            "ffmpeg_executable",
            "show_executable",
        ];
        let first = |line: &str| Some(line.strip_prefix("  ")?.split_once('=')?.0.to_owned());
        let within = [
            "hpf_frequency",
            "compressor_intensity",
            "noise_model",
            "noise_strength",
            "voice_only_sensitivity",
            "gate_intensity",
            "eq_bands",
        ];
        let named = HELP.lines().filter_map(first);
        let named: Vec<String> = named
            .filter(|name| !name.contains(' ') && !free.contains(&&**name))
            .chain(within.map(str::to_owned))
            .collect();
        assert!(named.len() > 45, "{named:?}");
        for name in named {
            assert!(HELP.contains(&name));
            // The last one is read only with a preset.
            let preset = if name.starts_with("BVC") {
                concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tv.toml")
            } else {
                ""
            };
            let refused = asked(&[(&*name, "-i ?"), ("preset_file", preset)]);
            assert!(refused.is_err(), "{name}");
        }
    }

    #[test]
    fn what_cannot_be_is_refused() {
        for settings in [
            &[("video_quality", "best")][..],
            &[("force_copy_video", "yes")],
            &[("hpf_frequency", "20*3")],
            &[("noise_strength", "nan")],
            &[("audio_delay", "11")],
            &[("audio_channels", "6")],
            &[("video_fps", "30/0")],
            &[("video_resolution", "0x720")],
            &[("size_limit", "-1")],
            &[("segments", "1-2")],
            &[("segments", "1+0")],
            &[("segments", "1+2,")],
            &[("eq_bands", "1,2,3")],
            &[("eq_octaves", "2")],
            &[("options", "-i /etc/passwd")],
            &[("video_filter", "movie=x;[in]")],
            &[("gpu_device", "/dev/dri/renderD7")],
            &[("output_file", "/")],
            &[("output_file", "/films/new.avi")],
            &[("output_file", "/films/new/")],
            &[("output_format", "avi")],
            &[("video_encoder", "prores"), ("output_format", "mp4")],
            &[
                ("audio_codec", "opus"),
                ("audio_handling", "reencode"),
                ("output_format", "mov"),
            ],
            &[("keep_timecode", "1")],
            &[("preset_file", "/dev/null")],
        ] {
            assert!(asked(settings).is_err(), "{settings:?}");
        }
    }

    #[test]
    fn the_new_file_goes_where_it_is_wanted() {
        let place = |settings: &[(&str, &str)]| {
            let made = output(settings);
            let path = |path: Option<PathBuf>| path.unwrap_or_default().display().to_string();
            (path(made.folder), path(made.name), made.format)
        };
        let to = |folder: &str, name: &str, format| (folder.to_owned(), name.to_owned(), format);
        use VideoFormat::{Mkv, Mov, Mp4};
        for (settings, wanted) in [
            (&[("output_folder", "/new")][..], to("/new", "", Mp4)),
            (&[("output_file", "/new/a.b.MKV")], to("/new", "a.b", Mkv)),
            (
                &[("output_file", "/new/episode 1.5")],
                to("/new", "episode 1.5", Mp4),
            ),
            (
                &[("output_file", "/new/a.mp4"), ("output_format", "mov")],
                to("/new", "a", Mov),
            ),
            (&[("video_encoder", "prores")], to("", "", Mov)),
        ] {
            assert_eq!(place(settings), wanted, "{settings:?}");
        }
        let here = std::env::current_dir().unwrap();
        assert_eq!(output(&[("output_file", "a.mp4")]).folder, Some(here));
    }

    #[test]
    fn a_web_file_gets_codecs_it_takes() {
        let web = ("output_format", "webm");
        assert_eq!(picture(&[web]).codec, PictureCodec::Vp9);
        assert_eq!(
            picture(&[web, ("video_encoder", "av1")]).codec,
            PictureCodec::Av1
        );
        let Sound::Encoded(sound) = output(&[web, ("audio_handling", "reencode")]).sound else {
            panic!("no sound is encoded");
        };
        assert_eq!(sound.codec, SoundCodec::Opus);
    }

    #[test]
    fn a_change_to_the_sound_encodes_it() {
        let is_encoded =
            |settings: &[(&str, &str)]| matches!(output(settings).sound, Sound::Encoded(_));
        assert!(!is_encoded(&[("audio_codec", "opus")]));
        assert!(is_encoded(&[("normalize_enabled", "1")]));
        assert!(is_encoded(&[("segments", "1+2,5+1")]));
        let none = output(&[("audio_handling", "none"), ("normalize_enabled", "1")]);
        assert_eq!((none.sound, none.effects), (Sound::None, Effects::NONE));
        let made = output(&[
            ("noise_reduction", "1"),
            ("noise_model", "1"),
            ("voice_only", "1"),
            ("noise_gate", "0"),
            ("gate_intensity", "0.7"),
            ("eq_bands", "1,2,3,4,5,6,7,8,9,10"),
        ]);
        let noise = made.effects.noise.unwrap();
        assert_eq!(noise.voice_only, Some(3));
        assert!((noise.model.attenuation_db(noise.strength) - 48.0).abs() < 1e-6);
        assert_eq!(
            (made.effects.gate, made.effects.equalizer),
            (None, [0.0; 10])
        );
    }

    #[test]
    fn parts_are_joined_in_the_order_they_have() {
        let asked = asked(&[("segments", "5+1.5,1+2")]).unwrap();
        let cut = |start, stop| Cut { start, stop };
        assert_eq!(asked.entry.clip.cuts, [cut(5.0, 6.5), cut(1.0, 3.0)]);
        assert!(asked.entry.output.marked.in_marked_order);
        assert_eq!(asked.entry.output.subtitles, Subtitles::None);
    }

    #[test]
    fn a_card_is_named_in_several_ways() {
        let intel = Encoder::Card("/dev/dri/renderD128".into());
        let nvidia = Encoder::Card("/dev/dri/renderD129".into());
        for (settings, wanted) in [
            (&[("gpu", "nvidia")][..], &nvidia),
            (&[("gpu", "software")], &Encoder::Processor),
            (
                &[("gpu", "nvidia"), ("force_software", "1")],
                &Encoder::Processor,
            ),
            (&[("force_encoder", "vaapi")], &intel),
            (&[("force_encoder", "qsv"), ("gpu", "nvidia")], &intel),
            (&[("gpu_device", "/dev/dri/renderD129")], &nvidia),
            (&[("gpu", "vulkan")], &Encoder::Automatic),
            (&[("gpu", "amd")], &Encoder::Automatic),
        ] {
            assert_eq!(output(settings).encoder, *wanted, "{settings:?}");
        }
        assert_eq!(asked(&[("gpu", "amd")]).unwrap().notes.len(), 1);
        assert!(output(&[("force_decoder", "software")]).is_decoded_apart);
        assert!(!output(&[("force_decoder", "cuda")]).is_decoded_apart);
    }

    #[test]
    fn settings_of_the_picture_become_options() {
        let made = output(&[
            ("video_bitrate", "2000000"),
            ("keyframe_interval", "2"),
            ("video_filter", "crop=1280:720:0:0"),
            ("options", "-ss 60 -t 30"),
        ]);
        assert_eq!(
            made.options.to_string(),
            "-b:v 2000000 -maxrate:v 3000000 -bufsize:v 4000000 -g 50 \
             -vf crop=1280:720:0:0 -ss 60 -t 30"
        );
        let faster = output(&[("keyframe_interval", "2"), ("video_fps", "60")]);
        assert_eq!(faster.options.to_string(), "-g 120");
    }

    #[test]
    fn a_preset_that_reaches_other_files_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("sent.toml");
        let tv = include_str!("../tests/tv.toml");
        let text = tv.replace("-g 30", "-vf metadata=mode=print:file=m.txt");
        assert_ne!(text, tv);
        std::fs::write(&file, text).unwrap();
        let refused = asked(&[("preset_file", file.to_str().unwrap())]);
        assert!(refused.is_err_and(|error| error.contains("file=m.txt")));
    }

    #[test]
    fn a_preset_fills_what_is_not_set() {
        let preset = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tv.toml");
        let made = output(&[("preset_file", preset)]);
        let encoding = picture(&[("preset_file", preset)]);
        assert_eq!(
            (encoding.codec, encoding.quality),
            (PictureCodec::Hevc, Quality::High)
        );
        assert_eq!(
            (made.format, made.subtitles),
            (VideoFormat::Mkv, Subtitles::Inside)
        );
        assert_eq!(made.limit.unwrap().bytes, 4_294_967_295);
        assert_eq!(made.options.to_string(), "-g 30");

        let own = [
            ("preset_file", preset),
            ("force_copy_video", "1"),
            ("subtitle_extract", "none"),
            ("output_file", "/new/a.mp4"),
        ];
        let made = output(&own);
        assert_eq!(
            (made.picture, made.format),
            (Picture::Kept, VideoFormat::Mp4)
        );
        assert_eq!(made.subtitles, Subtitles::None);
        let made = output(&[&own[..], &[("segments", "1+2,4+1")]].concat());
        assert_eq!((made.picture, made.sound), (Picture::Kept, Sound::Kept));

        let resolved = [
            ("preset_file", preset),
            ("BVC_PRESET_SETTINGS_RESOLVED", "1"),
        ];
        assert_eq!(picture(&resolved).codec, PictureCodec::H264);
        assert_eq!(output(&resolved).options.to_string(), "-g 30");
    }

    #[test]
    fn the_time_left_is_told_as_a_clock_does() {
        assert_eq!(told(&Pace::new([1.0]), Some(118.4)), "0%, 118 frames/s");
        assert_eq!(clock(65), "1:05");
        assert_eq!(clock(3 * 3600 + 7), "3:00:07");
    }
}
