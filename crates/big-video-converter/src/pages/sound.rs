//! How the sound is encoded.

use adw::prelude::*;
use big_media_convert::names::SOUND_CODECS;
use big_media_convert::{Channels, SoundCodec, VideoFormat};
use big_media_data::i18n::i18n;

use crate::choices::SOUND_BITRATES;
use crate::controls::{Bound, Controls, Typed};

pub fn fill(content: &gtk::Box, controls: &mut Controls, format: VideoFormat) {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Audio Conversion"))
        .build();
    let row = |title: &str, controls: &[&gtk::Widget]| {
        let row = adw::ActionRow::builder().title(title).build();
        for control in controls {
            control.set_valign(gtk::Align::Center);
            row.add_suffix(*control);
        }
        group.add(&row);
    };

    let title = i18n("Audio Codec");
    let codecs = SOUND_CODECS.iter().map(|(codec, _)| *codec);
    let codec = controls.choice(
        Bound {
            name: title.clone(),
            get: |choices| choices.sound_codec,
            set: |choices, codec| choices.sound_codec = codec,
        },
        codecs
            .filter(|codec| format.takes_sound(*codec))
            .map(|codec| (codec, offered(codec)))
            .collect(),
    );
    row(&title, &[codec.upcast_ref()]);

    let title = i18n("Audio Bitrate");
    let mut bitrates = vec![(None, i18n("Default"))];
    bitrates.extend(SOUND_BITRATES.map(|bitrate| (Some(bitrate), format!("{bitrate} kbit/s"))));
    let (list, field) = controls.choice_or_typed(
        Bound {
            name: title.clone(),
            get: |choices| choices.sound_bitrate,
            set: |choices, bitrate| choices.sound_bitrate = bitrate,
        },
        bitrates,
        Typed {
            example: "160".to_owned(),
            parse: |text| {
                let bitrate = text.trim().trim_end_matches('k').parse().ok();
                bitrate
                    .filter(|bitrate| (8..=1536).contains(bitrate))
                    .map(Some)
            },
            write: |bitrate| bitrate.map_or_else(String::new, |bitrate| bitrate.to_string()),
        },
    );
    field.set_max_width_chars(6);
    field.set_width_chars(6);
    row(&title, &[field.upcast_ref(), list.upcast_ref()]);

    let title = i18n("Audio Channels");
    let channels = controls.choice(
        Bound {
            name: title.clone(),
            get: |choices| choices.channels,
            set: |choices, channels| choices.channels = channels,
        },
        vec![
            (None, i18n("Original")),
            (Some(Channels::Mono), i18n("Mono")),
            (Some(Channels::Stereo), i18n("Stereo")),
        ],
    );
    row(&title, &[channels.upcast_ref()]);
    content.append(&group);
}

/// What `codec` is called and good for.
fn offered(codec: SoundCodec) -> String {
    match codec {
        SoundCodec::Aac => i18n("AAC (recommended)"),
        SoundCodec::Opus => i18n("Opus (best quality)"),
        SoundCodec::Ac3 => i18n("AC3 (Dolby Digital)"),
    }
}
