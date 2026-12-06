//! `InitSegment`: an fMP4 initialisation segment (`ftyp` and a `moov`
//! with one track per stream, empty sample tables and `mvex`), shaped as
//! ffmpeg's HLS fMP4 muxer writes it.

use crate::box_writer::BoxWriter;

/// The movie time scale (`mvhd`).
const MOVIE_TIMESCALE: u32 = 1000;
/// The identity display matrix.
const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];
/// ISO 639-2 "und" packed into 15 bits.
const UNDETERMINED: u16 = 0x55C4;

/// What a track holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackKind {
    Video { width: u32, height: u32 },
    Audio,
}

/// One track of the movie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fmp4Track {
    /// 1-based, as in `tfhd`.
    pub track_id: u32,
    pub kind: TrackKind,
    /// Units per second of the track's times.
    pub timescale: u32,
    /// The whole sample entry box (`stsd`'s only entry).
    pub sample_entry: Vec<u8>,
    /// An edit starting presentation this many track units into the
    /// media (the decode delay added to every time); `None` for none.
    pub edit_media_time: Option<u32>,
    /// ISO 639-2 code, if known.
    pub language: Option<String>,
}

/// The initialisation segment for `tracks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitSegment {
    pub tracks: Vec<Fmp4Track>,
}

impl InitSegment {
    /// `ftyp` and `moov`.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut writer = BoxWriter::new();
        writer.open(b"ftyp");
        writer.bytes(b"iso5");
        writer.u32(512);
        writer.bytes(b"iso5iso6mp41");
        writer.close();
        writer.open(b"moov");
        movie_header(
            &mut writer,
            self.tracks
                .iter()
                .map(|track| track.track_id)
                .max()
                .unwrap_or(0)
                + 1,
        );
        for track in &self.tracks {
            write_track(&mut writer, track);
        }
        writer.open(b"mvex");
        for track in &self.tracks {
            writer.open_full(b"trex", 0, 0);
            writer.u32(track.track_id);
            writer.u32(1); // sample description index
            writer.zeros(12); // default duration, size, flags
            writer.close();
        }
        writer.close();
        writer.close();
        writer.into_bytes()
    }
}

fn movie_header(writer: &mut BoxWriter, next_track_id: u32) {
    writer.open_full(b"mvhd", 0, 0);
    writer.zeros(8); // creation, modification
    writer.u32(MOVIE_TIMESCALE);
    writer.u32(0); // duration
    writer.u32(0x0001_0000); // rate
    writer.u16(0x0100); // volume
    writer.zeros(10);
    matrix(writer);
    writer.zeros(24); // pre-defined
    writer.u32(next_track_id);
    writer.close();
}

fn matrix(writer: &mut BoxWriter) {
    for value in MATRIX {
        writer.u32(value);
    }
}

fn write_track(writer: &mut BoxWriter, track: &Fmp4Track) {
    writer.open(b"trak");
    track_header(writer, track);
    writer.open(b"mdia");
    writer.open_full(b"mdhd", 0, 0);
    writer.zeros(8);
    writer.u32(track.timescale);
    writer.u32(0);
    writer.u16(
        track
            .language
            .as_deref()
            .and_then(packed_language)
            .unwrap_or(UNDETERMINED),
    );
    writer.u16(0);
    writer.close();
    media_information(writer, track);
    writer.close();
    writer.close();
}

/// `tkhd` and, with an edit, `edts`.
fn track_header(writer: &mut BoxWriter, track: &Fmp4Track) {
    writer.open_full(b"tkhd", 0, 3); // enabled, in movie
    writer.zeros(8);
    writer.u32(track.track_id);
    writer.zeros(4 + 4 + 8); // reserved, duration, reserved
    writer.u16(0); // layer
    let (alternate_group, volume, width, height) = match track.kind {
        TrackKind::Video { width, height } => (0, 0, width, height),
        TrackKind::Audio => (1, 0x0100, 0, 0),
    };
    writer.u16(alternate_group);
    writer.u16(volume);
    writer.u16(0);
    matrix(writer);
    writer.u32(width << 16);
    writer.u32(height << 16);
    writer.close();
    if let Some(media_time) = track.edit_media_time {
        writer.open(b"edts");
        writer.open_full(b"elst", 0, 0);
        writer.u32(1);
        writer.u32(0); // the whole presentation
        writer.u32(media_time);
        writer.u32(0x0001_0000); // rate 1
        writer.close();
        writer.close();
    }
}

/// `hdlr` and `minf`.
fn media_information(writer: &mut BoxWriter, track: &Fmp4Track) {
    let (handler, name, header) = match track.kind {
        TrackKind::Video { .. } => (b"vide", &b"VideoHandler\0"[..], b"vmhd"),
        TrackKind::Audio => (b"soun", &b"SoundHandler\0"[..], b"smhd"),
    };
    writer.open_full(b"hdlr", 0, 0);
    writer.u32(0);
    writer.bytes(handler);
    writer.zeros(12);
    writer.bytes(name);
    writer.close();
    writer.open(b"minf");
    if header == b"vmhd" {
        writer.open_full(b"vmhd", 0, 1);
        writer.zeros(8);
    } else {
        writer.open_full(b"smhd", 0, 0);
        writer.zeros(4);
    }
    writer.close();
    writer.open(b"dinf");
    writer.open_full(b"dref", 0, 0);
    writer.u32(1);
    writer.open_full(b"url ", 0, 1); // media in this file
    writer.close();
    writer.close();
    writer.close();
    sample_tables(writer, &track.sample_entry);
    writer.close();
}

/// `stbl` with the one sample entry and empty tables.
fn sample_tables(writer: &mut BoxWriter, sample_entry: &[u8]) {
    writer.open(b"stbl");
    writer.open_full(b"stsd", 0, 0);
    writer.u32(1);
    writer.bytes(sample_entry);
    writer.close();
    for kind in [b"stts", b"stsc"] {
        writer.open_full(kind, 0, 0);
        writer.u32(0);
        writer.close();
    }
    writer.open_full(b"stsz", 0, 0);
    writer.zeros(8);
    writer.close();
    writer.open_full(b"stco", 0, 0);
    writer.u32(0);
    writer.close();
    writer.close();
}

/// An ISO 639-2 code as `mdhd` packs it (5 bits per letter, from 0x60).
fn packed_language(code: &str) -> Option<u16> {
    let bytes = code.as_bytes();
    if bytes.len() != 3 || !bytes.iter().all(u8::is_ascii_lowercase) {
        return None;
    }
    let mut packed = 0;
    for byte in bytes {
        packed = (packed << 5) | u16::from(byte - 0x60);
    }
    Some(packed)
}

#[cfg(test)]
mod tests {
    use super::packed_language;

    #[test]
    fn languages_pack_into_fifteen_bits() {
        assert_eq!(packed_language("und"), Some(0x55C4));
        assert_eq!(packed_language("eng"), Some(0x15C7));
        assert_eq!(packed_language("EN"), None);
    }
}
