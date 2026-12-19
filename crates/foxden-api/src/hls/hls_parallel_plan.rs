//! The segment-parallel plan of an HLS job (ADR 0024): how many workers,
//! how long their chunks are and each chunk's command line.

use std::path::PathBuf;
use std::sync::Arc;

use foxden_media::EncodingJob;
use foxden_media::command_line::ChunkFiles;
use foxden_media::command_line::ChunkOutput;
use foxden_media::command_line::CommandLine;
use foxden_media::command_line::HlsOutput;
use foxden_media::command_line::TranscodeSettings;
use foxden_media::cpu_cores;
use foxden_media::ffmpeg_binary::FfmpegBinary;
use foxden_media::ffmpeg_command::FfmpegCommand;
use foxden_media::segment_workers::Chunk;
use foxden_media::segment_workers::ParallelPlan;
use foxden_os::Confinement;

use crate::AppState;
use crate::hls::hls_files::HlsFiles;
use crate::hls::hls_transcode;
use crate::hls::hls_transcode::StartAt;
use crate::playback::worker_logs::WorkerLogs;

const TICKS_PER_SECOND: i64 = 10_000_000;

/// What a chunk's command is made from.
struct ChunkCommandParts {
    job: EncodingJob,
    settings: TranscodeSettings,
    version: Vec<u32>,
    playlist: PathBuf,
    segment_length: i32,
    threads: usize,
    confinement: Confinement,
    /// The group's first segment (its chunk writes the shared files).
    first: i32,
    logs: WorkerLogs,
}

impl ChunkCommandParts {
    /// The worker's command for `chunk`.
    fn command(&self, chunk: Chunk) -> FfmpegCommand {
        let segment_ticks = i64::from(self.segment_length) * TICKS_PER_SECOND;
        let line = CommandLine {
            job: &self.job,
            settings: &self.settings,
            ffmpeg_version: &self.version,
        };
        let start_ticks = i64::from(chunk.first) * segment_ticks;
        let files = if chunk.first == self.first {
            ChunkFiles::Shared
        } else {
            ChunkFiles::Own
        };
        let chunk_output = ChunkOutput {
            start_ticks,
            end_ticks: chunk
                .count
                .map(|count| i64::from(chunk.first + count) * segment_ticks),
            threads: self.threads,
            files,
        };
        let hls = HlsOutput {
            playlist: &self.playlist,
            segment_length: self.segment_length,
            event_playlist: false,
            start_number: i64::from(chunk.first),
        };
        FfmpegCommand {
            arguments: line.hls_chunk(hls, chunk_output),
            working_directory: None,
            log_file: self.logs.next_file(),
            runtime_ticks: self.job.media_source.run_time_ticks,
            start_ticks: Some(start_ticks),
            confinement: self.confinement.clone(),
        }
    }
}

/// The segment-parallel plan for a job starting `at` (ADR 0024): HLS VOD
/// video encodes with more than one chunk to go, when the host has room
/// for several workers; their threads split the cores.
pub(crate) fn parallel_plan(
    state: &AppState,
    job: &EncodingJob,
    at: &StartAt,
    settings: &TranscodeSettings,
    ffmpeg: &FfmpegBinary,
    output: &HlsFiles,
    logs: WorkerLogs,
) -> Option<ParallelPlan> {
    let encodes = job.is_video_request && job.video_stream.is_some() && !job.copies_video();
    if at.event_playlist || !encodes {
        return None;
    }
    let options = state.config.transcoding();
    let cores = cpu_cores::logical();
    let others = state.media.transcodes.active_jobs().len();
    let workers = options.segment_workers(cpu_cores::physical(), others);
    let runtime = job.media_source.run_time_ticks.filter(|ticks| *ticks > 0)?;
    let length = at.segment_length.max(1);
    let segment_ticks = i64::from(length) * TICKS_PER_SECOND;
    let end = i32::try_from((runtime + segment_ticks - 1) / segment_ticks).ok()?;
    let chunk_seconds = i32::try_from(options.segment_parallel_chunk_seconds).unwrap_or(i32::MAX);
    let chunk_segments = (chunk_seconds / length).max(1);
    let first = at.start_number;
    if workers < 2 || end - first <= chunk_segments {
        return None;
    }
    tracing::info!(
        workers,
        chunk_segments,
        first,
        end,
        "segment-parallel encode"
    );
    let parts = ChunkCommandParts {
        job: job.clone(),
        settings: settings.clone(),
        version: ffmpeg.version.clone(),
        playlist: output.playlist.clone(),
        confinement: job.confinement(
            &ffmpeg.ffmpeg,
            hls_transcode::output_folder(&output.playlist),
        ),
        segment_length: length,
        threads: (cores / workers).max(1),
        first,
        logs,
    };
    let segments = output.clone();
    Some(ParallelPlan {
        workers,
        chunk_segments,
        first,
        end,
        first_start_ticks: i64::from(first) * segment_ticks,
        segment_ticks,
        command: Arc::new(move |chunk| parts.command(chunk)),
        segment_path: Arc::new(move |index| segments.segment(index)),
    })
}
