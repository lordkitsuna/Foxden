//! `H265SessionParameters`: a video session parameters object holding
//! the HEVC parameter sets in use.

use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::gpu_error::GpuError;
use crate::vulkan::std_h265_pps::StdH265Pps;
use crate::vulkan::std_h265_sps::StdH265Sps;
use crate::vulkan::std_h265_vps::StdH265Vps;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_session::VideoSession;

/// The parameter sets one parameters object is made from.
pub(crate) struct H265ParameterSets<'sets> {
    pub(crate) video: &'sets [StdH265Vps],
    pub(crate) sequence: &'sets [StdH265Sps],
    pub(crate) picture: &'sets [StdH265Pps],
}

/// A video session parameters object holding VPSs, SPSs and PPSs.
pub(crate) struct H265SessionParameters<'device> {
    device: &'device VideoDevice,
    parameters: vk::VideoSessionParametersKHR,
}

impl<'device> H265SessionParameters<'device> {
    pub(crate) fn new(
        device: &'device VideoDevice,
        session: &VideoSession<'_>,
        sets: &H265ParameterSets<'_>,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        let video: Vec<video::StdVideoH265VideoParameterSet> =
            sets.video.iter().map(|vps| *vps.std()).collect();
        let sequence: Vec<video::StdVideoH265SequenceParameterSet> =
            sets.sequence.iter().map(|sps| *sps.std()).collect();
        let picture: Vec<video::StdVideoH265PictureParameterSet> =
            sets.picture.iter().map(|pps| *pps.std()).collect();
        let add = vk::VideoDecodeH265SessionParametersAddInfoKHR {
            std_vps_count: u32::try_from(video.len()).expect("at most 16 VPSs"),
            std_vp_ss: video.as_ptr(),
            std_sps_count: u32::try_from(sequence.len()).expect("at most 16 SPSs"),
            std_sp_ss: sequence.as_ptr(),
            std_pps_count: u32::try_from(picture.len()).expect("at most 64 PPSs"),
            std_pp_ss: picture.as_ptr(),
            ..Default::default()
        };
        let h265 = vk::VideoDecodeH265SessionParametersCreateInfoKHR {
            max_std_vps_count: add.std_vps_count,
            max_std_sps_count: add.std_sps_count,
            max_std_pps_count: add.std_pps_count,
            parameters_add_info: &add,
            ..Default::default()
        };
        let info = vk::VideoSessionParametersCreateInfoKHR {
            next: (&raw const h265).cast(),
            video_session: session.session(),
            ..Default::default()
        };
        // SAFETY: the chain and the std structures (whose own pointers go
        // into the boxes of `sets`) live for the call; the session is live.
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

impl Drop for H265SessionParameters<'_> {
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
