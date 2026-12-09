//! Helpers shared by the jf-gpu integration tests.

use std::path::PathBuf;

use jf_gpu::GpuError;
use jf_gpu::VideoDevice;
use jf_gpu::VisibleRect;
use jf_gpu::h264::H264Picture;
use md5::Md5;

/// A file of the video fixtures (scripts/gen-video-fixtures.sh).
pub fn fixture(name: &str, extension: &str) -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("../../testdata/video");
    path.push(format!("{name}.{extension}"));
    path
}

/// The device, or `None` (after saying why) when this machine has no
/// Vulkan Video device and `JF_REQUIRE_GPU` is not set.
pub fn video_device() -> Option<VideoDevice> {
    match VideoDevice::open() {
        Ok(device) => Some(device),
        Err(error @ (GpuError::NoLoader(_) | GpuError::NoVideoDevice)) => {
            assert!(
                std::env::var_os("JF_REQUIRE_GPU").is_none(),
                "JF_REQUIRE_GPU is set, but: {error}"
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
