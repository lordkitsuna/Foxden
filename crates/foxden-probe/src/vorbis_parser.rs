//! `VorbisParser`: Vorbis packet durations from the identification and
//! setup headers (`av_vorbis_parse`), which Ogg timing needs.

/// The block sizes and modes of a Vorbis stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VorbisParser {
    block_sizes: [i32; 2],
    /// Whether each mode uses the long block.
    mode_long: Vec<bool>,
    mode_mask: u8,
    previous_mask: u8,
    previous_block: i32,
}

impl VorbisParser {
    /// From the identification (type 1) and setup (type 5) header packets;
    /// `None` when either is invalid or the modes cannot be found.
    #[must_use]
    pub fn new(identification: &[u8], setup: &[u8]) -> Option<Self> {
        if identification.len() < 30
            || identification[0] != 1
            || &identification[1..7] != b"vorbis"
            || identification[29] & 1 == 0
        {
            return None;
        }
        let block_sizes = [
            1 << (identification[28] & 0xF),
            1 << (identification[28] >> 4),
        ];
        let mode_long = setup_modes(setup)?;
        let mode_count = u32::try_from(mode_long.len()).ok()?;
        let log2 = (mode_count - 1).checked_ilog2().unwrap_or(0);
        let mode_mask = u8::try_from(((1_u32 << (log2 + 1)) - 1) << 1).ok()?;
        let mut parser = Self {
            block_sizes,
            mode_long,
            mode_mask,
            previous_mask: (mode_mask | 1) + 1,
            previous_block: 0,
        };
        parser.previous_block = parser.block_sizes[usize::from(parser.mode_long[0])];
        Some(parser)
    }

    /// `av_vorbis_parse_reset`.
    pub fn reset(&mut self) {
        self.previous_block = self.block_sizes[0];
    }

    /// `av_vorbis_parse_frame_flags`: a packet's duration in samples; 0
    /// for header packets, `None` for an invalid packet.
    pub fn duration(&mut self, packet: &[u8]) -> Option<i32> {
        let Some(&first) = packet.first() else {
            return Some(0);
        };
        if first & 1 != 0 {
            return matches!(first, 1 | 3 | 5).then_some(0);
        }
        let mode = if self.mode_long.len() == 1 {
            0
        } else {
            usize::from((first & self.mode_mask) >> 1)
        };
        let long = *self.mode_long.get(mode)?;
        let previous = if long {
            self.block_sizes[usize::from(first & self.previous_mask != 0)]
        } else {
            self.previous_block
        };
        let current = self.block_sizes[usize::from(long)];
        self.previous_block = current;
        Some((previous + current) >> 2)
    }
}

/// The modes' block flags, found by reading the setup header backwards from
/// its framing bit (`parse_setup_header`).
fn setup_modes(setup: &[u8]) -> Option<Vec<bool>> {
    if setup.len() < 7 || setup[0] != 5 || &setup[1..7] != b"vorbis" {
        return None;
    }
    let reversed: Vec<u8> = setup.iter().rev().copied().collect();
    let mut bits = BitReader::new(&reversed);
    let mut framing = None;
    while bits.left() > 97 {
        if bits.read(1)? == 1 {
            framing = Some(bits.position);
            break;
        }
    }
    let framing = framing?;
    let mut mode_count = 0;
    let mut found = None;
    while bits.left() >= 97 {
        if bits.read(8)? > 63 || bits.read(16)? != 0 || bits.read(16)? != 0 {
            break;
        }
        bits.read(1)?;
        mode_count += 1;
        if mode_count > 64 {
            break;
        }
        let mut peek = bits.clone();
        if peek.read(6)? + 1 == mode_count {
            found = Some(mode_count);
        }
    }
    let mode_count = usize::try_from(found?).ok()?;
    if mode_count > 63 {
        return None;
    }
    let mut bits = BitReader::new(&reversed);
    bits.position = framing;
    let mut modes = vec![false; mode_count];
    for index in (0..mode_count).rev() {
        bits.skip(40);
        modes[index] = bits.read(1)? == 1;
    }
    Some(modes)
}

/// Most-significant-bit-first reader (`GetBitContext`).
#[derive(Debug, Clone)]
struct BitReader<'data> {
    data: &'data [u8],
    position: usize,
}

impl<'data> BitReader<'data> {
    fn new(data: &'data [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn left(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.position)
    }

    fn skip(&mut self, count: usize) {
        self.position += count;
    }

    fn read(&mut self, count: usize) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = *self.data.get(self.position / 8)?;
            let bit = (byte >> (7 - self.position % 8)) & 1;
            value = (value << 1) | u32::from(bit);
            self.position += 1;
        }
        Some(value)
    }
}

/// `opus_duration`: an Opus packet's duration in 48 kHz samples, from its
/// TOC byte.
#[must_use]
pub fn opus_duration(packet: &[u8]) -> Option<u32> {
    let toc = u32::from(*packet.first()?);
    let config = toc >> 3;
    let frame_size = if config < 12 {
        (960 * (config & 3)).max(480)
    } else if config < 16 {
        480 << (config & 1)
    } else {
        120 << (config & 3)
    };
    let frames = match toc & 3 {
        0 => 1,
        3 => u32::from(*packet.get(1)? & 0x3F),
        _ => 2,
    };
    Some(frame_size * frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opus_tocs() {
        // Config 31 (CELT FB 20 ms), one frame.
        assert_eq!(opus_duration(&[31 << 3]), Some(960));
        // Config 15 (Hybrid FB 20 ms), two frames.
        assert_eq!(opus_duration(&[(15 << 3) | 1]), Some(1920));
        // Code 3 with 3 frames of SILK 60 ms.
        assert_eq!(opus_duration(&[(3 << 3) | 3, 3]), Some(8640));
        assert_eq!(opus_duration(&[]), None);
    }
}
