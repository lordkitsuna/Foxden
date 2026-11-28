//! H.264 parameter sets and the first access unit, for the fields the
//! decoder and parser give ffprobe.

mod avc_config;
mod first_access_unit;
mod h264_params;
mod h264_pps;
mod h264_sps;

pub use h264_params::video_params;
