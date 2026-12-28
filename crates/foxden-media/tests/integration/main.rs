//! The foxden-media integration tests as one test program: one link
//! instead of one per file (each linked the whole dependency tree).

mod audio_arguments;
mod audio_segments;
mod audio_transcodes;
mod backend_chain;
mod burn_in_script;
mod channel_mixing;
mod codec_status;
mod command_line;
mod conformance_cases;
mod decode_times;
mod encoder_cases;
mod ffmpeg_binary;
mod ffprobe_runner;
mod frame_samplers;
#[cfg(feature = "gpu")]
mod gpu_burn_in;
mod gpu_costs;
#[cfg(feature = "gpu")]
mod gpu_jobs;
#[cfg(feature = "gpu")]
mod gpu_segment_lanes;
mod gpu_segments;
mod hdr_copies;
mod master_playlist;
mod pgs_decoding;
mod pgs_script;
mod remux_segments;
mod resampling;
mod sample_entries;
mod season_segments;
mod segment_workers;
mod subtitle_cache;
mod subtitle_extraction;
mod subtitle_parsing;
mod transcode_manager;
mod video_arguments;
mod vobsub_decoding;
