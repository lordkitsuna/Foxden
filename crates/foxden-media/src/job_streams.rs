//! `JobStreams`: the file and streams a job's native packaging reads.

use std::path::PathBuf;

use foxden_probe::ProbeResult;

use crate::encoding_job::EncodingJob;
use crate::file_position;
use crate::remux_error::RemuxError;

/// A job's source file, probed again for the codec details the database
/// does not keep (its streams and format only, `probe_file_streams`),
/// and the file's streams it uses (video first).
#[derive(Debug)]
pub struct JobStreams {
    /// The source file.
    pub path: PathBuf,
    /// The file probed again (codec details the database does not keep).
    pub probe: ProbeResult,
    /// ffprobe indexes: the video stream (if any), then the audio.
    pub streams: Vec<usize>,
}

impl JobStreams {
    /// The source of `job`.
    ///
    /// # Errors
    /// The source is not a local file, cannot be probed, or a stream is
    /// in a file of its own.
    pub fn from_job(job: &EncodingJob) -> Result<Self, RemuxError> {
        let path = job
            .media_source
            .path
            .as_deref()
            .filter(|path| !path.is_empty())
            .ok_or(RemuxError::NoStreams)?;
        let path = PathBuf::from(path);
        // Without the peak bitrate, which may walk every cluster.
        let probe = foxden_probe::probe_file_streams(&path).map_err(RemuxError::read)?;
        let mut streams = Vec::with_capacity(2);
        for stream in [&job.video_stream, &job.audio_stream].into_iter().flatten() {
            // Streams are numbered after any sidecars; the file's own
            // count from 0 among themselves (`FindIndex`).
            if stream.is_external {
                return Err(RemuxError::ExternalStream(stream.index));
            }
            let position = file_position::file_position(&job.media_source.streams, stream.index)
                .ok_or_else(|| RemuxError::read(format!("stream index {}", stream.index)))?;
            streams.push(position);
        }
        Ok(Self {
            path,
            probe,
            streams,
        })
    }
}
