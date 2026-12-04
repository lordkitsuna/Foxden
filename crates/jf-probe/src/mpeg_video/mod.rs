//! MPEG-1/2 and MPEG-4 part 2 video headers, for the fields the decoder
//! and parser give ffprobe.

mod mpeg12_headers;
mod mpeg4_headers;
mod mpeg_video_params;
mod start_codes;

pub use mpeg_video_params::Parser;
pub use mpeg_video_params::mpeg4_params;
pub use mpeg_video_params::mpeg12_params;
