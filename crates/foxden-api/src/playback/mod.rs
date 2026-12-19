//! Playback decisions, progressive streams and their limits.

pub mod device_override;
pub mod device_override_routes;
pub mod encoding_query;
pub mod flac_picture_fix;
pub mod learned_limit_routes;
pub mod legacy_params;
pub mod media_info_routes;
pub mod playback_decision_routes;
pub mod playback_info;
pub mod playback_report_routes;
pub mod playback_user_data;
pub mod progressive_transcode;
pub mod safe_retry;
pub mod static_stream;
pub mod stereo_downmix_routes;
pub mod stream_limit;
pub mod stream_limit_routes;
pub mod stream_request;
pub mod stream_routes;
pub mod transcode_backend;
pub mod transcode_summaries;
pub mod universal_audio_routes;
pub mod universal_transcode;
pub mod variant_url;
pub mod worker_logs;
