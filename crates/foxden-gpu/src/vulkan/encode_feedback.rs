//! `EncodeFeedback`: a one-query pool telling where an encode wrote its
//! bitstream, how much, and whether it succeeded.

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::video_device::VideoDevice;

/// Where one encode's bytes are in the bitstream buffer.
#[derive(Debug)]
pub(crate) struct EncodedRange {
    pub(crate) offset: usize,
    pub(crate) size: usize,
}

/// What the query reports (the device must support both).
pub(crate) const FLAGS: vk::VideoEncodeFeedbackFlagsKHR =
    vk::VideoEncodeFeedbackFlagsKHR::from_bits_truncate(
        vk::VideoEncodeFeedbackFlagsKHR::BITSTREAM_BUFFER_OFFSET.bits()
            | vk::VideoEncodeFeedbackFlagsKHR::BITSTREAM_BYTES_WRITTEN.bits(),
    );

pub(crate) struct EncodeFeedback<'device> {
    device: &'device VideoDevice,
    pool: vk::QueryPool,
}

impl<'device> EncodeFeedback<'device> {
    /// A pool for the session's `profile`.
    pub(crate) fn new(
        device: &'device VideoDevice,
        profile: &vk::VideoProfileInfoKHR,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::DeviceV1_0;

        let feedback = vk::QueryPoolVideoEncodeFeedbackCreateInfoKHR {
            next: (&raw const *profile).cast(),
            encode_feedback_flags: FLAGS,
            ..Default::default()
        };
        let info = vk::QueryPoolCreateInfo {
            next: (&raw const feedback).cast(),
            query_type: vk::QueryType::VIDEO_ENCODE_FEEDBACK_KHR,
            query_count: 1,
            ..Default::default()
        };
        // SAFETY: the chain (feedback → profile → codec profile) lives for
        // the call.
        let pool = unsafe { device.device().create_query_pool(&info, None) }
            .map_err(|code| GpuError::vulkan("vkCreateQueryPool", code))?;
        Ok(Self { device, pool })
    }

    pub(crate) fn pool(&self) -> vk::QueryPool {
        self.pool
    }

    /// The last encode's range, once the GPU is done with it.
    pub(crate) fn result(&self) -> Result<EncodedRange, GpuError> {
        use vulkanalia::vk::DeviceV1_0;

        // Offset, bytes written, then the status: 32-bit values, which
        // Vulkan writes to a 4-byte aligned address.
        #[repr(C, align(4))]
        struct Results([u8; 12]);
        let mut results = Results([0; 12]);
        // SAFETY: the query was reset, begun and ended around one encode
        // that was submitted; WAIT blocks until it is available.
        unsafe {
            self.device.device().get_query_pool_results(
                self.pool,
                0,
                1,
                &mut results.0,
                12,
                vk::QueryResultFlags::WAIT | vk::QueryResultFlags::WITH_STATUS_KHR,
            )
        }
        .map_err(|code| GpuError::vulkan("vkGetQueryPoolResults", code))?;
        let value = |index: usize| {
            let bytes: [u8; 4] = results.0[index * 4..index * 4 + 4]
                .try_into()
                .expect("four bytes");
            u32::from_ne_bytes(bytes)
        };
        let status = i32::from_ne_bytes(value(2).to_ne_bytes());
        if status <= 0 {
            return Err(GpuError::Vulkan {
                call: "vkCmdEncodeVideoKHR",
                code: format!("query status {status}"),
            });
        }
        Ok(EncodedRange {
            offset: usize::try_from(value(0)).expect("a 32-bit offset"),
            size: usize::try_from(value(1)).expect("a 32-bit size"),
        })
    }
}

impl Drop for EncodeFeedback<'_> {
    fn drop(&mut self) {
        use vulkanalia::vk::DeviceV1_0;

        // SAFETY: the owner waited for every encode using the pool.
        unsafe { self.device.device().destroy_query_pool(self.pool, None) };
    }
}
