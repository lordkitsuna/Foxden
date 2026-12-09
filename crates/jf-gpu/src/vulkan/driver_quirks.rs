//! Known driver faults: codec profiles a driver offers but gets wrong.
//! The capabilities leave them out and the decoders decline them, so
//! those jobs stay with ffmpeg.

use vulkanalia::vk;

use crate::codec_profile::CodecDirection;
use crate::codec_profile::CodecProfile;

/// Why `driver` cannot be trusted with `profile` in `direction`, if it
/// cannot.
pub(crate) fn fault(
    driver: vk::DriverId,
    direction: CodecDirection,
    profile: CodecProfile,
) -> Option<&'static str> {
    match (driver, direction, profile) {
        // Mesa 26.3: every inter frame of 10-bit VP9 decodes wrong (about
        // 5 dB PSNR, ffmpeg's Vulkan decoder alike); key frames are right.
        (vk::DriverId::MESA_RADV, CodecDirection::Decode, CodecProfile::Vp9Profile2) => {
            Some("RADV decodes 10-bit VP9 inter frames wrong")
        }
        _ => None,
    }
}
