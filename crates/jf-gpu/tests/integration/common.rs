//! Helpers shared by the jf-gpu integration tests.

use std::path::PathBuf;

use jf_gpu::GpuError;
use jf_gpu::VideoDevice;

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
