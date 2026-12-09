//! The Vulkan side of the pipeline (vulkanalia). Unsafe code is allowed
//! here only (ADR 0041); every block says why it is sound.

mod capability_query;
mod decode_images;
mod decode_limits;
mod device_choice;
mod encode_feedback;
mod encode_limits;
mod encode_parameter_sets;
mod encode_rate_control;
mod encode_session_parameters;
mod frame_readback;
mod gpu_buffer;
mod gpu_image;
mod gpu_memory;
mod h264_decode_info;
mod h264_decoder;
mod h264_encode_info;
mod h264_encoder;
mod one_time_commands;
mod placebo_colour;
mod placebo_stage;
mod scaled_frame;
mod session_parameters;
mod std_level;
mod std_pps;
mod std_sps;
mod std_zeroed;
mod timeline_semaphore;
mod video_device;
mod video_profile;
mod video_session;
mod vulkan_barrier;
mod vulkan_error;
mod vulkan_instance;

pub use h264_decoder::H264Decoder;
pub use h264_encoder::EncodedFrame;
pub use h264_encoder::H264Encoder;
pub use h264_encoder::PictureKind;
pub use placebo_stage::PlaceboStage;
pub use scaled_frame::ScaledFrame;
pub use video_device::VideoDevice;
pub use video_device::probe;
