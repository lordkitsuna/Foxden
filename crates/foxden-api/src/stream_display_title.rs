//! `MediaStream.DisplayTitle` and the localized labels it uses.
//!
//! Jellyfin names languages with .NET's neutral cultures (ICU, English);
//! here the names come from Jellyfin's own ISO 639-2 table, up to the
//! first `;` ("Dutch; Flemish" → "Dutch"), which gives the same English
//! names for the common languages.

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::localization;
use foxden_media::VideoRange;
use foxden_media::video_range;

/// The localized labels of a stream (`Localized*`), in the server's UI
/// culture; `None` where Jellyfin leaves them out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamLabels {
    pub default: Option<String>,
    pub external: Option<String>,
    pub undefined: Option<String>,
    pub forced: Option<String>,
    pub hearing_impaired: Option<String>,
}

impl StreamLabels {
    /// `MediaStreamRepository.Map`: audio and subtitle streams get the
    /// default and external labels, subtitles the rest too.
    #[must_use]
    pub fn for_stream(kind: MediaStreamType, ui_culture: &str) -> Self {
        let label = |phrase: &str| Some(localization::localized_string(phrase, ui_culture));
        match kind {
            MediaStreamType::Audio => Self {
                default: label("Default"),
                external: label("External"),
                ..Self::default()
            },
            MediaStreamType::Subtitle => Self {
                default: label("Default"),
                external: label("External"),
                undefined: label("Undefined"),
                forced: label("Forced"),
                hearing_impaired: label("HearingImpaired"),
            },
            _ => Self::default(),
        }
    }
}

/// `DisplayTitle`; `None` for streams that are not audio, video or
/// subtitles.
#[must_use]
pub fn display_title(stream: &MediaStream, labels: &StreamLabels) -> Option<String> {
    let label = |value: &Option<String>, fallback: &str| {
        value
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or(fallback)
            .to_owned()
    };
    let (attributes, separator) = match stream.kind {
        MediaStreamType::Audio => (audio_attributes(stream, labels, &label), " - "),
        MediaStreamType::Video => (video_attributes(stream), " "),
        MediaStreamType::Subtitle => (subtitle_attributes(stream, labels, &label), " - "),
        _ => return None,
    };
    Some(
        match stream.title.as_deref().filter(|title| !title.is_empty()) {
            Some(title) => {
                let mut result = title.to_owned();
                let lower = title.to_lowercase();
                for tag in attributes {
                    if !lower.contains(&tag.to_lowercase()) {
                        result.push_str(" - ");
                        result.push_str(&tag);
                    }
                }
                result
            }
            None => attributes.join(separator),
        },
    )
}

type Label<'a> = dyn Fn(&Option<String>, &str) -> String + 'a;

fn audio_attributes(stream: &MediaStream, labels: &StreamLabels, label: &Label<'_>) -> Vec<String> {
    let mut attributes = Vec::new();
    let special = ["mis", "mul", "und", "zxx"];
    if let Some(language) = stream.language.as_deref().filter(|language| {
        !language.is_empty()
            && !special
                .iter()
                .any(|code| language.eq_ignore_ascii_case(code))
    }) {
        attributes.push(language_name(language));
    }
    match (stream.profile.as_deref(), stream.codec.as_deref()) {
        (Some(profile), _) if !profile.is_empty() && !profile.eq_ignore_ascii_case("lc") => {
            attributes.push(profile.to_owned());
        }
        (_, Some(codec)) if !codec.is_empty() => attributes.push(friendly_audio_codec(codec)),
        _ => {}
    }
    match (
        stream.audio.channel_layout.as_deref(),
        stream.audio.channels,
    ) {
        (Some(layout), _) if !layout.is_empty() => attributes.push(first_to_upper(layout)),
        (_, Some(channels)) => attributes.push(format!("{channels} ch")),
        _ => {}
    }
    if stream.flags.is_default {
        attributes.push(label(&labels.default, "Default"));
    }
    if stream.is_external {
        attributes.push(label(&labels.external, "External"));
    }
    attributes
}

fn video_attributes(stream: &MediaStream) -> Vec<String> {
    let mut attributes = Vec::new();
    if let Some(resolution) = resolution_text(stream) {
        attributes.push(resolution.to_owned());
    }
    if let Some(codec) = stream.codec.as_deref().filter(|codec| !codec.is_empty()) {
        attributes.push(codec.to_uppercase());
    }
    if let Some(title) = dolby_vision_title(stream) {
        attributes.push(title);
    } else {
        let (range, _) = video_range::video_color_range(stream);
        if range != VideoRange::Unknown {
            attributes.push(range.as_str().to_owned());
        }
    }
    attributes
}

fn subtitle_attributes(
    stream: &MediaStream,
    labels: &StreamLabels,
    label: &Label<'_>,
) -> Vec<String> {
    let mut attributes = Vec::new();
    match stream
        .language
        .as_deref()
        .filter(|language| !language.is_empty())
    {
        Some(language) => attributes.push(language_name(language)),
        None => attributes.push(label(&labels.undefined, "Und")),
    }
    if stream.flags.is_hearing_impaired {
        attributes.push(label(&labels.hearing_impaired, "Hearing Impaired"));
    }
    if stream.flags.is_default {
        attributes.push(label(&labels.default, "Default"));
    }
    if stream.flags.is_forced {
        attributes.push(label(&labels.forced, "Forced"));
    }
    if let Some(codec) = stream.codec.as_deref().filter(|codec| !codec.is_empty()) {
        attributes.push(codec.to_uppercase());
    }
    if stream.is_external {
        attributes.push(label(&labels.external, "External"));
    }
    attributes
}

/// The language's English name, or the code: a regional code by its
/// region-specific or language entry, else by its ISO 639-2/T code.
fn language_name(language: &str) -> String {
    let cultures = localization::cultures();
    let found = if language.contains('-') {
        let base = language.split('-').next().unwrap_or(language);
        cultures
            .iter()
            .find(|culture| culture.two_letter_name.eq_ignore_ascii_case(language))
            .or_else(|| {
                cultures
                    .iter()
                    .find(|culture| culture.two_letter_name.eq_ignore_ascii_case(base))
            })
    } else {
        cultures.iter().find(|culture| {
            culture
                .three_letter_names
                .first()
                .is_some_and(|code| code.eq_ignore_ascii_case(language))
        })
    };
    let name = found.map(|culture| {
        culture
            .display_name
            .split(';')
            .next()
            .unwrap_or(&culture.display_name)
            .to_owned()
    });
    first_to_upper(&name.unwrap_or_else(|| language.to_owned()))
}

/// `StringHelper.FirstToUpper`: a lowercase first letter upper-cased.
fn first_to_upper(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => first.to_uppercase().chain(chars).collect(),
        _ => text.to_owned(),
    }
}

/// `AudioCodec.GetFriendlyName`.
fn friendly_audio_codec(codec: &str) -> String {
    match codec.to_ascii_lowercase().as_str() {
        "ac3" => "Dolby Digital".to_owned(),
        "eac3" => "Dolby Digital+".to_owned(),
        "dca" => "DTS".to_owned(),
        _ => codec.to_uppercase(),
    }
}

/// `GetResolutionText`.
fn resolution_text(stream: &MediaStream) -> Option<&'static str> {
    let (Some(width), Some(height)) = (stream.video.width, stream.video.height) else {
        return None;
    };
    let interlaced = stream.video.is_interlaced;
    let pick = |interlaced_text, progressive_text| {
        Some(if interlaced {
            interlaced_text
        } else {
            progressive_text
        })
    };
    match (width, height) {
        (..=256, ..=144) => pick("144i", "144p"),
        (..=426, ..=240) => pick("240i", "240p"),
        (..=640, ..=360) => pick("360i", "360p"),
        (..=682, ..=384) => pick("384i", "384p"),
        (..=720, ..=404) => pick("404i", "404p"),
        (..=854, ..=480) => pick("480i", "480p"),
        (..=960, ..=544) => pick("540i", "540p"),
        (..=1024, ..=576) => pick("576i", "576p"),
        (..=1280, ..=962) => pick("720i", "720p"),
        (..=2560, ..=1440) => pick("1080i", "1080p"),
        (..=4096, ..=3072) => Some("4K"),
        (..=8192, ..=6144) => Some("8K"),
        _ => None,
    }
}

/// `VideoDoViTitle`.
#[must_use]
pub fn dolby_vision_title(stream: &MediaStream) -> Option<String> {
    let dovi = stream.video.dolby_vision?;
    let known = matches!(dovi.profile, 4 | 5 | 7 | 8 | 9 | 10);
    if dovi.rpu_present != 1 || dovi.bl_present != 1 || !known {
        return None;
    }
    let compatibility = dovi.bl_signal_compatibility_id;
    let mut title = format!("Dolby Vision Profile {}", dovi.profile);
    if compatibility > 0 {
        title = format!("{title}.{compatibility}");
    }
    let suffix = match compatibility {
        1 | 6 => " (HDR10)",
        2 => " (SDR)",
        4 => " (HLG)",
        _ => "",
    };
    Some(format!("{title}{suffix}"))
}

#[cfg(test)]
mod tests {
    use foxden_core::DolbyVisionConfig;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::StreamLabels;

    fn stream(kind: MediaStreamType, codec: &str) -> MediaStream {
        let mut stream = MediaStream::new(0, kind);
        stream.codec = Some(codec.to_owned());
        stream
    }

    fn title(stream: &MediaStream) -> Option<String> {
        super::display_title(stream, &StreamLabels::for_stream(stream.kind, "en-US"))
    }

    #[test]
    fn audio() {
        let mut audio = stream(MediaStreamType::Audio, "eac3");
        audio.language = Some("deu".to_owned());
        audio.audio.channel_layout = Some("5.1".to_owned());
        audio.flags.is_default = true;
        assert_eq!(
            title(&audio).as_deref(),
            Some("German - Dolby Digital+ - 5.1 - Default")
        );
        audio.language = Some("und".to_owned());
        audio.profile = Some("Dolby Digital Plus + Dolby Atmos".to_owned());
        audio.audio.channel_layout = None;
        audio.audio.channels = Some(8);
        audio.flags.is_default = false;
        audio.is_external = true;
        assert_eq!(
            title(&audio).as_deref(),
            Some("Dolby Digital Plus + Dolby Atmos - 8 ch - External")
        );
        let mut aac = stream(MediaStreamType::Audio, "aac");
        aac.profile = Some("LC".to_owned());
        aac.language = Some("nld".to_owned());
        aac.title = Some("Commentary (AAC)".to_owned());
        assert_eq!(
            title(&aac).as_deref(),
            Some("Commentary (AAC) - Dutch"),
            "tags in the title are left out"
        );
        aac.language = Some("zh-hans".to_owned());
        aac.title = None;
        assert_eq!(title(&aac).as_deref(), Some("Chinese (Simplified) - AAC"));
        aac.language = Some("pt-XX".to_owned());
        assert_eq!(title(&aac).as_deref(), Some("Portuguese - AAC"));
        aac.language = Some("mul".to_owned());
        assert_eq!(
            title(&aac).as_deref(),
            Some("AAC"),
            "special codes are left out"
        );
        aac.language = Some("qqq".to_owned());
        assert_eq!(
            title(&aac).as_deref(),
            Some("Qqq - AAC"),
            "unknown codes as they are"
        );
    }

    #[test]
    fn video() {
        let mut video = stream(MediaStreamType::Video, "hevc");
        video.video.width = Some(3840);
        video.video.height = Some(2160);
        video.video.color_transfer = Some("smpte2084".to_owned());
        assert_eq!(title(&video).as_deref(), Some("4K HEVC HDR"));
        video.video.width = Some(1920);
        video.video.height = Some(1080);
        video.video.is_interlaced = true;
        video.video.color_transfer = None;
        video.title = Some("Main".to_owned());
        assert_eq!(title(&video).as_deref(), Some("Main - 1080i - HEVC - SDR"));
        video.video.dolby_vision = Some(DolbyVisionConfig {
            profile: 8,
            rpu_present: 1,
            bl_present: 1,
            bl_signal_compatibility_id: 1,
            ..DolbyVisionConfig::default()
        });
        video.title = None;
        video.video.is_interlaced = false;
        assert_eq!(
            title(&video).as_deref(),
            Some("1080p HEVC Dolby Vision Profile 8.1 (HDR10)")
        );
        assert!(title(&stream(MediaStreamType::Data, "bin")).is_none());
    }

    #[test]
    fn subtitles() {
        let mut subtitle = stream(MediaStreamType::Subtitle, "subrip");
        subtitle.flags.is_forced = true;
        subtitle.flags.is_hearing_impaired = true;
        subtitle.is_external = true;
        assert_eq!(
            title(&subtitle).as_deref(),
            Some("Undefined - Hearing Impaired - Forced - SUBRIP - External")
        );
        subtitle.language = Some("fra".to_owned());
        subtitle.flags = Default::default();
        subtitle.is_external = false;
        subtitle.flags.is_default = true;
        assert_eq!(
            title(&subtitle).as_deref(),
            Some("French - Default - SUBRIP")
        );
        let unlabelled = super::display_title(&subtitle, &StreamLabels::default());
        assert_eq!(
            unlabelled.as_deref(),
            Some("French - Default - SUBRIP"),
            "built-in fallbacks"
        );
        let german = StreamLabels::for_stream(MediaStreamType::Subtitle, "de");
        assert_eq!(german.forced.as_deref(), Some("Erzwungen"));
        assert_eq!(
            StreamLabels::for_stream(MediaStreamType::Video, "de"),
            StreamLabels::default()
        );
        let audio = StreamLabels::for_stream(MediaStreamType::Audio, "en-US");
        assert!(audio.default.is_some() && audio.forced.is_none());
    }

    #[test]
    fn dolby_vision_titles() {
        let mut video = stream(MediaStreamType::Video, "hevc");
        let mut config = DolbyVisionConfig {
            profile: 5,
            rpu_present: 1,
            bl_present: 1,
            ..DolbyVisionConfig::default()
        };
        video.video.dolby_vision = Some(config);
        assert_eq!(
            super::dolby_vision_title(&video).as_deref(),
            Some("Dolby Vision Profile 5")
        );
        for (id, expected) in [
            (2, "Dolby Vision Profile 5.2 (SDR)"),
            (4, "Dolby Vision Profile 5.4 (HLG)"),
            (6, "Dolby Vision Profile 5.6 (HDR10)"),
            (3, "Dolby Vision Profile 5.3"),
        ] {
            config.bl_signal_compatibility_id = id;
            video.video.dolby_vision = Some(config);
            assert_eq!(super::dolby_vision_title(&video).as_deref(), Some(expected));
        }
        config.profile = 6;
        video.video.dolby_vision = Some(config);
        assert_eq!(super::dolby_vision_title(&video), None, "unknown profile");
        config.profile = 8;
        config.bl_present = 0;
        video.video.dolby_vision = Some(config);
        assert_eq!(super::dolby_vision_title(&video), None);
    }
}
