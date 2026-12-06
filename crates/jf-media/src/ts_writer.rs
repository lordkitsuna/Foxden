//! `TsWriter`: MPEG-TS packets for HLS segments, shaped as ffmpeg's
//! `mpegts` muxer writes them: PAT and PMT first, one PES per frame, a PCR
//! with each PES of the PCR stream, the random access flag on keyframes.

/// Bytes per TS packet.
pub const PACKET_SIZE: usize = 188;
/// The PMT's PID (ffmpeg's default).
pub const PMT_PID: u16 = 0x1000;
/// The first elementary stream's PID (ffmpeg's default).
pub const FIRST_STREAM_PID: u16 = 0x100;

/// An elementary stream of the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsStream {
    pub pid: u16,
    /// `stream_type` in the PMT (0x1B H.264, 0x24 HEVC, 0x0F AAC, ...).
    pub stream_type: u8,
    /// PES `stream_id` (0xE0 video, 0xC0 MPEG audio, 0xBD private).
    pub stream_id: u8,
    /// ISO 639-2 code for the PMT's language descriptor.
    pub language: Option<String>,
}

/// One frame to write.
#[derive(Debug, Clone, Copy)]
pub struct TsFrame<'data> {
    pub pid: u16,
    pub stream_id: u8,
    /// 90 kHz.
    pub pts: u64,
    pub dts: u64,
    pub keyframe: bool,
    pub pcr: bool,
    pub data: &'data [u8],
}

/// A segment being written.
#[derive(Debug, Clone, Default)]
pub struct TsWriter {
    bytes: Vec<u8>,
    /// Continuity counters by PID.
    counters: Vec<(u16, u8)>,
    /// PIDs whose first packet in this segment is still to come.
    fresh: Vec<u16>,
}

impl TsWriter {
    /// A segment starting with PAT and PMT; the tables' continuity
    /// counters are `segment % 16`, so one table per segment continues
    /// across segments; each stream's first packet sets the
    /// discontinuity indicator, as segments are made on their own.
    #[must_use]
    pub fn new(streams: &[TsStream], pcr_pid: u16, segment: usize) -> Self {
        let counter = u8::try_from(segment % 16).unwrap_or(0);
        let mut writer = Self {
            counters: vec![(0, counter), (PMT_PID, counter)],
            fresh: streams.iter().map(|stream| stream.pid).collect(),
            ..Self::default()
        };
        let mut pat = vec![0x00, 0x01, 0xC1, 0x00, 0x00, 0x00, 0x01];
        pat.extend_from_slice(&(0xE000 | PMT_PID).to_be_bytes());
        writer.section(0, 0x00, &pat);
        writer.section(PMT_PID, 0x02, &program_map(streams, pcr_pid));
        writer
    }

    /// Writes a PES for `frame`.
    pub fn frame(&mut self, frame: &TsFrame<'_>) {
        let pes = pes(frame);
        let fresh = self.fresh.contains(&frame.pid);
        self.fresh.retain(|pid| *pid != frame.pid);
        let mut position = 0;
        while position < pes.len() {
            let first = position == 0;
            let mut adaptation: Option<Vec<u8>> = None;
            if first && (frame.keyframe || frame.pcr || fresh) {
                let mut flags = 0;
                if fresh {
                    flags |= 0x80; // discontinuity
                }
                if frame.keyframe {
                    flags |= 0x40; // random access
                }
                let mut field = vec![flags];
                if frame.pcr {
                    field[0] |= 0x10;
                    field.extend_from_slice(&pcr(frame.dts.saturating_sub(PCR_LEAD)));
                }
                adaptation = Some(field);
            }
            let used = adaptation.as_ref().map_or(0, |field| 1 + field.len());
            let room = PACKET_SIZE - 4 - used;
            let left = pes.len() - position;
            if left < room {
                // The last packet: stuffing in the adaptation field.
                let length = PACKET_SIZE - 4 - 1 - left;
                let mut field = adaptation.unwrap_or_default();
                if length > 0 && field.is_empty() {
                    field.push(0);
                }
                field.resize(length, 0xFF);
                adaptation = Some(field);
            }
            let take = left.min(room);
            self.packet(
                frame.pid,
                first,
                adaptation.as_deref(),
                &pes[position..position + take],
            );
            position += take;
        }
    }

    /// The segment's bytes.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// A PSI section in one packet (pointer field, table, CRC).
    fn section(&mut self, pid: u16, table_id: u8, body: &[u8]) {
        let length = u16::try_from(body.len() + 4).unwrap_or(0);
        let mut table = vec![table_id];
        table.extend_from_slice(&(0xB000 | length).to_be_bytes());
        table.extend_from_slice(body);
        table.extend_from_slice(&crc32_mpeg2(&table).to_be_bytes());
        let mut payload = vec![0];
        payload.extend_from_slice(&table);
        payload.resize(PACKET_SIZE - 4, 0xFF);
        self.packet(pid, true, None, &payload);
    }

    /// One TS packet: `adaptation` is the adaptation field's content after
    /// its length byte.
    fn packet(&mut self, pid: u16, unit_start: bool, adaptation: Option<&[u8]>, payload: &[u8]) {
        let counter = match self.counters.iter_mut().find(|(known, _)| *known == pid) {
            Some((_, counter)) => {
                let current = *counter;
                *counter = (current + 1) % 16;
                current
            }
            None => {
                self.counters.push((pid, 1));
                0
            }
        };
        let control = if adaptation.is_some() { 0x30 } else { 0x10 };
        self.bytes.push(0x47);
        self.bytes
            .extend_from_slice(&((u16::from(unit_start) << 14) | pid).to_be_bytes());
        self.bytes.push(control | counter);
        if let Some(field) = adaptation {
            self.bytes.push(u8::try_from(field.len()).unwrap_or(0));
            self.bytes.extend_from_slice(field);
        }
        self.bytes.extend_from_slice(payload);
    }
}

/// How far the PCR runs ahead of the decode time it accompanies (90 kHz).
const PCR_LEAD: u64 = 9000;

/// The PMT body after the section header.
fn program_map(streams: &[TsStream], pcr_pid: u16) -> Vec<u8> {
    let mut body = vec![0x00, 0x01, 0xC1, 0x00, 0x00];
    body.extend_from_slice(&(0xE000 | pcr_pid).to_be_bytes());
    body.extend_from_slice(&[0xF0, 0x00]); // no program descriptors
    for stream in streams {
        let mut descriptors = Vec::new();
        if let Some(language) = stream.language.as_deref().filter(|code| code.len() == 3) {
            descriptors.extend_from_slice(&[0x0A, 4]);
            descriptors.extend_from_slice(language.as_bytes());
            descriptors.push(0);
        }
        body.push(stream.stream_type);
        body.extend_from_slice(&(0xE000 | stream.pid).to_be_bytes());
        body.extend_from_slice(
            &(0xF000 | u16::try_from(descriptors.len()).unwrap_or(0)).to_be_bytes(),
        );
        body.extend_from_slice(&descriptors);
    }
    body
}

/// A PES packet for the frame (video with no length, as ffmpeg writes it).
fn pes(frame: &TsFrame<'_>) -> Vec<u8> {
    let with_dts = frame.dts != frame.pts;
    let header_length: u8 = if with_dts { 10 } else { 5 };
    let mut pes = vec![0, 0, 1, frame.stream_id];
    let length = 3 + usize::from(header_length) + frame.data.len();
    let declared = if frame.stream_id & 0xF0 == 0xE0 {
        0
    } else {
        u16::try_from(length).unwrap_or(0)
    };
    pes.extend_from_slice(&declared.to_be_bytes());
    pes.push(0x80);
    pes.push(if with_dts { 0xC0 } else { 0x80 });
    pes.push(header_length);
    pes.extend_from_slice(&timestamp(if with_dts { 3 } else { 2 }, frame.pts));
    if with_dts {
        pes.extend_from_slice(&timestamp(1, frame.dts));
    }
    pes.extend_from_slice(frame.data);
    pes
}

/// A 33-bit PES timestamp with its 4-bit prefix and marker bits.
fn timestamp(prefix: u8, time: u64) -> [u8; 5] {
    let time = time & 0x1_FFFF_FFFF;
    let byte = |value: u64| u8::try_from(value & 0xFF).unwrap_or(0);
    [
        (prefix << 4) | byte(((time >> 30) & 7) << 1) | 1,
        byte(time >> 22),
        byte(((time >> 15) & 0x7F) << 1) | 1,
        byte(time >> 7),
        byte((time & 0x7F) << 1) | 1,
    ]
}

/// A PCR (base only) as its 6 adaptation field bytes.
fn pcr(time: u64) -> [u8; 6] {
    let base = time & 0x1_FFFF_FFFF;
    let byte = |value: u64| u8::try_from(value & 0xFF).unwrap_or(0);
    [
        byte(base >> 25),
        byte(base >> 17),
        byte(base >> 9),
        byte(base >> 1),
        byte((base & 1) << 7) | 0x7E,
        0,
    ]
}

/// CRC-32/MPEG-2 (PSI sections).
fn crc32_mpeg2(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in data {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 == 0 {
                crc << 1
            } else {
                (crc << 1) ^ 0x04C1_1DB7
            };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::PACKET_SIZE;
    use super::TsFrame;
    use super::TsStream;
    use super::TsWriter;
    use super::crc32_mpeg2;

    #[test]
    fn pat_crc_as_ffmpeg_writes_it() {
        // ffmpeg's PAT for program 1 on PMT PID 0x1000.
        let table = [
            0x00, 0xB0, 0x0D, 0x00, 0x01, 0xC1, 0x00, 0x00, 0x00, 0x01, 0xF0, 0x00,
        ];
        assert_eq!(crc32_mpeg2(&table), 0x2AB1_04B2);
    }

    #[test]
    fn frames_fill_whole_packets() {
        let streams = [TsStream {
            pid: 0x100,
            stream_type: 0x1B,
            stream_id: 0xE0,
            language: None,
        }];
        let mut writer = TsWriter::new(&streams, 0x100, 3);
        for size in [0, 1, 150, 170, 183, 184, 400] {
            writer.frame(&TsFrame {
                pid: 0x100,
                stream_id: 0xE0,
                pts: 9000,
                dts: 6000,
                keyframe: size == 0,
                pcr: true,
                data: &vec![0xAB; size],
            });
        }
        let bytes = writer.into_bytes();
        assert_eq!(bytes.len() % PACKET_SIZE, 0, "whole packets");
        for packet in bytes.chunks(PACKET_SIZE) {
            assert_eq!(packet[0], 0x47, "sync byte");
        }
        assert_eq!(bytes[3] & 0x0F, 3, "PAT counter follows the segment");
    }
}
