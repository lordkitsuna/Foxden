//! Video a driver keeps switched off. Mesa's ANV (Intel, Mesa 26.3)
//! offers Vulkan Video only when `ANV_DEBUG` names `video-decode` and
//! `video-encode`, and encodes only on GPUs up to Xe-HPG (the Arc
//! A-series). Without the switch the device has no video queue at all,
//! so the log says how to turn it on (docs/pitfalls.md).

use vulkanalia::vk;

/// What the server's environment needs for ANV's video.
const ANV_SWITCH: &str = "Mesa's ANV driver offers Vulkan Video only with \
    ANV_DEBUG=video-decode,video-encode in the server's environment";

/// Why `driver` shows no video decoding, when a switch turns it on.
pub(crate) fn hidden_decoding(driver: vk::DriverId) -> Option<&'static str> {
    let off = driver == vk::DriverId::INTEL_OPEN_SOURCE_MESA && !anv_switch("video-decode");
    off.then_some(ANV_SWITCH)
}

/// Why `driver` shows no video encoding, when the driver is known to
/// keep it back.
pub(crate) fn hidden_encoding(driver: vk::DriverId) -> Option<&'static str> {
    if driver != vk::DriverId::INTEL_OPEN_SOURCE_MESA {
        return None;
    }
    if anv_switch("video-encode") {
        Some("Mesa's ANV driver encodes video only on GPUs up to the Arc A-series (Xe-HPG)")
    } else {
        Some(ANV_SWITCH)
    }
}

/// Whether this process's `ANV_DEBUG` turns on `word`.
fn anv_switch(word: &str) -> bool {
    std::env::var("ANV_DEBUG").is_ok_and(|value| names(&value, word))
}

/// Whether the `ANV_DEBUG` value `value` names `word`, as Mesa reads it
/// (`parse_debug_string`: words split at commas, spaces and new lines;
/// `all` names every word).
fn names(value: &str, word: &str) -> bool {
    value
        .split([',', ' ', '\n'])
        .any(|named| named == word || named == "all")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anv_debug_is_read_as_mesa_reads_it() {
        assert!(names("video-decode,video-encode", "video-encode"));
        assert!(names("video-decode, video-encode", "video-decode"));
        assert!(names("all", "video-decode"));
        assert!(!names("video-decode", "video-encode"));
        assert!(!names("video", "video-decode"));
        assert!(!names("", "video-decode"));
    }

    #[test]
    fn only_anv_is_switched() {
        assert_eq!(hidden_decoding(vk::DriverId::MESA_RADV), None);
        assert_eq!(hidden_encoding(vk::DriverId::NVIDIA_PROPRIETARY), None);
    }
}
