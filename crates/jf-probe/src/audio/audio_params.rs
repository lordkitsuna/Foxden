//! `AudioParams`: the codec-level audio fields ffprobe prints, as the
//! decoder sets them when `avformat_find_stream_info` opens it (and decodes
//! the first frame, for decoders that learn the channel layout from it).

use crate::StreamInfo;
use crate::audio::channel_layout;
use crate::audio::channel_layout::ChannelLayout;
use crate::mpeg_audio_header::MpegAudioHeader;

/// The fields a codec's headers decide; `None` leaves the container's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioParams {
    pub profile: Option<String>,
    pub channel_layout: Option<ChannelLayout>,
    /// The decoder's `bits_per_raw_sample` (FLAC, ALAC, wide PCM).
    pub bits_per_raw_sample: Option<u32>,
    /// A bit rate the decoder sets from the frame header.
    pub bit_rate: Option<u64>,
    /// The decoder's sample rate, where it differs from the container's.
    pub sample_rate: Option<u32>,
}

impl AudioParams {
    /// Writes the fields into `stream`, with `bits_per_sample` from its
    /// codec (`av_get_bits_per_sample`, printed for every audio stream).
    pub fn apply(&self, stream: &mut StreamInfo) {
        if let Some(rate) = self.sample_rate.filter(|rate| *rate > 0) {
            stream.sample_rate = Some(rate.to_string());
        }
        let bits = bits_per_sample(stream.codec_name.as_deref().unwrap_or_default());
        stream.bits_per_sample = Some(bits);
        // `avcodec_open2` (`get_bit_rate`): fixed-width codecs without a
        // bit rate get sample rate × channels × bits.
        if stream.bit_rate.is_none() && bits > 0 {
            let rate = stream
                .sample_rate
                .as_deref()
                .and_then(|rate| rate.parse::<u64>().ok())
                .unwrap_or(0);
            let bit_rate = rate * u64::from(stream.channels.unwrap_or(0)) * u64::from(bits);
            stream.bit_rate = (bit_rate > 0).then(|| bit_rate.to_string());
        }
        if let Some(profile) = &self.profile {
            stream.profile = Some(profile.clone());
        }
        if let Some(layout) = self.channel_layout {
            if let Some(channels) = layout.channels() {
                stream.channels = Some(channels);
            }
            stream.channel_layout = layout.describe();
        }
        if let Some(bits) = self.bits_per_raw_sample.filter(|bits| *bits > 0) {
            stream.bits_per_raw_sample = Some(bits.to_string());
        }
        if let Some(bit_rate) = self.bit_rate.filter(|rate| *rate > 0) {
            stream.bit_rate = Some(bit_rate.to_string());
        }
    }

    /// PCM: the container's layout; wide integer formats decode to 32-bit
    /// samples, for which the decoder reports the width.
    #[must_use]
    pub fn pcm(codec_name: &str, container_layout: ChannelLayout) -> Self {
        let wide = matches!(
            codec_name,
            "pcm_s24le"
                | "pcm_s24be"
                | "pcm_u24le"
                | "pcm_u24be"
                | "pcm_s24le_planar"
                | "pcm_s32le"
                | "pcm_s32be"
                | "pcm_u32le"
                | "pcm_u32be"
                | "pcm_s32le_planar"
        );
        Self {
            channel_layout: Some(container_layout),
            bits_per_raw_sample: wide.then(|| bits_per_sample(codec_name)),
            ..Self::default()
        }
    }

    /// MPEG audio layers 1–3: mono or stereo by the frame's mode, and the
    /// first frame's bit rate.
    #[must_use]
    pub fn mpeg_audio(channels: u32, first_frame: &[u8]) -> Self {
        let mask = if channels == 1 {
            channel_layout::MONO
        } else {
            channel_layout::STEREO
        };
        Self {
            channel_layout: Some(ChannelLayout::Native(mask)),
            bit_rate: first_frame
                .get(..4)
                .and_then(|bytes| {
                    MpegAudioHeader::decode(u32::from_be_bytes([
                        bytes[0], bytes[1], bytes[2], bytes[3],
                    ]))
                })
                .map(|header| u64::from(header.bit_rate)),
            ..Self::default()
        }
    }
}

impl AudioParams {
    /// FLAC: the stream info's depth; a container layout with the same
    /// channel count stays, otherwise the decoder's table
    /// (`ff_flac_set_channel_layout`).
    #[must_use]
    pub fn flac(channels: u32, bits: u32, container_layout: ChannelLayout) -> Self {
        const LAYOUTS: [u64; 8] = [
            channel_layout::MONO,
            channel_layout::STEREO,
            channel_layout::SURROUND,
            channel_layout::QUAD,
            channel_layout::FIVE_POINT_ZERO,
            channel_layout::FIVE_POINT_ONE,
            channel_layout::SIX_POINT_ONE,
            channel_layout::SEVEN_POINT_ONE,
        ];
        let layout = if container_layout.channels() == Some(channels) {
            container_layout
        } else {
            ChannelLayout::by_count(&LAYOUTS, channels)
        };
        Self {
            channel_layout: Some(layout),
            bits_per_raw_sample: Some(bits),
            ..Self::default()
        }
    }

    /// ALAC: an `ALACSpecificConfig` (24 bytes): depth and channels.
    #[must_use]
    pub fn alac(config: &[u8]) -> Option<Self> {
        const LAYOUTS: [u64; 8] = [
            channel_layout::MONO,
            channel_layout::STEREO,
            channel_layout::SURROUND,
            channel_layout::FOUR_POINT_ZERO,
            channel_layout::FIVE_POINT_ZERO_BACK,
            channel_layout::FIVE_POINT_ONE_BACK,
            channel_layout::SIX_POINT_ONE_BACK,
            channel_layout::SEVEN_POINT_ONE_WIDE_BACK,
        ];
        let (&depth, &channels) = (config.get(5)?, config.get(9)?);
        Some(Self {
            channel_layout: Some(ChannelLayout::by_count(&LAYOUTS, u32::from(channels))),
            bits_per_raw_sample: Some(u32::from(depth)),
            ..Self::default()
        })
    }

    /// Opus: an `OpusHead`'s channel mapping family (0: mono or stereo,
    /// 1: Vorbis order, 255: none). Ambisonics (2) are left alone.
    #[must_use]
    pub fn opus(head: &[u8]) -> Option<Self> {
        let (&channels, &family) = (head.get(9)?, head.get(18)?);
        let layout = match family {
            0 if channels <= 2 => ChannelLayout::by_count(&VORBIS_LAYOUTS, u32::from(channels)),
            1 if channels <= 8 => ChannelLayout::by_count(&VORBIS_LAYOUTS, u32::from(channels)),
            255 => ChannelLayout::Unspecified,
            _ => return None,
        };
        Some(Self {
            channel_layout: Some(layout),
            ..Self::default()
        })
    }

    /// Vorbis: the identification header's channel count.
    #[must_use]
    pub fn vorbis(channels: u32) -> Self {
        Self {
            channel_layout: Some(ChannelLayout::by_count(&VORBIS_LAYOUTS, channels)),
            ..Self::default()
        }
    }
}

/// `ff_vorbis_ch_layouts`.
const VORBIS_LAYOUTS: [u64; 8] = [
    channel_layout::MONO,
    channel_layout::STEREO,
    channel_layout::SURROUND,
    channel_layout::QUAD,
    channel_layout::FIVE_POINT_ZERO_BACK,
    channel_layout::FIVE_POINT_ONE_BACK,
    channel_layout::SIX_POINT_ONE,
    channel_layout::SEVEN_POINT_ONE,
];

/// `av_get_bits_per_sample`.
#[must_use]
pub fn bits_per_sample(codec_name: &str) -> u32 {
    match codec_name {
        "dfpwm" => 1,
        "adpcm_sbpro_2" => 2,
        "adpcm_sbpro_3" => 3,
        "adpcm_sbpro_4" | "adpcm_ima_wav" | "adpcm_ima_qt" | "adpcm_swf" | "adpcm_ms"
        | "adpcm_argo" | "adpcm_ct" | "adpcm_ima_alp" | "adpcm_ima_amv" | "adpcm_ima_apc"
        | "adpcm_ima_apm" | "adpcm_ima_ea_sead" | "adpcm_ima_oki" | "adpcm_ima_ws"
        | "adpcm_ima_ssi" | "adpcm_g722" | "adpcm_yamaha" | "adpcm_aica" => 4,
        "dsd_lsbf" | "dsd_msbf" | "dsd_lsbf_planar" | "dsd_msbf_planar" | "pcm_alaw"
        | "pcm_mulaw" | "pcm_vidc" | "pcm_s8" | "pcm_s8_planar" | "pcm_sga" | "pcm_u8"
        | "sdx2_dpcm" | "cbd2_dpcm" | "derf_dpcm" | "wady_dpcm" => 8,
        "pcm_s16be" | "pcm_s16be_planar" | "pcm_s16le" | "pcm_s16le_planar" | "pcm_u16be"
        | "pcm_u16le" => 16,
        "pcm_s24daud" | "pcm_s24be" | "pcm_s24le" | "pcm_s24le_planar" | "pcm_u24be"
        | "pcm_u24le" => 24,
        "pcm_s32be" | "pcm_s32le" | "pcm_s32le_planar" | "pcm_u32be" | "pcm_u32le"
        | "pcm_f32be" | "pcm_f32le" | "pcm_f24le" | "pcm_f16le" => 32,
        "pcm_f64be" | "pcm_f64le" | "pcm_s64be" | "pcm_s64le" => 64,
        _ => 0,
    }
}
