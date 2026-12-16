//! `AudioSampleEntry`: an MP4 audio sample entry for an audio stream read
//! from Matroska, as ffmpeg's mov muxer writes it in MP4 mode
//! (`mov_write_audio_tag`) less `btrt`.

use foxden_audio::AudioSpec;
use foxden_probe::StreamInfo;

use crate::ac3_config::Ac3Config;
use crate::box_writer::BoxWriter;
use crate::remux_error::RemuxError;

/// The `fLaC` marker before a Matroska FLAC track's metadata blocks.
const FLAC_MARKER: &[u8] = b"fLaC";
/// The size of a FLAC STREAMINFO block.
const FLAC_STREAMINFO_SIZE: usize = 34;
/// The size of an ALAC specific config.
const ALAC_CONFIG_SIZE: usize = 24;

/// An audio sample entry's contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSampleEntry {
    pub fourcc: [u8; 4],
    pub channels: u16,
    /// Bits per sample as the entry states it (16 but for FLAC and ALAC).
    pub sample_size: u16,
    /// Written as 16.16 when it fits 16 bits, else 0.
    pub sample_rate: u32,
    /// The codec configuration box: its type and payload.
    pub config_kind: [u8; 4],
    pub config: Vec<u8>,
}

impl AudioSampleEntry {
    /// The entry for a Matroska audio stream from its probe, `CodecPrivate`
    /// and, for AC-3 and E-AC-3, its first packet; `track_id` is the MP4
    /// track's id (in `esds`).
    ///
    /// # Errors
    /// The codec is not packaged natively, or its configuration is
    /// missing or invalid.
    pub fn from_matroska(
        stream: &StreamInfo,
        codec_private: &[u8],
        first_packet: Option<&[u8]>,
        track_id: u32,
    ) -> Result<Self, RemuxError> {
        let codec = stream.codec_name.as_deref().unwrap_or_default();
        let sample_rate: u32 = stream
            .sample_rate
            .as_deref()
            .and_then(|rate| rate.parse().ok())
            .unwrap_or(0);
        let bit_rate: u32 = stream
            .bit_rate
            .as_deref()
            .and_then(|rate| rate.parse().ok())
            .unwrap_or(0);
        let parts = EntryParts {
            codec,
            codec_private,
            first_packet,
            sample_rate,
            bit_rate,
            track_id,
        };
        let config = parts.config()?;
        Ok(Self {
            fourcc: config.fourcc,
            channels: stream
                .channels
                .and_then(|channels| u16::try_from(channels).ok())
                .unwrap_or(0),
            sample_size: config.sample_size,
            sample_rate: if codec == "opus" { 48_000 } else { sample_rate },
            config_kind: config.kind,
            config: config.payload,
        })
    }

    /// The entry for audio encoded here: `codec` (ffprobe name) with the
    /// encoder's setup bytes (AAC's AudioSpecificConfig, an `OpusHead`,
    /// or FLAC's `fLaC` and STREAMINFO).
    ///
    /// # Errors
    /// The codec is not packaged natively, or its setup is missing.
    pub fn for_encoded(
        codec: &str,
        spec: AudioSpec,
        extradata: &[u8],
        bit_rate: u32,
        track_id: u32,
    ) -> Result<Self, RemuxError> {
        let parts = EntryParts {
            codec,
            codec_private: extradata,
            first_packet: None,
            sample_rate: spec.sample_rate,
            bit_rate,
            track_id,
        };
        let config = parts.config()?;
        Ok(Self {
            fourcc: config.fourcc,
            channels: spec.channels,
            sample_size: config.sample_size,
            sample_rate: if codec == "opus" {
                48_000
            } else {
                spec.sample_rate
            },
            config_kind: config.kind,
            config: config.payload,
        })
    }

    /// The whole entry box.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut writer = BoxWriter::new();
        writer.open(&self.fourcc);
        writer.zeros(6);
        writer.u16(1); // data reference index
        writer.zeros(8); // version, revision, vendor
        writer.u16(self.channels);
        writer.u16(self.sample_size);
        writer.u32(0); // compression id, packet size
        let rate = u16::try_from(self.sample_rate).unwrap_or(0);
        writer.u32(u32::from(rate) << 16);
        writer.leaf(&self.config_kind, &self.config);
        writer.close();
        writer.into_bytes()
    }
}

/// What a stream's configuration box is made from.
struct EntryParts<'stream> {
    codec: &'stream str,
    codec_private: &'stream [u8],
    first_packet: Option<&'stream [u8]>,
    sample_rate: u32,
    bit_rate: u32,
    track_id: u32,
}

/// The entry's four-character code, its configuration box and its sample
/// size.
struct EntryConfig {
    fourcc: [u8; 4],
    kind: [u8; 4],
    payload: Vec<u8>,
    sample_size: u16,
}

impl EntryConfig {
    fn new(fourcc: &[u8; 4], kind: &[u8; 4], payload: Vec<u8>, sample_size: u16) -> Self {
        Self {
            fourcc: *fourcc,
            kind: *kind,
            payload,
            sample_size,
        }
    }
}

impl EntryParts<'_> {
    fn config(&self) -> Result<EntryConfig, RemuxError> {
        let private = self.codec_private;
        let missing = || RemuxError::MissingConfig(self.codec.to_owned());
        Ok(match self.codec {
            "aac" if !private.is_empty() => EntryConfig::new(
                b"mp4a",
                b"esds",
                esds(0x40, self.bit_rate, Some(private), self.track_id),
                16,
            ),
            "mp3" | "mp2" => {
                let object_type = if self.sample_rate > 24_000 {
                    0x6B
                } else {
                    0x69
                };
                EntryConfig::new(
                    b"mp4a",
                    b"esds",
                    esds(object_type, self.bit_rate, None, self.track_id),
                    16,
                )
            }
            "ac3" | "eac3" => {
                let packet = self.first_packet.ok_or_else(missing)?;
                let config = Ac3Config::from_packet(packet).ok_or_else(missing)?;
                if self.codec == "ac3" {
                    EntryConfig::new(b"ac-3", b"dac3", config.to_dac3().to_vec(), 16)
                } else {
                    EntryConfig::new(b"ec-3", b"dec3", config.to_dec3(), 16)
                }
            }
            "opus" => EntryConfig::new(
                b"Opus",
                b"dOps",
                opus_config(private).ok_or_else(missing)?,
                16,
            ),
            "flac" => {
                let streaminfo = flac_streaminfo(private).ok_or_else(missing)?;
                let bits = u16::from(((streaminfo[12] & 1) << 4) | (streaminfo[13] >> 4)) + 1;
                let mut config = vec![0, 0, 0, 0, 0x80, 0, 0, 34];
                config.extend_from_slice(streaminfo);
                EntryConfig::new(b"fLaC", b"dfLa", config, bits)
            }
            "alac" if private.len() >= ALAC_CONFIG_SIZE => {
                let mut config = vec![0; 4];
                config.extend_from_slice(&private[..ALAC_CONFIG_SIZE]);
                EntryConfig::new(b"alac", b"alac", config, u16::from(private[5]))
            }
            "aac" | "alac" => return Err(missing()),
            _ => return Err(RemuxError::UnsupportedCodec(self.codec.to_owned())),
        })
    }
}

/// An MPEG-4 descriptor header with ffmpeg's four-byte size.
fn descriptor(writer: &mut BoxWriter, tag: u8, size: u32) {
    writer.u8(tag);
    for shift in [21, 14, 7] {
        writer.u8(u8::try_from((size >> shift) & 0x7F).unwrap_or(0) | 0x80);
    }
    writer.u8(u8::try_from(size & 0x7F).unwrap_or(0));
}

/// The `esds` payload (`mov_write_esds_tag`) with the stream's bit rate
/// as average and maximum (ffmpeg's fallback when it cannot measure).
fn esds(object_type: u8, bit_rate: u32, specific: Option<&[u8]>, track_id: u32) -> Vec<u8> {
    let specific_length = specific.map_or(0, |data| 5 + u32::try_from(data.len()).unwrap_or(0));
    let mut writer = BoxWriter::new();
    writer.u32(0); // version and flags
    descriptor(&mut writer, 0x03, 3 + 5 + 13 + specific_length + 5 + 1);
    writer.u16(u16::try_from(track_id).unwrap_or(0));
    writer.u8(0);
    descriptor(&mut writer, 0x04, 13 + specific_length);
    writer.u8(object_type);
    writer.u8(0x15); // audio stream
    writer.zeros(3); // buffer size
    writer.u32(bit_rate);
    writer.u32(bit_rate);
    if let Some(data) = specific {
        descriptor(&mut writer, 0x05, u32::try_from(data.len()).unwrap_or(0));
        writer.bytes(data);
    }
    descriptor(&mut writer, 0x06, 1);
    writer.u8(0x02);
    writer.into_bytes()
}

/// The `dOps` payload from an `OpusHead` (little-endian fields turned
/// big-endian, `mov_write_dops_tag`).
fn opus_config(head: &[u8]) -> Option<Vec<u8>> {
    if head.len() < 19 || !head.starts_with(b"OpusHead") {
        return None;
    }
    let channels = head[9];
    let mapping = head[18];
    let mut config = vec![0, channels];
    config.extend_from_slice(&u16::from_le_bytes([head[10], head[11]]).to_be_bytes());
    config.extend_from_slice(
        &u32::from_le_bytes([head[12], head[13], head[14], head[15]]).to_be_bytes(),
    );
    config.extend_from_slice(&u16::from_le_bytes([head[16], head[17]]).to_be_bytes());
    config.push(mapping);
    if mapping != 0 {
        config.extend_from_slice(head.get(19..21 + usize::from(channels))?);
    }
    Some(config)
}

/// The STREAMINFO block of a Matroska FLAC `CodecPrivate` (`fLaC` and the
/// metadata blocks).
fn flac_streaminfo(private: &[u8]) -> Option<&[u8]> {
    let blocks = private.strip_prefix(FLAC_MARKER)?;
    let header = blocks.get(..4)?;
    let length =
        usize::from(header[1]) << 16 | usize::from(header[2]) << 8 | usize::from(header[3]);
    (header[0] & 0x7F == 0 && length == FLAC_STREAMINFO_SIZE)
        .then(|| blocks.get(4..4 + FLAC_STREAMINFO_SIZE))
        .flatten()
}
