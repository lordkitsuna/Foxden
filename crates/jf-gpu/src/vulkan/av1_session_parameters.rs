//! `Av1SessionParameters`: a video session parameters object holding an
//! AV1 sequence header.

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::std_av1_sequence::StdAv1Sequence;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_session::VideoSession;

/// A video session parameters object holding one sequence header (AV1
/// parameters objects hold exactly one).
pub(crate) struct Av1SessionParameters<'device> {
    device: &'device VideoDevice,
    parameters: vk::VideoSessionParametersKHR,
}

impl<'device> Av1SessionParameters<'device> {
    pub(crate) fn new(
        device: &'device VideoDevice,
        session: &VideoSession<'_>,
        sequence: &StdAv1Sequence,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        let av1 = vk::VideoDecodeAV1SessionParametersCreateInfoKHR {
            std_sequence_header: sequence.std(),
            ..Default::default()
        };
        let info = vk::VideoSessionParametersCreateInfoKHR {
            next: (&raw const av1).cast(),
            video_session: session.session(),
            ..Default::default()
        };
        // SAFETY: the chain and the std structures (whose own pointers go
        // into the boxes of `sequence`) live for the call; the session is
        // live.
        let parameters = unsafe {
            device
                .device()
                .create_video_session_parameters_khr(&info, None)
        }
        .map_err(|code| GpuError::vulkan("vkCreateVideoSessionParametersKHR", code))?;
        Ok(Self { device, parameters })
    }

    pub(crate) fn handle(&self) -> vk::VideoSessionParametersKHR {
        self.parameters
    }
}

impl Drop for Av1SessionParameters<'_> {
    fn drop(&mut self) {
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        // SAFETY: every decode using it was waited for.
        unsafe {
            self.device
                .device()
                .destroy_video_session_parameters_khr(self.parameters, None);
        }
    }
}
