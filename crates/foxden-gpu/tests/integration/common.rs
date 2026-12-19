//! Helpers shared by the foxden-gpu integration tests.

use std::path::PathBuf;

use foxden_gpu::GpuError;
use foxden_gpu::VideoDevice;
use foxden_gpu::VisibleRect;
use foxden_gpu::h264::H264Picture;
use md5::Md5;

/// A file of the video fixtures (scripts/gen-video-fixtures.sh).
pub fn fixture(name: &str, extension: &str) -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("../../testdata/video");
    path.push(format!("{name}.{extension}"));
    path
}

/// The device, or `None` (after saying why) when this machine has no
/// Vulkan Video device and `FOXDEN_REQUIRE_GPU` is not set.
pub fn video_device() -> Option<VideoDevice> {
    match VideoDevice::open() {
        Ok(device) => Some(device),
        Err(
            error @ (GpuError::NoLoader(_)
            | GpuError::NoVideoDevice
            | GpuError::VideoSwitchedOff { .. }),
        ) => {
            assert!(
                std::env::var_os("FOXDEN_REQUIRE_GPU").is_none(),
                "FOXDEN_REQUIRE_GPU is set, but: {error}"
            );
            eprintln!("skipped: {error}");
            None
        }
        Err(error) => panic!("opening the device failed: {error}"),
    }
}

/// The part of `picture` its SPS shows.
pub fn visible_rect(picture: &H264Picture) -> VisibleRect {
    let rectangle = picture.sps().visible_rectangle();
    VisibleRect {
        left: rectangle.min.x,
        top: rectangle.min.y,
        width: rectangle.max.x - rectangle.min.x,
        height: rectangle.max.y - rectangle.min.y,
    }
}

/// The MD5s of ffmpeg's output frames, in output order.
pub fn frame_checksums(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(fixture(name, "framemd5")).expect("fixture md5");
    let mut checksums = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        let checksum = line.rsplit(',').next().expect("a checksum column");
        checksums.push(checksum.trim().to_owned());
    }
    checksums
}

/// The MD5 of `bytes` in lowercase hex, as ffmpeg's framemd5 prints it.
pub fn md5_hex(bytes: &[u8]) -> String {
    use md5::Digest;

    let bytes = Md5::digest(bytes);
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

/// A NAL unit of an Annex B stream.
#[derive(Debug, Clone, Copy)]
pub struct NalUnit {
    /// Where it starts, after its start code.
    pub start: usize,
    /// `nal_unit_type`.
    pub kind: u8,
}

/// Each NAL unit of `data`.
pub fn nal_units(data: &[u8]) -> Vec<NalUnit> {
    let mut units = Vec::new();
    let mut index = 0;
    while index + 4 <= data.len() {
        if data[index..index + 3] == [0, 0, 1] {
            units.push(NalUnit {
                start: index + 3,
                kind: (data[index + 3] >> 1) & 0x3F,
            });
            index += 3;
        } else {
            index += 1;
        }
    }
    units
}

/// An HEVC stream's parameter sets, then the stream from its second
/// CRA picture on (each picture one slice segment), as a segment cut at
/// a keyframe would start.
pub fn cut_at_second_cra(data: &[u8]) -> Vec<u8> {
    /// `nal_unit_type` of a CRA picture.
    const CRA: u8 = 21;
    let units = nal_units(data);
    let first_slice = units
        .iter()
        .find(|unit| unit.kind < 32)
        .expect("a slice")
        .start;
    let cra = units
        .iter()
        .filter(|unit| unit.kind == CRA)
        .nth(1)
        .expect("a CRA picture after the first")
        .start;
    let mut cut = data[..first_slice - 3].to_vec();
    cut.extend_from_slice(&data[cra - 3..]);
    cut
}

/// One OBU of an AV1 stream with size fields.
pub struct Obu {
    pub start: usize,
    pub end: usize,
    /// `obu_type`.
    pub kind: u8,
}

/// Each OBU of `data`, an AV1 stream in the low overhead format whose
/// OBUs all have size fields.
pub fn obus(data: &[u8]) -> Vec<Obu> {
    let mut obus = Vec::new();
    let mut index = 0;
    while index < data.len() {
        let header = data[index];
        let mut position = index + 1 + usize::from(header & 0x04 != 0);
        let mut size = 0;
        let mut shift = 0;
        loop {
            let byte = data[position];
            position += 1;
            size |= usize::from(byte & 0x7F) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                break;
            }
        }
        obus.push(Obu {
            start: index,
            end: position + size,
            kind: (header >> 3) & 0x0F,
        });
        index = position + size;
    }
    obus
}

/// An AV1 stream cut into its temporal units, each starting at its
/// temporal delimiter.
pub fn temporal_units(data: &[u8]) -> Vec<&[u8]> {
    /// `OBU_TEMPORAL_DELIMITER`.
    const TEMPORAL_DELIMITER: u8 = 2;
    let starts: Vec<usize> = obus(data)
        .into_iter()
        .filter(|obu| obu.kind == TEMPORAL_DELIMITER)
        .map(|obu| obu.start)
        .collect();
    let mut units = Vec::with_capacity(starts.len());
    for (index, start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(data.len());
        units.push(&data[*start..end]);
    }
    units
}

/// The fixture's packet timestamps, in decode order.
pub fn packet_timestamps(name: &str) -> Vec<i64> {
    let text = std::fs::read_to_string(fixture(name, "pts.txt")).expect("fixture pts");
    let mut timestamps = Vec::new();
    for line in text.lines() {
        let value: i64 = line.trim().parse().expect("a pts");
        timestamps.push(value);
    }
    timestamps
}

/// One packet of an IVF file.
pub struct IvfPacket {
    pub timestamp: u64,
    pub data: Vec<u8>,
}

/// The packets of the fixture `name.ivf` (a 32-byte file header, then
/// each packet's size and timestamp, little-endian, before its data).
pub fn ivf_packets(name: &str) -> Vec<IvfPacket> {
    let data = std::fs::read(fixture(name, "ivf")).expect("fixture stream");
    assert_eq!(&data[..4], b"DKIF", "{name}: an IVF file");
    let mut packets = Vec::new();
    let mut position = 32;
    while position < data.len() {
        let size = u32::from_le_bytes(data[position..position + 4].try_into().expect("4 bytes"));
        let timestamp = u64::from_le_bytes(
            data[position + 4..position + 12]
                .try_into()
                .expect("8 bytes"),
        );
        let start = position + 12;
        let end = start + usize::try_from(size).expect("a size");
        packets.push(IvfPacket {
            timestamp,
            data: data[start..end].to_vec(),
        });
        position = end;
    }
    packets
}
