//! `MediaState`: the part of [`AppState`](crate::AppState) that plays
//! media: ffmpeg and the GPU found at startup, the running jobs and what
//! they cache.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;

use foxden_media::encoder_speeds::EncoderSpeeds;
use foxden_media::ffmpeg_binary::FfmpegBinary;
use foxden_media::ffprobe_runner::FfprobeRunner;
use foxden_media::gpu_backend::GpuAvailability;
use foxden_media::gpu_playbacks::GpuPlaybacks;
use foxden_media::shared_gpu::SharedGpu;
use foxden_media::transcode_manager::TranscodeManager;

use crate::HlsJobs;
use crate::KeyGates;
use crate::SubtitleExtractions;
use crate::hls::gpu_fallbacks::GpuFallbacks;
use crate::hls::hls_sources::HlsSources;
use crate::playback::stream_limit::StreamReservations;
use crate::playback::stream_limit_routes::StreamingSettingsCache;
use crate::playback::transcode_summaries::TranscodeSummaries;
use crate::subtitles::converted_subtitles::ConvertedSubtitles;

/// Transcoding, streaming and their caches.
#[derive(Debug, Clone)]
pub struct MediaState {
    /// The jellyfin-ffmpeg binary found at startup, if any.
    pub ffmpeg: Option<FfmpegBinary>,
    /// Its ffprobe once it ran at startup, shared with the library scans
    /// (which start before ffmpeg is looked for): their fallback for the
    /// files the native probe does not read (ADR 0009).
    pub ffprobe: Arc<OnceLock<FfprobeRunner>>,
    /// The Vulkan Video device found at startup (`probe_gpu`), if any.
    pub gpu: GpuAvailability,
    /// The device GPU transcodes share, opened by the first.
    pub gpu_device: Arc<SharedGpu>,
    /// The GPU playbacks being watched: one reads ahead only alone.
    pub gpu_playbacks: Arc<GpuPlaybacks>,
    /// The running ffmpeg jobs.
    pub transcodes: Arc<TranscodeManager>,
    /// What each device's transcode makes, for its session.
    pub transcode_summaries: Arc<TranscodeSummaries>,
    /// How fast this host encodes (ADR 0025): in memory until ffmpeg is
    /// found, then kept in the data folder.
    pub encoder_speeds: Arc<EncoderSpeeds>,
    /// The open remux sources of HLS playbacks.
    pub hls_jobs: Arc<HlsJobs>,
    /// The sources HLS requests loaded in the last seconds (shared with
    /// the library change notifier, which empties it).
    pub hls_sources: Arc<HlsSources>,
    /// The HLS playbacks the GPU opened, and those it handed to ffmpeg.
    pub gpu_fallbacks: Arc<GpuFallbacks>,
    /// Streams let through the user limit whose jobs are starting.
    pub stream_reservations: Arc<StreamReservations>,
    /// The stream limit's settings as last read.
    pub streaming_settings: Arc<StreamingSettingsCache>,
    /// The subtitle cache and its extractions (ADR 0021).
    pub subtitle_extractions: Arc<SubtitleExtractions>,
    /// The last subtitle answers made from local track files.
    pub converted_subtitles: Arc<ConvertedSubtitles>,
    /// One font extraction per attachment folder at a time.
    pub attachment_extractions: Arc<KeyGates<PathBuf>>,
}

impl MediaState {
    /// Nothing running, ffmpeg and the GPU not looked for yet.
    #[must_use]
    pub fn new(
        transcodes: Arc<TranscodeManager>,
        subtitle_extractions: Arc<SubtitleExtractions>,
        hls_sources: Arc<HlsSources>,
        ffprobe: Arc<OnceLock<FfprobeRunner>>,
    ) -> Self {
        Self {
            ffmpeg: None,
            ffprobe,
            gpu: GpuAvailability::Missing("not probed".to_owned()),
            gpu_device: Arc::new(SharedGpu::new()),
            gpu_playbacks: Arc::new(GpuPlaybacks::new()),
            transcodes,
            transcode_summaries: Arc::new(TranscodeSummaries::new()),
            encoder_speeds: Arc::new(EncoderSpeeds::default()),
            hls_jobs: Arc::new(HlsJobs::new()),
            hls_sources,
            gpu_fallbacks: Arc::new(GpuFallbacks::new()),
            stream_reservations: Arc::new(StreamReservations::default()),
            streaming_settings: Arc::new(StreamingSettingsCache::default()),
            subtitle_extractions,
            converted_subtitles: Arc::new(ConvertedSubtitles::new()),
            attachment_extractions: Arc::new(KeyGates::default()),
        }
    }
}
