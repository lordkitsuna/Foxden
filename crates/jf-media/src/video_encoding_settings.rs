//! `VideoEncodingSettings`: the `EncodingOptions` software video
//! encoding reads, with its deinterlace and tone mapping parts.

use crate::encoder_preset::EncoderPreset;

/// `DeinterlaceMethod` (software filters).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DeinterlaceMethod {
    #[default]
    Yadif,
    Bwdif,
}

/// The `Tonemapping*` encoding options software tone mapping reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToneMapping {
    /// `TonemappingAlgorithm` as `tonemapx` names it.
    pub algorithm: &'static str,
    pub desat: f64,
    pub peak: f64,
    /// Left out when 0.
    pub param: f64,
    /// `TonemappingRange` `tv` or `pc`; `None` for `auto`.
    pub range: Option<&'static str>,
}

impl Default for ToneMapping {
    /// Jellyfin's defaults.
    fn default() -> Self {
        Self {
            algorithm: "bt2390",
            desat: 0.0,
            peak: 100.0,
            param: 0.0,
            range: None,
        }
    }
}

/// The `EncodingOptions` the video arguments read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoEncodingSettings {
    /// `EncoderPreset`; `None` takes the caller's default.
    pub encoder_preset: Option<EncoderPreset>,
    pub h264_crf: i32,
    pub h265_crf: i32,
    pub deinterlace_method: DeinterlaceMethod,
    pub deinterlace_double_rate: bool,
    /// x264 reference frames for every preset (`ref=`), so that a preset
    /// change during playback keeps the stream's parameter sets (ADR
    /// 0025); `None`: the preset's own.
    pub x264_reference_frames: Option<u32>,
    pub tone_mapping: ToneMapping,
}

impl Default for VideoEncodingSettings {
    /// Jellyfin's defaults.
    fn default() -> Self {
        Self {
            encoder_preset: None,
            h264_crf: 23,
            h265_crf: 28,
            deinterlace_method: DeinterlaceMethod::Yadif,
            deinterlace_double_rate: false,
            x264_reference_frames: None,
            tone_mapping: ToneMapping::default(),
        }
    }
}
