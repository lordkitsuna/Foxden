//! Audio codec headers, for the fields the decoders give ffprobe.

mod aac_config;
mod ac3_frame;
mod audio_params;
mod channel_layout;
mod dts_core;
mod mlp_major_sync;

pub use aac_config::AacConfig;
pub use ac3_frame::Ac3Frame;
pub use ac3_frame::first_packet_params as ac3_params;
pub use audio_params::AudioParams;
pub use channel_layout::ChannelLayout;
pub use channel_layout::MONO;
pub use channel_layout::STEREO;
pub use dts_core::first_packet_params as dts_params;
pub use mlp_major_sync::first_packet_params as mlp_params;
