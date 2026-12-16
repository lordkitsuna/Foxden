//! `SessionParameters`: a video session parameters object holding the
//! H.264 parameter sets in use.

use std::collections::BTreeMap;
use std::rc::Rc;

use cros_codecs::codec::h264::parser::Pps;
use cros_codecs::codec::h264::parser::Sps;
use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::gpu_error::GpuError;
use crate::vulkan::std_pps::StdPps;
use crate::vulkan::std_sps::StdSps;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_session::VideoSession;

/// A video session parameters object holding a set of SPSs and PPSs.
pub(crate) struct SessionParameters<'device> {
    device: &'device VideoDevice,
    parameters: vk::VideoSessionParametersKHR,
}

impl<'device> SessionParameters<'device> {
    pub(crate) fn new(
        device: &'device VideoDevice,
        session: &VideoSession<'_>,
        sequence_sets: &BTreeMap<u8, Rc<Sps>>,
        picture_sets: &BTreeMap<u8, Rc<Pps>>,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        let std_sequence: Vec<StdSps> =
            sequence_sets.values().map(|sps| StdSps::new(sps)).collect();
        let std_picture: Vec<StdPps> = picture_sets.values().map(|pps| StdPps::new(pps)).collect();
        let sequence: Vec<video::StdVideoH264SequenceParameterSet> =
            std_sequence.iter().map(|sps| *sps.std()).collect();
        let picture: Vec<video::StdVideoH264PictureParameterSet> =
            std_picture.iter().map(|pps| *pps.std()).collect();
        let add = vk::VideoDecodeH264SessionParametersAddInfoKHR {
            std_sps_count: u32::try_from(sequence.len()).expect("at most 32 SPSs"),
            std_sp_ss: sequence.as_ptr(),
            std_pps_count: u32::try_from(picture.len()).expect("at most 256 PPSs"),
            std_pp_ss: picture.as_ptr(),
            ..Default::default()
        };
        let h264 = vk::VideoDecodeH264SessionParametersCreateInfoKHR {
            max_std_sps_count: add.std_sps_count,
            max_std_pps_count: add.std_pps_count,
            parameters_add_info: &add,
            ..Default::default()
        };
        let info = vk::VideoSessionParametersCreateInfoKHR {
            next: (&raw const h264).cast(),
            video_session: session.session(),
            ..Default::default()
        };
        // SAFETY: the chain and the std structures (whose own pointers go
        // into the boxed lists of `std_sequence`/`std_picture`) live for
        // the call; the session is live.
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

impl Drop for SessionParameters<'_> {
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
