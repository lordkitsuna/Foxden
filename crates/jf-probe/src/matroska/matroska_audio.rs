//! `apply`: a Matroska audio track's codec-level fields, from its
//! `CodecPrivate` or, for AC-3/E-AC-3, its first frame.

use crate::ProbeError;
use crate::StreamInfo;
use crate::audio;
use crate::audio::AacConfig;
use crate::audio::AudioParams;
use crate::audio::ChannelLayout;
use crate::matroska::matroska_track::MatroskaTrack;
use crate::wave_format::WaveFormat;

/// `fLaC` and a metadata block header before STREAMINFO.
const FLAC_STREAM_INFO_OFFSET: usize = 8;

/// Fills the codec-level fields of `stream` from `track` and its first
/// frame (`None` when not read).
///
/// # Errors
/// [`ProbeError::Unsupported`] for streams left to ffprobe (DTS
/// extensions).
pub fn apply(
    stream: &mut StreamInfo,
    track: &MatroskaTrack,
    first_frame: Option<&[u8]>,
) -> Result<(), ProbeError> {
    let channels = stream.channels.unwrap_or(0);
    let codec = stream.codec_name.clone().unwrap_or_default();
    let codec_id = track.codec_id.as_deref().unwrap_or_default();
    let private = track.codec_private.as_slice();
    // Compressed or encrypted frames can't be parsed as they are.
    let first_frame = first_frame.filter(|_| !track.has_encodings);
    let params = match codec.as_str() {
        "aac" if private.is_empty() => Some(aac_from_codec_id(codec_id, channels)),
        "aac" => AacConfig::parse(private).map(|config| config.params()),
        "mp3" | "mp2" | "mp1" => Some(AudioParams::mpeg_audio(
            channels,
            first_frame.unwrap_or_default(),
        )),
        "ac3" | "eac3" => first_frame.and_then(audio::ac3_params),
        "dts" => match first_frame {
            Some(frame) => audio::dts_params(frame)?,
            None => None,
        },
        "truehd" | "mlp" => first_frame.and_then(|frame| audio::mlp_params(frame, channels)),
        "alac" => AudioParams::alac(private),
        "flac" => private.get(FLAC_STREAM_INFO_OFFSET..).and_then(|info| {
            let channels = u32::from((info.get(12)? >> 1) & 7) + 1;
            let bits = ((u32::from(info[12] & 1) << 4) | u32::from(info.get(13)? >> 4)) + 1;
            Some(AudioParams::flac(
                channels,
                bits,
                ChannelLayout::Unspecified,
            ))
        }),
        "opus" => AudioParams::opus(private),
        "vorbis" => Some(AudioParams::vorbis(channels)),
        name if name.starts_with("pcm_") => {
            Some(AudioParams::pcm(name, acm_layout(codec_id, private)))
        }
        _ => None,
    };
    params.unwrap_or_default().apply(stream);
    Ok(())
}

/// AAC without `CodecPrivate`: ffmpeg builds the config from the codec
/// id's profile (`A_AAC/MPEG4/LC/SBR` and the like) and the channel count.
fn aac_from_codec_id(codec_id: &str, channels: u32) -> AudioParams {
    let object_type = if codec_id.contains("MAIN") {
        1
    } else if codec_id.contains("SSR") {
        3
    } else {
        2
    };
    AacConfig {
        object_type,
        channel_config: channels,
        explicit_sbr: codec_id.contains("SBR"),
    }
    .params()
}

/// A VfW/ACM track's extensible channel mask.
fn acm_layout(codec_id: &str, private: &[u8]) -> ChannelLayout {
    if codec_id != "A_MS/ACM" {
        return ChannelLayout::Unspecified;
    }
    WaveFormat::parse(private).map_or(ChannelLayout::Unspecified, |format| {
        let layout = ChannelLayout::from_mask(u64::from(format.channel_mask));
        if layout.channels() == Some(u32::from(format.channels)) {
            layout
        } else {
            ChannelLayout::Unspecified
        }
    })
}
