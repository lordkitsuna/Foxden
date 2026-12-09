//! `EncodeSessionParameters`: the parameters object of an H.264 or HEVC
//! encode session, and the parameter set bytes the driver writes for it.

use vulkanalia::vk;

use crate::codec_profile::VideoCodec;
use crate::gpu_error::GpuError;
use crate::vulkan::h264_parameter_sets::H264ParameterSets;
use crate::vulkan::hevc_parameter_sets::HevcParameterSets;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_session::VideoSession;

/// The std parameter sets a session's parameters object holds.
#[derive(Clone, Copy)]
pub(crate) enum ParameterSets<'sets> {
    H264(&'sets H264ParameterSets),
    Hevc(&'sets HevcParameterSets),
}

pub(crate) struct EncodeSessionParameters<'device> {
    device: &'device VideoDevice,
    parameters: vk::VideoSessionParametersKHR,
    /// Whose sets `header` asks for.
    codec: VideoCodec,
}

impl<'device> EncodeSessionParameters<'device> {
    pub(crate) fn new(
        device: &'device VideoDevice,
        session: &VideoSession<'_>,
        sets: ParameterSets<'_>,
    ) -> Result<Self, GpuError> {
        let codec = match sets {
            ParameterSets::H264(_) => VideoCodec::H264,
            ParameterSets::Hevc(_) => VideoCodec::Hevc,
        };
        let parameters = match sets {
            ParameterSets::H264(sets) => {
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
                create(device, session, (&raw const h264).cast())?
            }
            ParameterSets::Hevc(sets) => {
                let add = vk::VideoEncodeH265SessionParametersAddInfoKHR {
                    std_vps_count: 1,
                    std_vp_ss: sets.vps(),
                    std_sps_count: 1,
                    std_sp_ss: sets.sps(),
                    std_pps_count: 1,
                    std_pp_ss: sets.pps(),
                    ..Default::default()
                };
                let h265 = vk::VideoEncodeH265SessionParametersCreateInfoKHR {
                    max_std_vps_count: 1,
                    max_std_sps_count: 1,
                    max_std_pps_count: 1,
                    parameters_add_info: &add,
                    ..Default::default()
                };
                create(device, session, (&raw const h265).cast())?
            }
        };
        Ok(Self {
            device,
            parameters,
            codec,
        })
    }

    pub(crate) fn handle(&self) -> vk::VideoSessionParametersKHR {
        self.parameters
    }

    /// The parameter set NAL units (H.264: SPS and PPS; HEVC: VPS, SPS
    /// and PPS) as the driver encodes them (Annex B, with start codes),
    /// which may differ from the sets asked for.
    pub(crate) fn header(&self) -> Result<Vec<u8>, GpuError> {
        use vulkanalia::vk::KhrVideoEncodeQueueExtensionDeviceCommands;

        let h264 = vk::VideoEncodeH264SessionParametersGetInfoKHR {
            write_std_sps: vk::TRUE,
            write_std_pps: vk::TRUE,
            std_sps_id: 0,
            std_pps_id: 0,
            ..Default::default()
        };
        let h265 = vk::VideoEncodeH265SessionParametersGetInfoKHR {
            write_std_vps: vk::TRUE,
            write_std_sps: vk::TRUE,
            write_std_pps: vk::TRUE,
            std_vps_id: 0,
            std_sps_id: 0,
            std_pps_id: 0,
            ..Default::default()
        };
        let info = vk::VideoEncodeSessionParametersGetInfoKHR {
            next: match self.codec {
                VideoCodec::H264 => (&raw const h264).cast(),
                VideoCodec::Hevc => (&raw const h265).cast(),
                VideoCodec::Av1 | VideoCodec::Vp9 => {
                    unreachable!("parameters are made for H.264 or HEVC")
                }
            },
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

/// A parameters object of `session`, its codec's create info at `codec`.
fn create(
    device: &VideoDevice,
    session: &VideoSession<'_>,
    codec: *const std::ffi::c_void,
) -> Result<vk::VideoSessionParametersKHR, GpuError> {
    use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

    let info = vk::VideoSessionParametersCreateInfoKHR {
        next: codec,
        video_session: session.session(),
        ..Default::default()
    };
    // SAFETY: the codec chain and the sets it points to (their own
    // pointers boxed) live for the call; the session is live.
    unsafe {
        device
            .device()
            .create_video_session_parameters_khr(&info, None)
    }
    .map_err(|code| GpuError::vulkan("vkCreateVideoSessionParametersKHR", code))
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
