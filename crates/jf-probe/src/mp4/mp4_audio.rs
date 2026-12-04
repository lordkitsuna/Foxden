//! `apply`: an MP4 audio track's codec-level fields, from its sample
//! entry's configuration box or, for AC-3/E-AC-3, its first sample.

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::StreamInfo;
use crate::audio;
use crate::audio::AacConfig;
use crate::audio::AudioParams;
use crate::audio::ChannelLayout;
use crate::byte_cursor;
use crate::mp4::track::Track;

/// The most of a first sample read for its header.
const FIRST_SAMPLE_LIMIT: u32 = 64 * 1024;
/// `dfLa`: version and flags, then a metadata block header, then
/// STREAMINFO.
const STREAM_INFO_OFFSET: usize = 4 + 4;

/// Fills the codec-level fields of `stream` (an audio track).
///
/// # Errors
/// Reading the first sample fails, or [`ProbeError::Unsupported`] for
/// streams left to ffprobe (DTS extensions).
pub fn apply<R: Read + Seek>(
    reader: &mut R,
    stream: &mut StreamInfo,
    track: &Track,
) -> Result<(), ProbeError> {
    let channels = stream.channels.unwrap_or(0);
    let codec = stream.codec_name.clone().unwrap_or_default();
    let Some(entry) = &track.entry else {
        AudioParams::default().apply(stream);
        return Ok(());
    };
    let params = match codec.as_str() {
        "aac" => entry
            .specific_info()
            .and_then(AacConfig::parse)
            .map(|config| config.params()),
        "mp3" | "mp2" | "mp1" | "ac3" | "eac3" | "dts" | "truehd" | "mlp" => match track
            .first_sample
        {
            Some((offset, size)) => {
                let sample =
                    byte_cursor::read_at(reader, offset, u64::from(size.min(FIRST_SAMPLE_LIMIT)))?;
                match codec.as_str() {
                    "dts" => audio::dts_params(&sample)?,
                    "truehd" | "mlp" => audio::mlp_params(&sample, channels),
                    "ac3" | "eac3" => audio::ac3_params(&sample),
                    _ => Some(AudioParams::mpeg_audio(channels, &sample)),
                }
            }
            None => None,
        },
        "alac" => entry
            .config_box(b"alac")
            .and_then(|alac| AudioParams::alac(alac.get(4..)?)),
        "flac" => entry.config_box(b"dfLa").and_then(|dfla| {
            let info = dfla.get(STREAM_INFO_OFFSET..)?;
            let channels = u32::from((info.get(12)? >> 1) & 7) + 1;
            let bits = ((u32::from(info[12] & 1) << 4) | u32::from(info.get(13)? >> 4)) + 1;
            Some(AudioParams::flac(
                channels,
                bits,
                ChannelLayout::Unspecified,
            ))
        }),
        "opus" => entry.config_box(b"dOps").and_then(|dops| {
            // ffmpeg rebuilds an OpusHead: channels at 9, family at 18.
            let mut head = vec![0_u8; 19];
            head[9] = *dops.get(1)?;
            head[18] = *dops.get(10)?;
            AudioParams::opus(&head)
        }),
        name if name.starts_with("pcm_") => Some(AudioParams::pcm(
            name,
            entry
                .config_box(b"chan")
                .map_or(ChannelLayout::Unspecified, |chan| {
                    chan_layout(chan, channels)
                }),
        )),
        _ => None,
    };
    params.unwrap_or_default().apply(stream);
    Ok(())
}

/// QuickTime `chan` (`ff_mov_read_chan`): a channel bitmap, or the mono
/// and stereo layout tags. Other tags and channel descriptions are left
/// unspecified (not mapped yet).
fn chan_layout(chan: &[u8], channels: u32) -> ChannelLayout {
    /// `MOV_CH_LAYOUT_USE_BITMAP`, `MOV_CH_LAYOUT_MONO`, `MOV_CH_LAYOUT_STEREO`.
    const USE_BITMAP: u32 = 1 << 16;
    const MONO: u32 = (100 << 16) | 1;
    const STEREO: u32 = (101 << 16) | 2;
    let word = |at: usize| {
        chan.get(at..at + 4)
            .map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    // Version and flags, then the layout tag and bitmap.
    let (Some(tag), Some(bitmap)) = (word(4), word(8)) else {
        return ChannelLayout::Unspecified;
    };
    let layout = match tag {
        USE_BITMAP if bitmap < 0x4_0000 => ChannelLayout::from_mask(u64::from(bitmap)),
        MONO => ChannelLayout::from_mask(audio::MONO),
        STEREO => ChannelLayout::from_mask(audio::STEREO),
        _ => ChannelLayout::Unspecified,
    };
    if layout.channels() == Some(channels) {
        layout
    } else {
        ChannelLayout::Unspecified
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chan_tags_and_bitmaps() {
        let chan = |tag: u32, bitmap: u32| {
            let mut data = vec![0_u8; 4];
            data.extend(tag.to_be_bytes());
            data.extend(bitmap.to_be_bytes());
            data.extend(0_u32.to_be_bytes());
            data
        };
        assert_eq!(
            chan_layout(&chan((100 << 16) | 1, 0), 1),
            ChannelLayout::from_mask(audio::MONO)
        );
        assert_eq!(
            chan_layout(&chan(1 << 16, 0x3F), 6).describe().as_deref(),
            Some("5.1")
        );
        assert_eq!(
            chan_layout(&chan((101 << 16) | 2, 0), 1),
            ChannelLayout::Unspecified,
            "a count mismatch"
        );
    }
}
