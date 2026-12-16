//! `RemuxTrack`: one source stream packaged as an fMP4 track or a TS
//! elementary stream.

use foxden_probe::Packet;
use foxden_probe::ProbeResult;
use foxden_probe::Rational;

use crate::audio_sample_entry::AudioSampleEntry;
use crate::init_segment::Fmp4Track;
use crate::init_segment::TrackKind;
use crate::remux_error::RemuxError;
use crate::source_demuxer::SourceDemuxer;
use crate::track_timing::TrackTiming;
use crate::video_sample_entry::DolbyVisionSignal;
use crate::video_sample_entry::VideoSampleEntry;

/// Ticks (100 ns) per second.
pub const TICKS_PER_SECOND: i64 = 10_000_000;

/// One packaged stream.
#[derive(Debug, Clone)]
pub struct RemuxTrack {
    /// The source stream's ffprobe index.
    pub stream: usize,
    pub track: Fmp4Track,
    pub time_base: Rational,
    pub timing: TrackTiming,
    /// The ffprobe codec name.
    pub codec: String,
    /// The codec configuration: `avcC`/`hvcC` payload, AAC
    /// AudioSpecificConfig, or the Matroska `CodecPrivate` as stored.
    pub codec_config: Vec<u8>,
}

impl RemuxTrack {
    #[must_use]
    pub fn is_video(&self) -> bool {
        matches!(self.track.kind, TrackKind::Video { .. })
    }

    /// A time in the stream's time base as ticks, as keyframes are
    /// stored (truncated).
    #[must_use]
    pub fn ticks(&self, time: i64) -> i64 {
        let scaled =
            i128::from(time) * i128::from(self.time_base.num) * i128::from(TICKS_PER_SECOND)
                / i128::from(self.time_base.den);
        i64::try_from(scaled).unwrap_or(i64::MAX)
    }

    /// Ticks in the stream's time base.
    #[must_use]
    pub fn time_of_ticks(&self, ticks: i64) -> i64 {
        let scaled = i128::from(ticks) * i128::from(self.time_base.den)
            / (i128::from(self.time_base.num) * i128::from(TICKS_PER_SECOND));
        i64::try_from(scaled).unwrap_or(i64::MAX)
    }
}

/// The track for one stream: its sample entry, kind and timing.
pub fn remux_track(
    demuxer: &SourceDemuxer,
    probe: &ProbeResult,
    stream: usize,
    track_id: u32,
    first: &[Packet],
    dolby_vision: DolbyVisionSignal,
) -> Result<RemuxTrack, RemuxError> {
    let info = probe.streams.get(stream).ok_or(RemuxError::NoStreams)?;
    let source = demuxer
        .streams()
        .iter()
        .find(|found| found.index == stream)
        .ok_or_else(|| RemuxError::UnsupportedCodec(info.codec_name.clone().unwrap_or_default()))?;
    let video = info.codec_type.as_deref() == Some("video");
    let kind = if video {
        TrackKind::Video {
            width: info.width.unwrap_or(0),
            height: info.height.unwrap_or(0),
        }
    } else {
        TrackKind::Audio
    };
    let private = &source.codec_private;
    let sample_entry = match (demuxer.is_matroska(), video) {
        (false, _) => private.clone(),
        (true, true) => VideoSampleEntry::from_matroska(info, private, dolby_vision)?.to_bytes(),
        (true, false) => {
            let first_data = first.first().map(|packet| packet.data.as_slice());
            AudioSampleEntry::from_matroska(info, private, first_data, track_id)?.to_bytes()
        }
    };
    let time_base = source.time_base;
    if time_base.num != 1 || time_base.den <= 0 {
        return Err(RemuxError::UnsupportedValue {
            codec: info.codec_name.clone().unwrap_or_default(),
            field: "time base",
            value: time_base.to_string(),
        });
    }
    let timing = TrackTiming::measure(first, demuxer.is_matroska() && video);
    Ok(RemuxTrack {
        stream,
        track: Fmp4Track {
            track_id,
            kind,
            timescale: u32::try_from(time_base.den).unwrap_or(u32::MAX),
            sample_entry,
            edit_media_time: u32::try_from(timing.shift).ok().filter(|shift| *shift > 0),
            language: info.tags.get("language").cloned(),
        },
        time_base,
        timing,
        codec: info.codec_name.clone().unwrap_or_default(),
        codec_config: if demuxer.is_matroska() {
            private.clone()
        } else {
            entry_config(private)
        },
    })
}

/// The configuration inside an MP4 sample entry: the `avcC`, `hvcC` or
/// `av1C` payload, or the decoder specific info of `esds`; empty for
/// others.
pub(crate) fn entry_config(entry: &[u8]) -> Vec<u8> {
    for kind in [b"avcC", b"hvcC", b"av1C"] {
        if let Some(payload) = child_box(entry, kind) {
            return payload.to_vec();
        }
    }
    child_box(entry, b"esds")
        .and_then(|esds| decoder_specific_info(esds.get(4..)?))
        .map(<[u8]>::to_vec)
        .unwrap_or_default()
}

/// The payload of the first box of `kind` anywhere in `data` (found by
/// its type; the size before it must fit).
fn child_box<'data>(data: &'data [u8], kind: &[u8; 4]) -> Option<&'data [u8]> {
    let at = data.windows(4).skip(8).position(|window| window == kind)? + 8;
    let size = usize::try_from(u32::from_be_bytes(data.get(at - 4..at)?.try_into().ok()?)).ok()?;
    data.get(at + 4..at - 4 + size)
}

/// The `DecoderSpecificInfo` (tag 5) in MPEG-4 descriptors, searched
/// through ES (3) and decoder config (4) descriptors.
fn decoder_specific_info(mut data: &[u8]) -> Option<&[u8]> {
    while let Some((&tag, rest)) = data.split_first() {
        let mut size = 0_usize;
        let mut position = 0;
        loop {
            let byte = *rest.get(position)?;
            position += 1;
            size = (size << 7) | usize::from(byte & 0x7F);
            if byte & 0x80 == 0 {
                break;
            }
        }
        let body = rest.get(position..position + size)?;
        match tag {
            5 => return Some(body),
            // ES_ID and flags (no optional fields as muxers write them).
            3 => return decoder_specific_info(body.get(3..)?),
            // Object type, stream type, buffer size and bit rates.
            4 => return decoder_specific_info(body.get(13..)?),
            _ => data = &rest[position + size..],
        }
    }
    None
}
