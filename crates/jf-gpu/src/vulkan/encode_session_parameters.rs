//! `EncodeSessionParameters`: the parameters object of an H.264 encode
//! session, and the SPS and PPS bytes the driver writes for it.

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::encode_parameter_sets::EncodeParameterSets;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_session::VideoSession;

pub(crate) struct EncodeSessionParameters<'device> {
    device: &'device VideoDevice,
    parameters: vk::VideoSessionParametersKHR,
}

impl<'device> EncodeSessionParameters<'device> {
    pub(crate) fn new(
        device: &'device VideoDevice,
        session: &VideoSession<'_>,
        sets: &EncodeParameterSets,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        let add = vk::VideoEncodeH264SessionParametersAddInfoKHR {
            std_sps_count: 1,
            std_sp_ss: sets.sps(),
            std_pps_count: 1,
            std_pp_ss: sets.pps(),
            ..Default::default()
        };
        let h264 = vk::VideoEncodeH264SessionParametersCreateInfoKHR {
            max_std_sps_count: 1,
            max_std_pps_count: 1,
            parameters_add_info: &add,
            ..Default::default()
        };
        let info = vk::VideoSessionParametersCreateInfoKHR {
            next: (&raw const h264).cast(),
            video_session: session.session(),
            ..Default::default()
        };
        // SAFETY: the chain and the sets (whose VUI pointer is boxed in
        // `sets`) live for the call; the session is live.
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

    /// The SPS and PPS NAL units as the driver encodes them (Annex B,
    /// with start codes), which may differ from the sets asked for.
    pub(crate) fn header(&self) -> Result<Vec<u8>, GpuError> {
        use vulkanalia::vk::KhrVideoEncodeQueueExtensionDeviceCommands;

        let h264 = vk::VideoEncodeH264SessionParametersGetInfoKHR {
            write_std_sps: vk::TRUE,
            write_std_pps: vk::TRUE,
            std_sps_id: 0,
            std_pps_id: 0,
            ..Default::default()
        };
        let info = vk::VideoEncodeSessionParametersGetInfoKHR {
            next: (&raw const h264).cast(),
            video_session_parameters: self.parameters,
            ..Default::default()
        };
        // SAFETY: the parameters object is live; `info` and its chain
        // live for the call.
        unsafe {
            self.device
                .device()
                .get_encoded_video_session_parameters_khr(&info, None)
        }
        .map_err(|code| GpuError::vulkan("vkGetEncodedVideoSessionParametersKHR", code))
    }
}

impl Drop for EncodeSessionParameters<'_> {
    fn drop(&mut self) {
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        // SAFETY: every encode using it was waited for.
        unsafe {
            self.device
                .device()
                .destroy_video_session_parameters_khr(self.parameters, None);
        }
    }
}
