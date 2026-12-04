//! `Track`: one `trak` box, parsed to what the probe needs.

use crate::ByteCursor;
use crate::ProbeError;
use crate::mp4::boxes;
use crate::mp4::boxes::FourCc;
use crate::mp4::language;
use crate::mp4::sample_entry;
use crate::mp4::sample_entry::SampleEntry;

/// Samples that share a decode delta (`stts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaRun {
    pub count: u32,
    pub delta: u32,
}

/// Samples that share a composition offset (`ctts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffsetRun {
    pub count: u32,
    pub offset: i64,
}

/// One edit (`elst`): a span of the movie timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edit {
    /// In movie time units.
    pub segment_duration: u64,
    /// In track time units; -1 is an empty edit (a delay).
    pub media_time: i64,
}

/// Where a track's samples are, kept only for text tracks (chapters).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SampleLocations {
    /// `stsc`: (first chunk, 1-based; samples per chunk).
    pub chunk_runs: Vec<(u32, u32)>,
    pub chunk_offsets: Vec<u64>,
    pub sizes: Vec<u32>,
}

/// A parsed `trak`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub track_id: u32,
    /// `tkhd` flag "enabled" (ffmpeg's default disposition).
    pub enabled: bool,
    pub timescale: u32,
    /// `mdhd` duration, in track units.
    pub media_duration: u64,
    /// Seconds since 1904, when set.
    pub creation_time: Option<u64>,
    pub language: Option<String>,
    pub handler: FourCc,
    pub handler_name: Option<String>,
    pub entry: Option<SampleEntry>,
    pub deltas: Vec<DeltaRun>,
    pub offsets: Vec<OffsetRun>,
    pub sample_count: u64,
    pub sample_bytes: u64,
    pub edits: Option<Vec<Edit>>,
    /// Track ids named by this track's `tref`/`chap`.
    pub chapter_tracks: Vec<u32>,
    pub locations: Option<SampleLocations>,
    /// The first sample's offset and size (video and audio tracks).
    pub first_sample: Option<(u64, u32)>,
    /// `tkhd` display matrix (16.16, last column 2.30), row by row.
    pub matrix: [i32; 9],
    /// `tkhd` width and height (16.16 fixed point).
    pub track_size: (u32, u32),
}

/// Parses a `trak` payload.
///
/// # Errors
/// A box inside is invalid or truncated.
pub fn parse(trak: &[u8]) -> Result<Track, ProbeError> {
    let mut track = Track::default();
    if let Some(tkhd) = boxes::child(trak, b"tkhd")? {
        read_tkhd(tkhd, &mut track)?;
    }
    if let Some(elst) = boxes::descend(trak, &[b"edts", b"elst"])? {
        track.edits = Some(read_elst(elst)?);
    }
    if let Some(chap) = boxes::descend(trak, &[b"tref", b"chap"])? {
        let mut cursor = ByteCursor::new(chap);
        while let Ok(id) = cursor.u32() {
            track.chapter_tracks.push(id);
        }
    }
    let Some(mdia) = boxes::child(trak, b"mdia")? else {
        return Ok(track);
    };
    if let Some(mdhd) = boxes::child(mdia, b"mdhd")? {
        read_mdhd(mdhd, &mut track)?;
    }
    if let Some(hdlr) = boxes::child(mdia, b"hdlr")? {
        let (handler, name) = read_hdlr(hdlr)?;
        track.handler = handler;
        track.handler_name = name;
    }
    if let Some(stbl) = boxes::descend(mdia, &[b"minf", b"stbl"])? {
        read_stbl(stbl, &mut track)?;
    }
    Ok(track)
}

fn read_tkhd(tkhd: &[u8], track: &mut Track) -> Result<(), ProbeError> {
    let error = boxes::truncated("tkhd");
    let mut cursor = ByteCursor::new(tkhd);
    let version = cursor.u8().map_err(&error)?;
    let flags = cursor.u24().map_err(&error)?;
    cursor
        .skip(if version == 1 { 16 } else { 8 })
        .map_err(&error)?;
    track.track_id = cursor.u32().map_err(&error)?;
    track.enabled = flags & 1 != 0;
    // Reserved, duration, reserved, layer, group, volume, reserved.
    cursor
        .skip(if version == 1 { 4 + 8 } else { 4 + 4 } + 8 + 8)
        .map_err(&error)?;
    for value in &mut track.matrix {
        *value = cursor.i32().map_err(&error)?;
    }
    track.track_size = (cursor.u32().map_err(&error)?, cursor.u32().map_err(&error)?);
    Ok(())
}

fn read_mdhd(mdhd: &[u8], track: &mut Track) -> Result<(), ProbeError> {
    let error = boxes::truncated("mdhd");
    let mut cursor = ByteCursor::new(mdhd);
    let version = cursor.u8().map_err(&error)?;
    cursor.skip(3).map_err(&error)?;
    let creation = if version == 1 {
        let creation = cursor.u64().map_err(&error)?;
        cursor.skip(8).map_err(&error)?;
        track.timescale = cursor.u32().map_err(&error)?;
        track.media_duration = cursor.u64().map_err(&error)?;
        creation
    } else {
        let creation = u64::from(cursor.u32().map_err(&error)?);
        cursor.skip(4).map_err(&error)?;
        track.timescale = cursor.u32().map_err(&error)?;
        track.media_duration = u64::from(cursor.u32().map_err(&error)?);
        creation
    };
    track.creation_time = (creation != 0).then_some(creation);
    track.language = language::mdhd_language(cursor.u16().map_err(&error)?);
    Ok(())
}

/// The handler type and name: a C string in MP4, a Pascal string in
/// QuickTime (when the first byte is the remaining length).
fn read_hdlr(hdlr: &[u8]) -> Result<(FourCc, Option<String>), ProbeError> {
    let error = boxes::truncated("hdlr");
    let mut cursor = ByteCursor::new(hdlr);
    cursor.skip(8).map_err(&error)?; // version, flags, pre_defined
    let handler = cursor.fourcc().map_err(&error)?;
    cursor.skip(12).map_err(&error)?;
    let mut name = cursor.rest();
    if name
        .first()
        .is_some_and(|length| usize::from(*length) == name.len() - 1)
    {
        name = &name[1..];
    }
    let end = name
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(name.len());
    let text = String::from_utf8_lossy(&name[..end]).into_owned();
    Ok((handler, (!text.is_empty()).then_some(text)))
}

fn read_elst(elst: &[u8]) -> Result<Vec<Edit>, ProbeError> {
    let error = boxes::truncated("elst");
    let mut cursor = ByteCursor::new(elst);
    let version = cursor.u8().map_err(&error)?;
    cursor.skip(3).map_err(&error)?;
    let count = cursor.u32().map_err(&error)?;
    let mut edits = Vec::new();
    for _ in 0..count.min(65_536) {
        let (segment_duration, media_time) = if version == 1 {
            (cursor.u64().map_err(&error)?, cursor.i64().map_err(&error)?)
        } else {
            (
                u64::from(cursor.u32().map_err(&error)?),
                i64::from(cursor.i32().map_err(&error)?),
            )
        };
        cursor.skip(4).map_err(&error)?; // media rate
        edits.push(Edit {
            segment_duration,
            media_time,
        });
    }
    Ok(edits)
}

fn read_stbl(stbl: &[u8], track: &mut Track) -> Result<(), ProbeError> {
    if let Some(stsd) = boxes::child(stbl, b"stsd")? {
        track.entry = sample_entry::first_entry(stsd, track.handler)?;
    }
    if let Some(stts) = boxes::child(stbl, b"stts")? {
        track.deltas = runs(stts, "stts", |cursor| {
            Ok(DeltaRun {
                count: cursor.u32()?,
                delta: cursor.u32()?,
            })
        })?;
    }
    if let Some(ctts) = boxes::child(stbl, b"ctts")? {
        let version = ctts.first().copied().unwrap_or(0);
        track.offsets = runs(ctts, "ctts", |cursor| {
            let count = cursor.u32()?;
            let raw = cursor.u32()?;
            #[expect(clippy::cast_possible_wrap, reason = "version 1 offsets are signed")]
            let offset = if version == 1 {
                i64::from(raw as i32)
            } else {
                i64::from(raw)
            };
            Ok(OffsetRun { count, offset })
        })?;
    }
    let text = matches!(&track.handler, b"text" | b"sbtl" | b"subt");
    let mut sizes = Vec::new();
    if let Some(stsz) = boxes::child(stbl, b"stsz")? {
        let error = boxes::truncated("stsz");
        let mut cursor = ByteCursor::new(stsz);
        cursor.skip(4).map_err(&error)?;
        let fixed = cursor.u32().map_err(&error)?;
        let count = cursor.u32().map_err(&error)?;
        track.sample_count = u64::from(count);
        if fixed == 0 {
            for _ in 0..count {
                let size = cursor.u32().map_err(&error)?;
                track.sample_bytes += u64::from(size);
                if text {
                    sizes.push(size);
                }
            }
        } else {
            track.sample_bytes = u64::from(fixed) * u64::from(count);
            if text {
                sizes = vec![fixed; usize::try_from(count.min(65_536)).unwrap_or(0)];
            }
        }
    }
    if text {
        track.locations = Some(read_locations(stbl, sizes)?);
    }
    if matches!(&track.handler, b"vide" | b"soun") {
        track.first_sample = first_sample(stbl)?;
    }
    Ok(())
}

/// The first sample's offset (first chunk) and size.
fn first_sample(stbl: &[u8]) -> Result<Option<(u64, u32)>, ProbeError> {
    let Some(stsz) = boxes::child(stbl, b"stsz")? else {
        return Ok(None);
    };
    let mut cursor = ByteCursor::new(stsz);
    let (Ok(_), Ok(fixed), Ok(count)) = (cursor.u32(), cursor.u32(), cursor.u32()) else {
        return Ok(None);
    };
    let size = if fixed != 0 {
        fixed
    } else {
        cursor.u32().unwrap_or(0)
    };
    if count == 0 || size == 0 {
        return Ok(None);
    }
    let offset = if let Some(stco) = boxes::child(stbl, b"stco")? {
        stco.get(8..12)
            .map(|bytes| u64::from(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])))
    } else if let Some(co64) = boxes::child(stbl, b"co64")? {
        co64.get(8..16)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u64::from_be_bytes)
    } else {
        None
    };
    Ok(offset.map(|offset| (offset, size)))
}

/// Reads a full box of `count` runs after version/flags and the count.
fn runs<T>(
    payload: &[u8],
    kind: &'static str,
    read: impl Fn(&mut ByteCursor<'_>) -> Result<T, crate::Truncated>,
) -> Result<Vec<T>, ProbeError> {
    let error = boxes::truncated(kind);
    let mut cursor = ByteCursor::new(payload);
    cursor.skip(4).map_err(&error)?;
    let count = cursor.u32().map_err(&error)?;
    let mut items = Vec::new();
    for _ in 0..count {
        items.push(read(&mut cursor).map_err(&error)?);
    }
    Ok(items)
}

fn read_locations(stbl: &[u8], sizes: Vec<u32>) -> Result<SampleLocations, ProbeError> {
    let mut locations = SampleLocations {
        sizes,
        ..SampleLocations::default()
    };
    if let Some(stsc) = boxes::child(stbl, b"stsc")? {
        locations.chunk_runs = runs(stsc, "stsc", |cursor| {
            let first = cursor.u32()?;
            let samples = cursor.u32()?;
            cursor.skip(4)?;
            Ok((first, samples))
        })?;
    }
    if let Some(stco) = boxes::child(stbl, b"stco")? {
        locations.chunk_offsets = runs(stco, "stco", |cursor| Ok(u64::from(cursor.u32()?)))?;
    } else if let Some(co64) = boxes::child(stbl, b"co64")? {
        locations.chunk_offsets = runs(co64, "co64", |cursor| cursor.u64())?;
    }
    Ok(locations)
}

impl SampleLocations {
    /// The file offset and size of each sample, in order.
    #[must_use]
    pub fn samples(&self) -> Vec<(u64, u32)> {
        let mut samples = Vec::new();
        let mut sample = 0;
        for (chunk, offset) in self.chunk_offsets.iter().enumerate() {
            let number = u32::try_from(chunk + 1).unwrap_or(u32::MAX);
            let per_chunk = self
                .chunk_runs
                .iter()
                .rev()
                .find(|(first, _)| *first <= number)
                .map_or(0, |(_, samples)| *samples);
            let mut position = *offset;
            for _ in 0..per_chunk {
                let Some(size) = self.sizes.get(sample) else {
                    return samples;
                };
                samples.push((position, *size));
                position += u64::from(*size);
                sample += 1;
            }
        }
        samples
    }
}
