//! MediaBackend trait, stream decisions, HLS, ffmpeg fallback (L3).

pub mod condition_processor;
pub mod container_helper;
pub mod device_profile;
pub mod profile_matching;

pub use condition_processor::AudioFacts;
pub use condition_processor::ConditionError;
pub use condition_processor::VideoFacts;
pub use device_profile::DeviceProfile;
pub use profile_matching::ProfileBitrates;
