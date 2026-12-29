//! The segment-parallel plan of an HLS job (ADR 0024): how many workers,
//! how long their chunks are and each chunk's command line.

use std::path::PathBuf;
use std::sync::Arc;

use foxden_core::ticks;
use foxden_media::EncodingJob;
use foxden_media::command_line::ChunkFiles;
use foxden_media::command_line::ChunkOutput;
use foxden_media::command_line::CommandLine;
use foxden_media::command_line::HlsOutput;
use foxden_media::command_line::TranscodeSettings;
use foxden_media::cpu_cores;
use foxden_media::ffmpeg_binary::FfmpegBinary;
use foxden_media::ffmpeg_command::FfmpegCommand;
use foxden_media::media_source::MediaProtocol;
use foxden_media::segment_workers::Chunk;
use foxden_media::segment_workers::ParallelPlan;
use foxden_os::Confinement;

use crate::AppState;
use crate::hls::hls_files::HlsFiles;
use crate::hls::hls_transcode;
use crate::hls::hls_transcode::StartAt;
use crate::playback::worker_logs::WorkerLogs;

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
        let segment_ticks = i64::from(self.segment_length) * ticks::PER_SECOND;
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

/// How a job starting `at` is split (ADR 0024): its workers, chunks and
/// segments.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Group {
    pub workers: usize,
    chunk_segments: i32,
    /// One past the stream's last segment.
    end: i32,
}

impl Group {
    /// The group for a job starting `at`: HLS VOD video encodes of local
    /// files with more than one chunk to go, when the host has room for
    /// several workers. A remote source is read by one ffmpeg: workers
    /// reading it at points far apart make a rustpiped (SABR) stream seek
    /// back and forth until it stalls (ADR 0010).
    pub(crate) fn of(state: &AppState, job: &EncodingJob, at: &StartAt) -> Option<Self> {
        let encodes = job.is_video_request && job.video_stream.is_some() && !job.copies_video();
        if at.event_playlist || !encodes || job.media_source.protocol != MediaProtocol::File {
            return None;
        }
        let options = state.config.transcoding();
        let others = state.media.transcodes.running_encodes();
        let workers = options.segment_workers(cpu_cores::physical(), others);
        let runtime = job.media_source.run_time_ticks.filter(|ticks| *ticks > 0)?;
        let length = at.segment_length.max(1);
        let segment_ticks = i64::from(length) * ticks::PER_SECOND;
        let end = i32::try_from((runtime + segment_ticks - 1) / segment_ticks).ok()?;
        let chunk_seconds =
            i32::try_from(options.segment_parallel_chunk_seconds).unwrap_or(i32::MAX);
        let chunk_segments = (chunk_seconds / length).max(1);
        if workers < 2 || end - at.start_number <= chunk_segments {
            return None;
        }
        Some(Self {
            workers,
            chunk_segments,
            end,
        })
    }
}

/// The segment-parallel plan of `group` for a job starting `at`; the
/// workers' threads split the cores.
pub(crate) fn parallel_plan(
    group: Group,
    job: &EncodingJob,
    at: &StartAt,
    settings: &TranscodeSettings,
    ffmpeg: &FfmpegBinary,
    output: &HlsFiles,
    logs: WorkerLogs,
) -> ParallelPlan {
    let Group {
        workers,
        chunk_segments,
        end,
    } = group;
    let cores = cpu_cores::logical();
    let length = at.segment_length.max(1);
    let segment_ticks = i64::from(length) * ticks::PER_SECOND;
    let first = at.start_number;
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
    ParallelPlan {
        workers,
        chunk_segments,
        first,
        end,
        first_start_ticks: i64::from(first) * segment_ticks,
        segment_ticks,
        command: Arc::new(move |chunk| parts.command(chunk)),
        segment_path: Arc::new(move |index| segments.segment(index)),
    }
}
