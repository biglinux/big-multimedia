//! How the picture is encoded.

use big_gtk_kit::notice::{self, Kind};
use big_media_convert::{Encoder, FrameRate, PictureCodec, VideoCard};
use big_media_data::i18n::i18n;
use gtk::prelude::*;

use crate::choices::{CODECS, Choices, FORMATS, QUALITIES, RATES, SPEEDS, parse_rate, parse_size};
use crate::controls::{Bound, Controls, Typed, column, explained};
use crate::names;

/// Sizes offered, by the longer and shorter side of the largest picture. A
/// picture that stands gets them standing.
const SIZES: [((u32, u32), &str); 5] = [
    ((3840, 2160), "4K UHD (3840×2160)"),
    ((2560, 1440), "2K QHD (2560×1440)"),
    ((1920, 1080), "Full HD (1920×1080)"),
    ((1280, 720), "HD (1280×720)"),
    ((854, 480), "SD (854×480)"),
];

pub fn fill(content: &gtk::Box, controls: &mut Controls, cards: &[(VideoCard, String)]) {
    let is_encoded: fn(&Choices) -> bool = |choices| choices.codec.is_some();
    let copies = notice::build(
        Kind::Accent,
        &i18n("Fast Copy keeps the picture as it is"),
        Some(&i18n(
            "Only the output format applies. Choose a video codec to change the rest.",
        )),
        None,
    );
    controls.follow(&copies, move |copies, choices| {
        copies.set_visible(!is_encoded(choices));
    });
    content.append(&copies);

    let title = i18n("Output Format");
    let format = controls.choice(
        Bound {
            name: title.clone(),
            get: |choices| choices.format,
            set: Choices::set_format,
        },
        FORMATS
            .iter()
            .map(|format| (*format, names::format(*format).to_owned()))
            .collect(),
    );
    content.append(&explained(
        "output_format",
        &title,
        &i18n(
            "The container that holds audio and video. MP4 is the most compatible. MKV supports all codecs.",
        ),
        &format,
    ));

    let title = i18n("Video Codec");
    let mut codecs = vec![(None, i18n("Copy — No re-encoding"))];
    codecs.extend(
        CODECS
            .iter()
            .map(|(codec, _)| (Some(*codec), offered(*codec))),
    );
    let codec = controls.choice(
        Bound {
            name: title.clone(),
            get: |choices| choices.codec,
            set: Choices::set_codec,
        },
        codecs,
    );
    content.append(&explained(
        "codec_h264",
        &title,
        &i18n(
            "Choose the compression format. H.264 is the most compatible. H.265 and AV1 produce smaller files but need more processing power.",
        ),
        &codec,
    ));

    let title = i18n("Switch 4K H.264 Output to H.265 Automatically");
    let large = controls.switch(Bound {
        name: title.clone(),
        get: |choices| choices.is_large_in_hevc,
        set: |choices, is_on| choices.is_large_in_hevc = is_on,
    });
    let card = explained(
        "codec_h264",
        &title,
        &i18n(
            "Televisions do not play 4K video in H.264. When enabled, H.264 videos wider than 1920 px are converted to H.265 instead.",
        ),
        &large,
    );
    controls.enable(&card, |choices| choices.codec == Some(PictureCodec::H264));
    content.append(&card);

    let title = i18n("Image Quality");
    let quality = controls.choice(
        Bound {
            name: title.clone(),
            get: |choices| choices.quality,
            set: Choices::set_quality,
        },
        QUALITIES
            .iter()
            .map(|(quality, _)| (*quality, names::quality(*quality)))
            .collect(),
    );
    let card = explained(
        "image_quality",
        &title,
        &i18n(
            "Higher quality keeps more detail but creates larger files. 'Good' is a balanced choice for most videos.",
        ),
        &quality,
    );
    controls.enable(&card, is_encoded);
    content.append(&card);

    let card = size(controls);
    controls.enable(&card, is_encoded);
    content.append(&card);

    let title = i18n("Frame Rate");
    let mut rates = vec![(None, i18n("Original (no change)"))];
    rates.extend(RATES.iter().map(|&frames| {
        let rate = FrameRate { frames, seconds: 1 };
        let name = match frames {
            24 => i18n("24 fps (cinema)"),
            _ => names::rate(rate),
        };
        (Some(rate), name)
    }));
    let (list, field) = controls.choice_or_typed(
        Bound {
            name: title.clone(),
            get: |choices| choices.rate,
            set: |choices, rate| choices.rate = rate,
        },
        rates,
        Typed {
            example: "23.976",
            parse: |text| parse_rate(text).map(Some),
            write: |rate| rate.map_or_else(String::new, names::rate_number),
        },
    );
    let card = explained(
        "frame_rate",
        &title,
        &i18n(
            "Fewer frames per second make a smaller file. More frames are blended from their neighbors: smoother, with a faint trail on fast movement.",
        ),
        &column(&[list.upcast_ref(), field.upcast_ref()]),
    );
    controls.enable(&card, is_encoded);
    content.append(&card);

    let title = i18n("Conversion Speed");
    let speed = controls.choice(
        Bound {
            name: title.clone(),
            get: |choices| choices.speed,
            set: |choices, speed| choices.speed = speed,
        },
        SPEEDS
            .iter()
            .map(|(speed, _)| (*speed, names::speed(*speed)))
            .collect(),
    );
    let card = explained(
        "preset_speed",
        &title,
        &i18n(
            "Slower conversion produces smaller files. Faster presets create larger files but finish sooner.",
        ),
        &speed,
    );
    // ProRes has one speed.
    controls.enable(&card, |choices| {
        !matches!(choices.codec, None | Some(PictureCodec::ProRes))
    });
    content.append(&card);

    fill_encoder(content, controls, cards);
}

/// What encodes the picture, and what decodes it.
fn fill_encoder(content: &gtk::Box, controls: &mut Controls, cards: &[(VideoCard, String)]) {
    let title = i18n("GPU Acceleration");
    let mut encoders = vec![(Encoder::Automatic, i18n("Automatic"))];
    encoders.extend(
        (cards.iter()).map(|(card, name)| (Encoder::Card(card.node.clone()), name.clone())),
    );
    encoders.push((Encoder::Processor, i18n("Off, use the processor")));
    let encoder = controls.choice(
        Bound {
            name: title.clone(),
            get: |choices| choices.encoder.clone(),
            set: |choices, encoder| choices.encoder = encoder,
        },
        encoders,
    );
    let card = explained(
        "gpu_accel",
        &title,
        &i18n(
            "Use your graphics card to speed up encoding. 'Automatic' picks the best option. Turn it off if you have problems.",
        ),
        &encoder,
    );
    controls.enable(&card, |choices| choices.codec.is_some());
    content.append(&card);

    let title = i18n("Decode Using Software");
    let decoder = controls.switch(Bound {
        name: title.clone(),
        get: |choices| choices.is_decoded_apart,
        set: |choices, is_on| choices.is_decoded_apart = is_on,
    });
    let card = explained(
        "sw_decode",
        &title,
        &i18n(
            "Decode on CPU and only encode on GPU. Enable this if GPU decoding causes errors or artifacts.",
        ),
        &decoder,
    );
    controls.enable(&card, |choices| {
        choices.codec.is_some() && choices.encoder != Encoder::Processor
    });
    content.append(&card);
}

fn size(controls: &mut Controls) -> gtk::Box {
    let title = i18n("Output Resolution");
    let mut sizes = vec![(None, i18n("Original (no change)"))];
    sizes.extend(SIZES.map(|(size, name)| (Some(size), name.to_owned())));
    let (list, field) = controls.choice_or_typed(
        Bound {
            name: title.clone(),
            get: |choices| choices.size.map(lying),
            set: |choices, size| choices.size = size,
        },
        sizes,
        Typed {
            example: "1280x720",
            parse: |text| parse_size(text).map(lying).map(Some),
            write: |size| {
                size.map_or_else(String::new, |(width, height)| format!("{width}x{height}"))
            },
        },
    );
    explained(
        "resolution",
        &title,
        &i18n(
            "Reducing the resolution creates smaller files. A smaller video keeps its size, and a vertical one stays vertical.",
        ),
        &column(&[list.upcast_ref(), field.upcast_ref()]),
    )
}

fn lying((width, height): (u32, u32)) -> (u32, u32) {
    (width.max(height), width.min(height))
}

/// What `codec` is called and good for.
fn offered(codec: PictureCodec) -> String {
    match codec {
        PictureCodec::H264 => i18n("H.264 — Universal (recommended)"),
        PictureCodec::Hevc => i18n("H.265 — More efficient"),
        PictureCodec::Av1 => i18n("AV1 — Best compression"),
        PictureCodec::Vp9 => i18n("VP9 — Used by YouTube"),
        PictureCodec::ProRes => i18n("ProRes — Professional editing"),
    }
}
