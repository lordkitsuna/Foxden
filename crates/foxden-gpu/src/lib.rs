//! The GPU pipeline: Vulkan Video decode and encode, and
//! later a libplacebo stage between them. Without the `vulkan` feature
//! only the plain types are built and `probe` reports the pipeline
//! missing (L1, ADR 0041).

pub mod anv_debug;
pub mod av1;
#[cfg(feature = "vulkan")]
mod av1_level;
mod codec_capability;
mod codec_profile;
mod decode_error;
mod decoded_frame;
mod dpb_slot;
mod encode_settings;
mod film_grain;
mod gpu_capabilities;
mod gpu_error;
pub mod h264;
#[cfg(feature = "vulkan")]
mod h264_level;
mod hdr_metadata;
pub mod hevc;
#[cfg(feature = "vulkan")]
mod hevc_level;
#[cfg(not(feature = "vulkan"))]
mod not_built_in;
mod nv12_frame;
mod p010_frame;
mod picture_colour;
mod picture_id;
mod tone_map_algorithm;
mod video_colour;
pub mod vp9;
#[cfg(feature = "vulkan")]
#[allow(unsafe_code)]
mod vulkan;

pub use codec_capability::CodecCapability;
pub use codec_capability::CodecLevel;
pub use codec_capability::Extent;
pub use codec_profile::CodecDirection;
pub use codec_profile::CodecProfile;
pub use codec_profile::VideoCodec;
pub use decode_error::DecodeError;
pub use decoded_frame::DecodedFrame;
pub use encode_settings::EncodeSettings;
pub use encode_settings::FrameRate;
pub use encode_settings::MAX_KEYFRAME_INTERVAL;
pub use encode_settings::MacroblockSize;
pub use encode_settings::RateControl;
pub use film_grain::FilmGrain;
pub use gpu_capabilities::GpuCapabilities;
pub use gpu_error::GpuError;
pub use hdr_metadata::Chromaticity;
pub use hdr_metadata::ContentLight;
pub use hdr_metadata::HdrMetadata;
pub use hdr_metadata::MasteringDisplay;
#[cfg(not(feature = "vulkan"))]
pub use not_built_in::probe;
pub use nv12_frame::Nv12Frame;
pub use nv12_frame::VisibleRect;
pub use p010_frame::P010Frame;
pub use picture_colour::PictureColour;
pub use tone_map_algorithm::ToneMapAlgorithm;
pub use video_colour::ColourPrimaries;
pub use video_colour::MatrixCoefficients;
pub use video_colour::TransferCharacteristics;
pub use video_colour::VideoColour;
#[cfg(feature = "vulkan")]
pub use vulkan::Av1Decoder;
#[cfg(feature = "vulkan")]
pub use vulkan::Av1Encoder;
#[cfg(feature = "vulkan")]
pub use vulkan::DecodedImage;
#[cfg(feature = "vulkan")]
pub use vulkan::EncodedFrame;
#[cfg(feature = "vulkan")]
pub use vulkan::H264Decoder;
#[cfg(feature = "vulkan")]
pub use vulkan::H264Encoder;
#[cfg(feature = "vulkan")]
pub use vulkan::HevcDecoder;
#[cfg(feature = "vulkan")]
pub use vulkan::HevcEncoder;
#[cfg(feature = "vulkan")]
pub use vulkan::Overlay;
#[cfg(feature = "vulkan")]
pub use vulkan::OverlayImage;
#[cfg(feature = "vulkan")]
pub use vulkan::PictureKind;
#[cfg(feature = "vulkan")]
pub use vulkan::PlaceboStage;
#[cfg(feature = "vulkan")]
pub use vulkan::ScaledFrame;
#[cfg(feature = "vulkan")]
pub use vulkan::SourcePicture;
#[cfg(feature = "vulkan")]
pub use vulkan::VideoDevice;
#[cfg(feature = "vulkan")]
pub use vulkan::Vp9Decoder;
#[cfg(feature = "vulkan")]
pub use vulkan::device_losses;
#[cfg(feature = "vulkan")]
pub use vulkan::probe;
#[cfg(feature = "vulkan")]
pub use vulkan::record_device_loss;
