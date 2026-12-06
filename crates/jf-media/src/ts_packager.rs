//! `TsPackager`: a `RemuxSource`'s tracks as MPEG-TS segments (the codecs
//! MPEG-TS carries: H.264, HEVC, AAC, AC-3, E-AC-3, MP2 and MP3).
//! Times are the source's plus 1.4 s at 90 kHz, as ffmpeg's HLS muxer
//! writes them with `-copyts`.

use crate::adts::Adts;
use crate::annex_b::AnnexB;
use crate::remux_error::RemuxError;
use crate::remux_track::RemuxTrack;
use crate::segment_window::TimedSample;
use crate::ts_writer::FIRST_STREAM_PID;
use crate::ts_writer::TsFrame;
use crate::ts_writer::TsStream;
use crate::ts_writer::TsWriter;

/// Added to every time (90 kHz): ffmpeg's 1.4 s.
const TIME_OFFSET: i64 = 126_000;

/// How a track's frames become PES payloads.
#[derive(Debug, Clone)]
enum Payload {
    AnnexB(AnnexB),
    Adts(Adts),
    AsIs,
}

/// One track's TS stream.
#[derive(Debug, Clone)]
struct PackagedTrack {
    stream: TsStream,
    payload: Payload,
    /// Time base numerator and denominator.
    num: i64,
    den: i64,
}

/// The TS packaging of a source's tracks.
#[derive(Debug, Clone)]
pub struct TsPackager {
    tracks: Vec<PackagedTrack>,
    pcr_pid: u16,
}

impl TsPackager {
    /// The packaging for `tracks`, in order.
    ///
    /// # Errors
    /// A codec MPEG-TS does not carry, or a configuration that cannot be
    /// read.
    pub fn new(tracks: &[RemuxTrack]) -> Result<Self, RemuxError> {
        let mut packaged = Vec::with_capacity(tracks.len());
        for (position, track) in tracks.iter().enumerate() {
            let pid = FIRST_STREAM_PID + u16::try_from(position).unwrap_or(0);
            packaged.push(packaged_track(track, pid)?);
        }
        let pcr_pid = tracks
            .iter()
            .position(RemuxTrack::is_video)
            .map_or(FIRST_STREAM_PID, |position| {
                FIRST_STREAM_PID + u16::try_from(position).unwrap_or(0)
            });
        Ok(Self {
            tracks: packaged,
            pcr_pid,
        })
    }

    /// Segment `index` from each track's samples, interleaved by decode
    /// time.
    ///
    /// # Errors
    /// A video sample's NAL unit lengths do not add up.
    pub fn segment(
        &self,
        samples: Vec<Vec<TimedSample>>,
        index: usize,
    ) -> Result<Vec<u8>, RemuxError> {
        let streams: Vec<TsStream> = self
            .tracks
            .iter()
            .map(|track| track.stream.clone())
            .collect();
        let mut writer = TsWriter::new(&streams, self.pcr_pid, index);
        let mut queue: Vec<(i64, usize, TimedSample)> = Vec::new();
        for (position, track_samples) in samples.into_iter().enumerate() {
            let track = &self.tracks[position];
            for sample in track_samples {
                queue.push((to_90k(sample.dts, track), position, sample));
            }
        }
        queue.sort_by_key(|(dts, position, _)| (*dts, *position));
        for (dts, position, sample) in queue {
            let track = &self.tracks[position];
            let data =
                match &track.payload {
                    Payload::AnnexB(annex) => annex
                        .convert(&sample.data, sample.keyframe)
                        .ok_or_else(|| {
                            RemuxError::Read("a NAL unit runs past its sample".to_owned())
                        })?,
                    Payload::Adts(adts) => {
                        let mut framed = adts.header(sample.data.len()).to_vec();
                        framed.extend_from_slice(&sample.data);
                        framed
                    }
                    Payload::AsIs => sample.data,
                };
            let is_video = matches!(track.payload, Payload::AnnexB(_));
            writer.frame(&TsFrame {
                pid: track.stream.pid,
                stream_id: track.stream.stream_id,
                pts: u64::try_from(to_90k(sample.pts, track)).unwrap_or(0),
                dts: u64::try_from(dts).unwrap_or(0),
                keyframe: is_video && sample.keyframe,
                pcr: track.stream.pid == self.pcr_pid,
                data: &data,
            });
        }
        Ok(writer.into_bytes())
    }
}

/// A time in the track's time base at 90 kHz, offset.
fn to_90k(time: i64, track: &PackagedTrack) -> i64 {
    let scaled = i128::from(time) * i128::from(track.num) * 90_000 / i128::from(track.den);
    i64::try_from(scaled).unwrap_or(0) + TIME_OFFSET
}

/// The TS stream and payload form for a track.
fn packaged_track(track: &RemuxTrack, pid: u16) -> Result<PackagedTrack, RemuxError> {
    let config = &track.codec_config;
    let unreadable = || RemuxError::MissingConfig(track.codec.clone());
    let (stream_type, stream_id, payload) = match track.codec.as_str() {
        "h264" => (
            0x1B,
            0xE0,
            Payload::AnnexB(AnnexB::from_avcc(config).ok_or_else(unreadable)?),
        ),
        "hevc" => (
            0x24,
            0xE0,
            Payload::AnnexB(AnnexB::from_hvcc(config).ok_or_else(unreadable)?),
        ),
        "aac" => (
            0x0F,
            0xC0,
            Payload::Adts(Adts::from_config(config).ok_or_else(unreadable)?),
        ),
        "mp2" | "mp3" => (0x03, 0xC0, Payload::AsIs),
        "ac3" => (0x81, 0xBD, Payload::AsIs),
        "eac3" => (0x87, 0xBD, Payload::AsIs),
        other => return Err(RemuxError::UnsupportedCodec(format!("{other} in MPEG-TS"))),
    };
    Ok(PackagedTrack {
        stream: TsStream {
            pid,
            stream_type,
            stream_id,
            language: track.track.language.clone(),
        },
        payload,
        num: track.time_base.num,
        den: track.time_base.den,
    })
}
