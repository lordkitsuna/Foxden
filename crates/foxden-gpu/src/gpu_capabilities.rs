//! `GpuCapabilities`: the device the GPU pipeline uses and the profiles
//! it decodes and encodes, read once at startup.

use std::fmt;

use crate::codec_capability::CodecCapability;
use crate::codec_capability::Extent;
use crate::codec_profile::CodecDirection;
use crate::codec_profile::CodecProfile;

/// The chosen device and what its video queues can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuCapabilities {
    /// As the driver names it (`AMD Radeon 780M Graphics (RADV PHOENIX)`).
    pub device_name: String,
    /// The driver and its version (`radv Mesa 26.3.1`).
    pub driver: String,
    /// The queue family that decodes, if any.
    pub decode_queue_family: Option<u32>,
    /// The queue family that encodes, if any.
    pub encode_queue_family: Option<u32>,
    /// Why the device does not encode, when its driver is known to keep
    /// encoding back (Mesa's ANV).
    pub hidden_encoding: Option<&'static str>,
    /// Every supported profile and direction.
    pub codecs: Vec<CodecCapability>,
}

impl GpuCapabilities {
    /// The capability for `profile` in `direction`, if the device has it.
    #[must_use]
    pub fn find(
        &self,
        direction: CodecDirection,
        profile: CodecProfile,
    ) -> Option<&CodecCapability> {
        self.codecs
            .iter()
            .find(|codec| codec.direction == direction && codec.profile == profile)
    }

    /// Whether the device handles `profile` in `direction` at `extent`.
    #[must_use]
    pub fn supports(
        &self,
        direction: CodecDirection,
        profile: CodecProfile,
        extent: Extent,
    ) -> bool {
        self.find(direction, profile)
            .is_some_and(|codec| codec.fits(extent))
    }
}

impl fmt::Display for GpuCapabilities {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ({})", self.device_name, self.driver)?;
        for direction in [CodecDirection::Decode, CodecDirection::Encode] {
            let mut profiles = Vec::new();
            for codec in &self.codecs {
                if codec.direction == direction {
                    profiles.push(codec.profile.to_string());
                }
            }
            if profiles.is_empty() {
                profiles.push("none".to_owned());
            }
            write!(formatter, "; {direction}: {}", profiles.join(", "))?;
        }
        Ok(())
    }
}
