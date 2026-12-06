//! `Ac3Config`: the `dac3` and `dec3` payloads, from an AC-3 or E-AC-3
//! packet's frame headers as ffmpeg's mov muxer reads them
//! (`handle_eac3`, `mov_write_ac3_tag`, `mov_write_eac3_tag`): one
//! independent substream with its dependent ones.

/// Sample rates by `fscod` (`fscod2` for code 3).
const SAMPLE_RATES: [u32; 3] = [48_000, 44_100, 32_000];
/// AC-3 bit rates in kb/s by `frmsizecod / 2`.
const AC3_BIT_RATES: [u32; 19] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
];
/// Audio blocks per E-AC-3 frame by `numblkscod`.
const BLOCKS: [u32; 4] = [1, 2, 3, 6];

/// What the configuration boxes carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ac3Config {
    pub fscod: u8,
    pub bsid: u8,
    pub bsmod: u8,
    pub acmod: u8,
    pub lfeon: bool,
    /// AC-3: `frmsizecod / 2`.
    pub bit_rate_code: u8,
    /// kb/s of the independent frame.
    pub data_rate: u32,
    /// E-AC-3: dependent substreams and their channel locations.
    pub dependent_substreams: u8,
    pub channel_locations: u16,
}

/// Reads bits from a byte slice, most significant first.
struct Bits<'data> {
    data: &'data [u8],
    position: usize,
}

impl Bits<'_> {
    fn read(&mut self, count: usize) -> Option<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.data.get(self.position / 8)?;
            let bit = (byte >> (7 - self.position % 8)) & 1;
            value = (value << 1) | u32::from(bit);
            self.position += 1;
        }
        Some(value)
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.read(count).map(|_| ())
    }
}

impl Ac3Config {
    /// The configuration from the first frame (and, for E-AC-3, the
    /// dependent frames after it) in `packet`.
    #[must_use]
    pub fn from_packet(packet: &[u8]) -> Option<Self> {
        let bsid = (*packet.get(5)? >> 3) & 0x1F;
        if bsid <= 10 {
            return ac3(packet);
        }
        let (mut config, frame_size) = eac3(packet)?;
        let mut position = frame_size;
        while let Some(frame) = packet.get(position..).filter(|rest| rest.len() > 5) {
            let (map, size) = dependent_channels(frame)?;
            config.dependent_substreams += 1;
            config.channel_locations |= map;
            position += size;
        }
        Some(config)
    }

    /// The `dac3` payload.
    #[must_use]
    pub fn to_dac3(&self) -> [u8; 3] {
        let bits = (u32::from(self.fscod) << 22)
            | (u32::from(self.bsid) << 17)
            | (u32::from(self.bsmod) << 14)
            | (u32::from(self.acmod) << 11)
            | (u32::from(self.lfeon) << 10)
            | (u32::from(self.bit_rate_code) << 5);
        let bytes = bits.to_be_bytes();
        [bytes[1], bytes[2], bytes[3]]
    }

    /// The `dec3` payload (one independent substream).
    #[must_use]
    pub fn to_dec3(&self) -> Vec<u8> {
        let head = u16::try_from(self.data_rate.min(0x1FFF) << 3).unwrap_or(0);
        let mut payload = head.to_be_bytes().to_vec();
        // fscod 2, bsid 5, reserved 1, asvc 1, bsmod 3, acmod 3, lfeon 1,
        // reserved 3, num_dep_sub 4, then chan_loc 9 or reserved 1.
        let mut bits = (u64::from(self.fscod) << 22)
            | (u64::from(self.bsid) << 17)
            | (u64::from(self.bsmod) << 12)
            | (u64::from(self.acmod) << 9)
            | (u64::from(self.lfeon) << 8)
            | (u64::from(self.dependent_substreams & 0x0F) << 1);
        if self.dependent_substreams == 0 {
            payload.extend_from_slice(&bits.to_be_bytes()[5..]);
        } else {
            bits = (bits >> 1 << 9) | u64::from(self.channel_locations & 0x1FF);
            payload.extend_from_slice(&bits.to_be_bytes()[4..]);
        }
        payload
    }
}

/// An AC-3 frame's header.
fn ac3(frame: &[u8]) -> Option<Ac3Config> {
    let mut bits = Bits {
        data: frame.get(4..)?,
        position: 0,
    };
    let fscod = bits.read(2)?;
    let frmsizecod = bits.read(6)?;
    let bsid = bits.read(5)?;
    let bsmod = bits.read(3)?;
    let acmod = bits.read(3)?;
    if acmod & 1 == 1 && acmod != 1 {
        bits.skip(2)?;
    }
    if acmod & 4 == 4 {
        bits.skip(2)?;
    }
    if acmod == 2 {
        bits.skip(2)?;
    }
    let lfeon = bits.read(1)? == 1;
    let bit_rate_code = u8::try_from(frmsizecod >> 1).ok()?;
    Some(Ac3Config {
        fscod: u8::try_from(fscod).ok()?,
        bsid: u8::try_from(bsid).ok()?,
        bsmod: u8::try_from(bsmod).ok()?,
        acmod: u8::try_from(acmod).ok()?,
        lfeon,
        bit_rate_code,
        data_rate: *AC3_BIT_RATES.get(usize::from(bit_rate_code))?,
        dependent_substreams: 0,
        channel_locations: 0,
    })
}

/// An independent E-AC-3 frame's header and its size in bytes.
fn eac3(frame: &[u8]) -> Option<(Ac3Config, usize)> {
    let mut bits = Bits {
        data: frame.get(2..)?,
        position: 0,
    };
    bits.skip(2 + 3)?; // strmtyp, substreamid
    let size = usize::try_from(bits.read(11)? + 1).ok()? * 2;
    let fscod = bits.read(2)?;
    let (sample_rate, blocks) = if fscod == 3 {
        let half = bits.read(2)?;
        (SAMPLE_RATES.get(usize::try_from(half).ok()?)? / 2, 6)
    } else {
        let code = bits.read(2)?;
        (
            SAMPLE_RATES[usize::try_from(fscod).ok()?],
            BLOCKS[usize::try_from(code).ok()?],
        )
    };
    let acmod = bits.read(3)?;
    let lfeon = bits.read(1)? == 1;
    let bsid = bits.read(5)?;
    let bit_rate =
        8 * u64::try_from(size).ok()? * u64::from(sample_rate) / (u64::from(blocks) * 256);
    let config = Ac3Config {
        fscod: u8::try_from(fscod).ok()?,
        bsid: u8::try_from(bsid).ok()?,
        bsmod: 0,
        acmod: u8::try_from(acmod).ok()?,
        lfeon,
        bit_rate_code: 0,
        data_rate: u32::try_from(bit_rate / 1000).ok()?,
        dependent_substreams: 0,
        channel_locations: 0,
    };
    Some((config, size))
}

/// A dependent frame's channel locations (`chanmap` bits 15..11, else
/// its `acmod`) and its size; `None` for any other frame.
fn dependent_channels(frame: &[u8]) -> Option<(u16, usize)> {
    let mut bits = Bits {
        data: frame.get(2..)?,
        position: 0,
    };
    if bits.read(2)? != 1 {
        return None;
    }
    bits.skip(3)?;
    let size = usize::try_from(bits.read(11)? + 1).ok()? * 2;
    bits.skip(2 + 2)?; // fscod, then fscod2 or numblkscod
    let acmod = bits.read(3)?;
    bits.skip(1 + 5)?; // lfeon, bsid
    for _ in 0..if acmod == 0 { 2 } else { 1 } {
        bits.skip(5)?;
        if bits.read(1)? == 1 {
            bits.skip(8)?;
        }
    }
    let map = if bits.read(1)? == 1 {
        u16::try_from((bits.read(16)? >> 5) & 0x1F).ok()?
    } else {
        u16::try_from(acmod).ok()?
    };
    Some((map, size))
}

#[cfg(test)]
mod tests {
    use super::Ac3Config;

    /// The dac3 ffmpeg writes for `ac3_51.mkv` and `hevc_ac3_flac.mkv`.
    #[test]
    fn dac3_payloads() {
        let five_one = Ac3Config {
            fscod: 0,
            bsid: 8,
            bsmod: 0,
            acmod: 7,
            lfeon: true,
            bit_rate_code: 10,
            data_rate: 192,
            dependent_substreams: 0,
            channel_locations: 0,
        };
        assert_eq!(five_one.to_dac3(), [0x10, 0x3d, 0x40]);
    }

    /// The dec3 ffmpeg writes for `eac3_stereo.mka`: 96 kb/s, stereo.
    #[test]
    fn dec3_payload() {
        let stereo = Ac3Config {
            fscod: 0,
            bsid: 16,
            bsmod: 0,
            acmod: 2,
            lfeon: false,
            bit_rate_code: 0,
            data_rate: 96,
            dependent_substreams: 0,
            channel_locations: 0,
        };
        assert_eq!(stereo.to_dec3(), [0x03, 0x00, 0x20, 0x04, 0x00]);
    }
}
