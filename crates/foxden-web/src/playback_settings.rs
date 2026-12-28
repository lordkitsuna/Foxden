//! The playback settings' fields (jellyfin-web's Playback pages): resume
//! (`/System/Configuration`), streaming (its remote bit rate limit),
//! transcoding (the `encoding` named configuration: the keys our encoders
//! read, and the fallback fonts the web player's ASS renderer reads;
//! hardware acceleration and its tone mapping switch are left out, as
//! the GPU pipeline finds its device itself) and trickplay
//! (`TrickplayOptions`, the keys our generator reads), shown by
//! `server_settings_page`.

use crate::config_form::Choice;
use crate::config_form::ConfigField;
use crate::config_form::ConfigSection;
use crate::config_form::FieldKind;
use crate::translations::Translations;

/// jellyfin-web's resume settings.
pub fn resume_sections() -> Vec<ConfigSection> {
    let number = |key: &'static str, label: &'static str, help: &'static str| {
        ConfigField::new(key, label, FieldKind::Number).with_help(help)
    };
    vec![ConfigSection {
        title: "ButtonResume",
        fields: vec![
            number(
                "MinResumePct",
                "LabelMinResumePercentage",
                "LabelMinResumePercentageHelp",
            ),
            number(
                "MaxResumePct",
                "LabelMaxResumePercentage",
                "LabelMaxResumePercentageHelp",
            ),
            number(
                "MinAudiobookResume",
                "LabelMinAudiobookResume",
                "LabelMinAudiobookResumeHelp",
            ),
            number(
                "MaxAudiobookResume",
                "LabelMaxAudiobookResume",
                "LabelMaxAudiobookResumeHelp",
            ),
            number(
                "MinResumeDurationSeconds",
                "LabelMinResumeDuration",
                "LabelMinResumeDurationHelp",
            ),
        ],
    }]
}

/// jellyfin-web's streaming settings.
pub fn streaming_sections() -> Vec<ConfigSection> {
    vec![ConfigSection {
        title: "TabStreaming",
        fields: vec![
            ConfigField::new(
                "RemoteClientBitrateLimit",
                "LabelRemoteClientBitrateLimit",
                FieldKind::Megabits,
            )
            .with_help("LabelRemoteClientBitrateLimitHelp"),
        ],
    }]
}

/// Choices labelled by their values.
fn plain_choices(values: &[&str]) -> Vec<Choice> {
    values
        .iter()
        .map(|value| Choice {
            value: (*value).to_owned(),
            label: (*value).to_owned(),
        })
        .collect()
}

/// The transcoding settings our encoders read.
pub fn transcoding_sections(text: Translations) -> Vec<ConfigSection> {
    vec![
        ConfigSection {
            title: "Transcoding",
            fields: transcoding_fields(text),
        },
        ConfigSection {
            title: "LabelEncodingFormatOptions",
            fields: vec![
                ConfigField::new("AllowHevcEncoding", "AllowHevcEncoding", FieldKind::Flag)
                    .with_help("EncodingFormatHelp"),
                ConfigField::new("AllowAv1Encoding", "AllowAv1Encoding", FieldKind::Flag),
            ],
        },
        audio_section(),
        throttling_section(),
    ]
}

/// The encoder's settings, tone mapping's (as jellyfin-web lists them
/// with the others) and the fallback fonts (which the web player's ASS
/// renderer reads, as jellyfin-web's does).
fn transcoding_fields(text: Translations) -> Vec<ConfigField> {
    let mut fields = vec![
        ConfigField::new(
            "EncodingThreadCount",
            "LabelTranscodingThreadCount",
            FieldKind::Number,
        )
        .with_help("LabelTranscodingThreadCountHelp"),
        ConfigField::new(
            "EncoderPreset",
            "LabelEncoderPreset",
            FieldKind::Choice(preset_choices(text)),
        )
        .with_help("EncoderPresetHelp"),
        ConfigField::new("H264Crf", "LabelH264Crf", FieldKind::Number),
        ConfigField::new("H265Crf", "LabelH265Crf", FieldKind::Number),
        ConfigField::new(
            "DeinterlaceMethod",
            "LabelDeinterlaceMethod",
            FieldKind::Choice(plain_choices(&["yadif", "bwdif"])),
        )
        .with_help("DeinterlaceMethodHelp"),
        ConfigField::new(
            "DeinterlaceDoubleRate",
            "UseDoubleRateDeinterlacing",
            FieldKind::Flag,
        )
        .with_help("UseDoubleRateDeinterlacingHelp"),
        ConfigField::new(
            "MaxMuxingQueueSize",
            "LabelMaxMuxingQueueSize",
            FieldKind::Number,
        )
        .with_help("LabelMaxMuxingQueueSizeHelp"),
    ];
    fields.extend(tone_mapping_fields());
    fields.extend([
        ConfigField::new("EnableFallbackFont", "EnableFallbackFont", FieldKind::Flag)
            .with_help("EnableFallbackFontHelp"),
        ConfigField::new("FallbackFontPath", "LabelFallbackFontPath", FieldKind::Text)
            .with_help("LabelFallbackFontPathHelp"),
    ]);
    fields
}

/// The encoder presets, "Auto" first.
fn preset_choices(text: Translations) -> Vec<Choice> {
    let mut presets = plain_choices(&[
        "auto",
        "veryslow",
        "slower",
        "slow",
        "medium",
        "fast",
        "faster",
        "veryfast",
        "superfast",
        "ultrafast",
    ]);
    if let Some(auto) = presets.first_mut() {
        text.get("Auto").clone_into(&mut auto.label);
    }
    presets
}

/// The audio encoding settings.
fn audio_section() -> ConfigSection {
    ConfigSection {
        title: "HeaderAudioSettings",
        fields: vec![
            ConfigField::new("EnableAudioVbr", "LabelEnableAudioVbr", FieldKind::Flag)
                .with_help("LabelEnableAudioVbrHelp"),
            ConfigField::new(
                "DownMixAudioBoost",
                "LabelDownMixAudioScale",
                FieldKind::Decimal,
            )
            .with_help("LabelDownMixAudioScaleHelp"),
            ConfigField::new(
                "DownMixStereoAlgorithm",
                "LabelStereoDownmixAlgorithm",
                FieldKind::Choice(plain_choices(&[
                    "None",
                    "Dave750",
                    "NightmodeDialogue",
                    "Rfc7845",
                    "Ac4",
                ])),
            )
            .with_help("StereoDownmixAlgorithmHelp"),
        ],
    }
}

/// The tone mapping settings, which HDR sources are tone mapped with
/// (in software and by the GPU pipeline). `EnableTonemapping` is left
/// out: it switches Jellyfin's hardware tone mapping, which jellyfin-web
/// shows only with a hardware acceleration chosen, and no encoder of
/// ours reads it (docs/pitfalls.md).
fn tone_mapping_fields() -> Vec<ConfigField> {
    vec![
        ConfigField::new(
            "TonemappingAlgorithm",
            "LabelTonemappingAlgorithm",
            FieldKind::Choice(plain_choices(&[
                "none", "clip", "linear", "gamma", "reinhard", "hable", "mobius", "bt2390",
            ])),
        )
        .with_help("TonemappingAlgorithmHelp"),
        ConfigField::new(
            "TonemappingRange",
            "LabelTonemappingRange",
            FieldKind::Choice(plain_choices(&["auto", "tv", "pc"])),
        )
        .with_help("TonemappingRangeHelp"),
        ConfigField::new(
            "TonemappingDesat",
            "LabelTonemappingDesat",
            FieldKind::Decimal,
        )
        .with_help("LabelTonemappingDesatHelp"),
        ConfigField::new(
            "TonemappingPeak",
            "LabelTonemappingPeak",
            FieldKind::Decimal,
        )
        .with_help("LabelTonemappingPeakHelp"),
        ConfigField::new(
            "TonemappingParam",
            "LabelTonemappingParam",
            FieldKind::Decimal,
        )
        .with_help("LabelTonemappingParamHelp"),
    ]
}

/// Throttling and segment deletion.
fn throttling_section() -> ConfigSection {
    ConfigSection {
        title: "AllowFfmpegThrottling",
        fields: vec![
            ConfigField::new("EnableThrottling", "AllowFfmpegThrottling", FieldKind::Flag)
                .with_help("AllowFfmpegThrottlingHelp"),
            ConfigField::new(
                "ThrottleDelaySeconds",
                "LabelThrottleDelaySeconds",
                FieldKind::Number,
            )
            .with_help("LabelThrottleDelaySecondsHelp"),
            ConfigField::new(
                "EnableSegmentDeletion",
                "AllowSegmentDeletion",
                FieldKind::Flag,
            )
            .with_help("AllowSegmentDeletionHelp"),
            ConfigField::new(
                "SegmentKeepSeconds",
                "LabelSegmentKeepSeconds",
                FieldKind::Number,
            )
            .with_help("LabelSegmentKeepSecondsHelp"),
        ],
    }
}

/// jellyfin-web's trickplay settings that our generator reads: the
/// widths, the interval, the tiles and the JPEG quality. Its hardware
/// acceleration, key-frame-only extraction, scan behaviour, priority,
/// threads and qscale are left out (our generator decodes natively).
pub fn trickplay_sections() -> Vec<ConfigSection> {
    let number = |key: &'static str, label: &'static str, help: &'static str| {
        ConfigField::new(key, label, FieldKind::Number).with_help(help)
    };
    vec![ConfigSection {
        title: "Trickplay",
        fields: vec![
            ConfigField::new(
                "WidthResolutions",
                "LabelWidthResolutions",
                FieldKind::NumberList,
            )
            .with_help("LabelWidthResolutionsHelp"),
            number("Interval", "LabelImageInterval", "LabelImageIntervalHelp"),
            number("TileWidth", "LabelTileWidth", "LabelTileWidthHelp"),
            number("TileHeight", "LabelTileHeight", "LabelTileHeightHelp"),
            number("JpegQuality", "LabelJpegQuality", "LabelJpegQualityHelp"),
        ],
    }]
}
