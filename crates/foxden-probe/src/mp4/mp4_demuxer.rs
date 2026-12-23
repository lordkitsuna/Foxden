//! `Mp4Demuxer`: an MP4/MOV file's samples as packets, interleaved the way
//! ffmpeg's `mov` demuxer reads them (`mov_find_next_sample`), with
//! seeking to a sync sample.

use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;

use crate::ProbeError;
use crate::mp4::boxes::MP4;
use crate::mp4::mp4_probe::Movie;
use crate::mp4::mp4_sample::Limits;
use crate::mp4::mp4_sample::Mp4Sample;
use crate::mp4::track;
use crate::packet::DemuxStream;
use crate::packet::Packet;
use crate::rational;
use crate::rational::Rational;

/// Microseconds per second (`AV_TIME_BASE`).
const MICROS: i64 = 1_000_000;

/// A track being read.
#[derive(Debug, Clone)]
struct SampleCursor {
    stream: usize,
    timescale: i64,
    samples: Vec<Mp4Sample>,
    next: usize,
}

impl SampleCursor {
    fn micros(&self, time: i64) -> i64 {
        rational::rescale(time, MICROS, self.timescale)
    }
}

/// Reads an MP4/MOV file's video, audio and subtitle samples.
#[derive(Debug)]
pub struct Mp4Demuxer<R> {
    reader: R,
    streams: Vec<DemuxStream>,
    cursors: Vec<SampleCursor>,
    file_size: u64,
}

impl<R: Read + Seek> Mp4Demuxer<R> {
    /// Reads the `moov` box; packets start at the first samples.
    ///
    /// # Errors
    /// Reading fails or the header boxes are invalid.
    pub fn open(mut reader: R, file_size: u64) -> Result<Self, ProbeError> {
        let movie = Movie::read(&mut reader, file_size)?;
        let chapter_ids = movie.chapter_track_ids();
        let mut streams = Vec::new();
        let mut cursors = Vec::new();
        // Samples listed for all tracks: a file holds no more non-empty
        // samples than bytes, and no real one twice a day of 120 fps.
        let mut budget = usize::try_from(file_size)
            .unwrap_or(usize::MAX)
            .saturating_add(1 << 16)
            .min(usize::try_from(2 * track::MAX_SAMPLES).unwrap_or(usize::MAX));
        for (index, track) in movie.tracks.iter().enumerate() {
            let is_text = matches!(&track.handler, b"text" | b"sbtl" | b"subt");
            let is_media = matches!(&track.handler, b"vide" | b"soun");
            if !(is_media || is_text && !chapter_ids.contains(&track.track_id))
                || track.timescale == 0
            {
                continue;
            }
            streams.push(DemuxStream {
                index,
                time_base: Rational::exact(1, i64::from(track.timescale)),
                codec_private: track
                    .entry
                    .as_ref()
                    .map(|entry| entry.raw.clone())
                    .unwrap_or_default(),
            });
            let limits = Limits {
                most: budget,
                file_size,
            };
            let samples = Mp4Sample::list(track, movie.timescale, limits);
            budget -= samples.len();
            cursors.push(SampleCursor {
                stream: index,
                timescale: i64::from(track.timescale),
                samples,
                next: 0,
            });
        }
        Ok(Self {
            reader,
            streams,
            cursors,
            file_size,
        })
    }

    /// The streams read, by ffprobe index (MP4 sample entries whole as
    /// their codec private data).
    #[must_use]
    pub fn streams(&self) -> &[DemuxStream] {
        &self.streams
    }

    /// Reads only the samples of `streams` (ffprobe indexes) from here on.
    pub fn select_streams(&mut self, streams: &[usize]) {
        self.cursors
            .retain(|cursor| streams.contains(&cursor.stream));
    }

    /// Moves `stream` to its last sync sample presenting at or before
    /// `time` (its time base), and every other stream to its last sample
    /// decoding at or before that sample's decode time, or to its first
    /// sample when that is the lead's first.
    pub fn seek(&mut self, stream: usize, time: i64) {
        let Some(target) = self
            .cursors
            .iter()
            .position(|cursor| cursor.stream == stream)
        else {
            return;
        };
        let cursor = &mut self.cursors[target];
        let found = cursor
            .samples
            .iter()
            .rposition(|sample| sample.keyframe && sample.pts <= time)
            .unwrap_or(0);
        cursor.next = found;
        let at = cursor
            .samples
            .get(found)
            .map_or(0, |sample| cursor.micros(sample.dts));
        for (index, other) in self.cursors.iter_mut().enumerate() {
            if index != target {
                // From the lead's first sample on, every track starts at
                // its own first (samples before time 0, such as AAC's
                // priming, included).
                let before = if found == 0 {
                    None
                } else {
                    other
                        .samples
                        .iter()
                        .rposition(|sample| other.micros(sample.dts) <= at)
                };
                other.next = before.unwrap_or(0);
            }
        }
    }

    /// The next sample; `None` when every track is read.
    ///
    /// # Errors
    /// Reading the sample's data fails.
    pub fn next_packet(&mut self) -> Result<Option<Packet>, ProbeError> {
        let Some(chosen) = self.next_cursor() else {
            return Ok(None);
        };
        let cursor = &mut self.cursors[chosen];
        let sample = cursor.samples[cursor.next];
        cursor.next += 1;
        // A sample table names sizes up to 4 GiB: one past the file's end
        // is refused before its buffer is made.
        if sample.offset.saturating_add(u64::from(sample.size)) > self.file_size {
            return Err(ProbeError::invalid(
                MP4,
                "a sample lies past the end of the file",
            ));
        }
        let mut data = vec![0_u8; usize::try_from(sample.size).unwrap_or(0)];
        self.reader.seek(SeekFrom::Start(sample.offset))?;
        self.reader.read_exact(&mut data)?;
        Ok(Some(Packet {
            stream_index: cursor.stream,
            pts: Some(sample.pts),
            dts: Some(sample.dts),
            duration: Some(sample.duration),
            keyframe: sample.keyframe,
            data,
        }))
    }

    /// ffmpeg's choice: the earliest decode time, except that samples
    /// within a second of it are taken in file order.
    fn next_cursor(&self) -> Option<usize> {
        let mut best: Option<(usize, i64, u64)> = None;
        for (index, cursor) in self.cursors.iter().enumerate() {
            let Some(sample) = cursor.samples.get(cursor.next) else {
                continue;
            };
            let dts = cursor.micros(sample.dts);
            let better = match best {
                None => true,
                Some((_, best_dts, best_offset)) => {
                    let close = dts.abs_diff(best_dts) <= MICROS.unsigned_abs();
                    (close && sample.offset < best_offset) || (!close && dts < best_dts)
                }
            };
            if better {
                best = Some((index, dts, sample.offset));
            }
        }
        best.map(|(index, _, _)| index)
    }
}
