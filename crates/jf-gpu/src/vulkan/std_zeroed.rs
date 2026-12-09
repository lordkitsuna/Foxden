//! `StdZeroedExt`: all-zero Vulkan Video std structures.

use vulkanalia::vk::video;

/// A Vulkan Video std structure (`vk::video::StdVideo*`) with every field
/// zero. They have no `Default`; zero is each field's "absent" value.
///
/// # Safety
/// Implement only for types valid as all-zero bytes.
pub(crate) unsafe trait StdZeroedExt: Copy {
    fn zeroed() -> Self {
        // SAFETY: the implementing type is valid as zero bytes (the trait's
        // contract).
        unsafe { std::mem::zeroed() }
    }
}

// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH264SequenceParameterSet {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH264SpsFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH264PictureParameterSet {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH264PpsFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH264ScalingLists {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoDecodeH264PictureInfo {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoDecodeH264PictureInfoFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoDecodeH264ReferenceInfo {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoDecodeH264ReferenceInfoFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH264SpsVuiFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH264SequenceParameterSetVui {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoEncodeH264ReferenceInfo {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoEncodeH264ReferenceListsInfo {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoEncodeH264SliceHeader {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoEncodeH264PictureInfo {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoEncodeH264PictureInfoFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265VideoParameterSet {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265VpsFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265SequenceParameterSet {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265SpsFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265PictureParameterSet {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265PpsFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265ProfileTierLevel {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265ProfileTierLevelFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265DecPicBufMgr {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265ShortTermRefPicSet {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265ShortTermRefPicSetFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265LongTermRefPicsSps {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoH265ScalingLists {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoDecodeH265PictureInfo {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoDecodeH265PictureInfoFlags {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoDecodeH265ReferenceInfo {}
// SAFETY: a bindgen C struct of integers, integer newtypes, bitfield
// units, arrays of these and raw pointers, all valid as zero.
unsafe impl StdZeroedExt for video::StdVideoDecodeH265ReferenceInfoFlags {}
