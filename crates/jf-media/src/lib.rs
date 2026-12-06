//! MediaBackend trait, stream decisions, HLS, ffmpeg fallback (L3).

mod audio_decision;
pub mod condition_processor;
pub mod container_helper;
pub mod device_profile;
pub mod media_options;
pub mod media_source;
pub mod media_stream_selector;
pub mod play_method;
pub mod profile_matching;
pub mod static_media_source;
pub mod stream_builder;
pub mod stream_info;
pub mod subtitle_decision;
pub mod subtitle_format;
pub mod transcode_reasons;
pub mod transcoding_conditions;
mod video_compatibility;
mod video_decision;
mod video_direct_play;
pub mod video_range;
mod video_transcode;

pub use condition_processor::AudioFacts;
pub use condition_processor::ConditionError;
pub use condition_processor::VideoFacts;
pub use device_profile::DeviceProfile;
pub use media_options::MediaOptions;
pub use media_source::MediaProtocol;
pub use media_source::MediaSource;
pub use play_method::PlayMethod;
pub use profile_matching::ProfileBitrates;
pub use stream_builder::DecisionError;
pub use stream_builder::StreamBuilder;
pub use stream_builder::TranscoderSupport;
pub use stream_info::StreamInfo;
pub use transcode_reasons::TranscodeReasons;
pub use video_range::VideoRange;
