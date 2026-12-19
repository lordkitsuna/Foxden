//! Video a driver keeps switched off. Mesa's ANV (Intel, Mesa 26.3)
//! offers Vulkan Video only when `ANV_DEBUG` names `video-decode` and
//! `video-encode`, and encodes only on GPUs up to Xe-HPG (the Arc
//! A-series). Without the switch the device has no video queue at all,
//! so the log says how to turn it on (`anv_debug`, docs/pitfalls.md).

use vulkanalia::vk;

use crate::anv_debug;

/// What the server's environment needs for ANV's video.
const ANV_SWITCH: &str = "Mesa's ANV driver offers Vulkan Video only with \
    ANV_DEBUG=video-decode,video-encode: turn on IntelVulkanVideo in transcoding.toml \
    and restart, or set it in the server's environment";

/// Why `driver` shows no video decoding, when a switch turns it on.
pub(crate) fn hidden_decoding(driver: vk::DriverId) -> Option<&'static str> {
    let off =
        driver == vk::DriverId::INTEL_OPEN_SOURCE_MESA && !anv_debug::switched_on("video-decode");
    off.then_some(ANV_SWITCH)
}

/// Why `driver` shows no video encoding, when the driver is known to
/// keep it back.
pub(crate) fn hidden_encoding(driver: vk::DriverId) -> Option<&'static str> {
    if driver != vk::DriverId::INTEL_OPEN_SOURCE_MESA {
        return None;
    }
    if anv_debug::switched_on("video-encode") {
        Some("Mesa's ANV driver encodes video only on GPUs up to the Arc A-series (Xe-HPG)")
    } else {
        Some(ANV_SWITCH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_anv_is_switched() {
        assert_eq!(hidden_decoding(vk::DriverId::MESA_RADV), None);
        assert_eq!(hidden_encoding(vk::DriverId::NVIDIA_PROPRIETARY), None);
    }
}
