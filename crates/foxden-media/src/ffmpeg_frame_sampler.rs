//! `FfmpegFrameSampler`: the pictures at a video's sample points made by
//! ffmpeg, for what the GPU path does not take.
//!
//! One run decodes only the keyframes (`-skip_frame nokey`), every size
//! at once: the sizes are scaled side by side and stacked into one raw
//! RGB frame, and `showinfo` gives each frame's time. A point without a
//! keyframe of its own is seeked to alone (`-ss`, decoding from the
//! keyframe before it) while the run waits, so the pictures come in point
//! order, a few at a time.
//!
//! ffmpeg counts time from the file's start, the keyframe index from the
//! stream's zero: `start_ticks` converts.

use std::io;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;

use foxden_core::ticks;
use foxden_os::Confinement;
use foxden_os::Priority;
use foxden_probe::ProbeResult;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncReadExt;
use tokio::io::BufReader;
use tokio::process::Child;
use tokio::process::ChildStdout;
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::ffmpeg_input;
use crate::sample_point::RgbFrame;
use crate::sample_point::SamplePoint;
use crate::sample_point::SampledPoint;
use crate::sample_point::ThumbnailSize;

/// How far a decoded keyframe's time may be from the keyframe index's,
/// in ticks (a millisecond: the index truncates to ticks, ffmpeg rounds
/// to its time base).
const KEYFRAME_TOLERANCE: i64 = 10_000;

/// Why sampling stopped.
#[derive(Debug, thiserror::Error)]
pub enum FrameSampleError {
    #[error("cannot run ffmpeg: {0}")]
    Spawn(#[source] io::Error),
    #[error("cannot read ffmpeg's output: {0}")]
    Read(#[source] io::Error),
    #[error("ffmpeg failed: {0}")]
    Failed(String),
}

/// A video to sample with ffmpeg.
#[derive(Debug, Clone)]
pub struct FfmpegFrameSampler {
    pub ffmpeg: PathBuf,
    pub file: PathBuf,
    /// The video stream's ffprobe index.
    pub stream: usize,
    /// The file's start time (ffprobe's `format.start_time`) in ticks.
    pub start_ticks: i64,
    /// Filters run before scaling (HDR tone mapping), if any.
    pub prefilter: Option<String>,
}

impl FfmpegFrameSampler {
    /// The picture at each of `points` at every one of `sizes` (at least
    /// one), handed to `on_point` in point order as they are made; a point
    /// ffmpeg finds no picture for is left out.
    ///
    /// # Errors
    /// ffmpeg cannot run or fails.
    pub async fn sample(
        &self,
        points: &[SamplePoint],
        sizes: &[ThumbnailSize],
        mut on_point: impl FnMut(SampledPoint),
    ) -> Result<(), FrameSampleError> {
        self.sample_awaiting(points, sizes, |point| {
            on_point(point);
            std::future::ready(())
        })
        .await
    }

    /// As [`Self::sample`], each point's future awaited before the next
    /// picture is read: a bounded channel's send there holds ffmpeg back
    /// (its pipe fills) while the consumer is behind, so pictures never
    /// pile up in memory.
    ///
    /// # Errors
    /// ffmpeg cannot run or fails.
    pub async fn sample_awaiting<F: Future<Output = ()>>(
        &self,
        points: &[SamplePoint],
        sizes: &[ThumbnailSize],
        mut on_point: impl FnMut(SampledPoint) -> F,
    ) -> Result<(), FrameSampleError> {
        let mut keyframes = if points.iter().any(SamplePoint::keyframe_only) {
            Some(KeyframeRun::start(self, sizes)?)
        } else {
            None
        };
        for (position, point) in points.iter().enumerate() {
            let mut frames = None;
            if let Some(run) = keyframes.as_mut().filter(|_| point.keyframe_only()) {
                frames = run.take(point.keyframe, sizes).await?;
            }
            if frames.is_none() {
                frames = self.seek(point.shown_at, sizes).await?;
            }
            if let Some(frames) = frames {
                on_point(SampledPoint { position, frames }).await;
            }
        }
        match keyframes {
            Some(run) => run.finish().await,
            None => Ok(()),
        }
    }

    /// The first picture shown at or after `ticks`.
    async fn seek(
        &self,
        ticks: i64,
        sizes: &[ThumbnailSize],
    ) -> Result<Option<Vec<RgbFrame>>, FrameSampleError> {
        #[expect(clippy::cast_precision_loss, reason = "ticks are far below 2^52")]
        let seconds = (ticks - self.start_ticks).max(0) as f64 / ticks::PER_SECOND as f64;
        let mut command = self.command();
        command
            .args(["-ss", &format!("{seconds:.3}"), "-i"])
            .arg(ffmpeg_input::local_file(&self.file))
            .args(self.output_arguments(sizes, false))
            .args(["-frames:v", "1", "-f", "rawvideo", "-"]);
        let output = sampler_confinement(&self.ffmpeg, &self.file)
            .spawn(&mut command)
            .map_err(FrameSampleError::Spawn)?
            .wait_with_output()
            .await
            .map_err(FrameSampleError::Spawn)?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(FrameSampleError::Failed(message));
        }
        Ok((output.stdout.len() == stacked_length(sizes)).then(|| unstack(&output.stdout, sizes)))
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.ffmpeg);
        command
            .args(["-hide_banner", "-nostdin", "-threads", "1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        command
    }

    /// The video mapped, filtered to the stacked sizes, as raw RGB;
    /// `log_times` adds `showinfo` (and the log level it writes at).
    fn output_arguments(&self, sizes: &[ThumbnailSize], log_times: bool) -> Vec<String> {
        let mut graph = format!("[0:{}]", self.stream);
        if let Some(prefilter) = &self.prefilter {
            graph.push_str(prefilter);
            graph.push(',');
        }
        graph.push_str(&stack_filter(sizes));
        if log_times {
            graph.push_str(",showinfo");
        }
        graph.push_str("[out]");
        let level = if log_times { "info" } else { "error" };
        [
            "-loglevel",
            level,
            "-filter_complex",
            &graph,
            "-map",
            "[out]",
            "-an",
            "-sn",
            "-pix_fmt",
            "rgb24",
        ]
        .map(str::to_owned)
        .to_vec()
    }
}

/// The keyframe-only run, read as far as the points need.
struct KeyframeRun {
    child: Child,
    stdout: ChildStdout,
    times: mpsc::UnboundedReceiver<i64>,
    log: JoinHandle<String>,
    start_ticks: i64,
    /// One stacked frame.
    buffer: Vec<u8>,
    /// The stream time of a keyframe read past the point that asked; its
    /// pictures are still in `buffer`.
    waiting: Option<i64>,
    ended: bool,
}

impl KeyframeRun {
    fn start(
        sampler: &FfmpegFrameSampler,
        sizes: &[ThumbnailSize],
    ) -> Result<Self, FrameSampleError> {
        let mut command = sampler.command();
        command
            .args(["-skip_frame", "nokey", "-i"])
            .arg(ffmpeg_input::local_file(&sampler.file))
            .args(sampler.output_arguments(sizes, true))
            .args(["-fps_mode", "passthrough", "-f", "rawvideo", "-"]);
        let mut child = sampler_confinement(&sampler.ffmpeg, &sampler.file)
            .spawn(&mut command)
            .map_err(FrameSampleError::Spawn)?;
        let (times, log) = read_times(&mut child);
        let stdout = child.stdout.take().expect("stdout is piped");
        Ok(Self {
            child,
            stdout,
            times,
            log,
            start_ticks: sampler.start_ticks,
            buffer: vec![0; stacked_length(sizes)],
            waiting: None,
            ended: false,
        })
    }

    /// The pictures of the keyframe at `keyframe` (stream time), reading
    /// on to it; `None` when the run has no such keyframe.
    async fn take(
        &mut self,
        keyframe: i64,
        sizes: &[ThumbnailSize],
    ) -> Result<Option<Vec<RgbFrame>>, FrameSampleError> {
        loop {
            let ticks = match self.waiting.take() {
                Some(ticks) => ticks,
                None => match self.next().await? {
                    Some(ticks) => ticks,
                    None => return Ok(None),
                },
            };
            if (ticks - keyframe).abs() <= KEYFRAME_TOLERANCE {
                return Ok(Some(unstack(&self.buffer, sizes)));
            }
            if ticks > keyframe {
                self.waiting = Some(ticks);
                return Ok(None);
            }
        }
    }

    /// Reads the next keyframe into `buffer`: its stream time.
    async fn next(&mut self) -> Result<Option<i64>, FrameSampleError> {
        if self.ended {
            return Ok(None);
        }
        match self.stdout.read_exact(&mut self.buffer).await {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => {
                self.ended = true;
                return Ok(None);
            }
            Err(error) => return Err(FrameSampleError::Read(error)),
        }
        let Some(shown) = self.times.recv().await else {
            self.ended = true;
            return Ok(None);
        };
        Ok(Some(shown + self.start_ticks))
    }

    /// Waits for ffmpeg when it was read to its end (its log is the error
    /// when it failed); stops it otherwise.
    async fn finish(mut self) -> Result<(), FrameSampleError> {
        if !self.ended {
            // The points needed no more keyframes.
            let _ = self.child.kill().await;
            return Ok(());
        }
        drop(self.stdout);
        finish(self.child, self.log).await
    }
}

/// The filters that scale a picture to each of `sizes` and stack them,
/// top to bottom, padded to the widest.
fn stack_filter(sizes: &[ThumbnailSize]) -> String {
    let scale = |size: &ThumbnailSize| {
        format!(
            "scale={}:{}:flags=bicubic,format=rgb24",
            size.width, size.height
        )
    };
    if let [only] = sizes {
        return scale(only);
    }
    let widest = sizes.iter().map(|size| size.width).max().unwrap_or(0);
    let mut filter = format!("split={}", sizes.len());
    for position in 0..sizes.len() {
        filter.push_str(&format!("[in{position}]"));
    }
    for (position, size) in sizes.iter().enumerate() {
        filter.push_str(&format!(
            ";[in{position}]{},pad={widest}:{}[s{position}]",
            scale(size),
            size.height
        ));
    }
    filter.push(';');
    for position in 0..sizes.len() {
        filter.push_str(&format!("[s{position}]"));
    }
    filter.push_str(&format!("vstack=inputs={}", sizes.len()));
    filter
}

/// The file's start time in ticks, as ffprobe gives it (`format.start_time`,
/// seconds); zero when unknown.
#[must_use]
pub fn start_ticks(probe: &ProbeResult) -> i64 {
    let seconds: f64 = probe
        .format
        .start_time
        .as_deref()
        .and_then(|text| text.parse().ok())
        .unwrap_or(0.0);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a start time in ticks fits"
    )]
    let ticks = (seconds * ticks::PER_SECOND as f64).round() as i64;
    ticks
}

/// The bytes of one stacked frame.
fn stacked_length(sizes: &[ThumbnailSize]) -> usize {
    let widest = sizes.iter().map(|size| size.width).max().unwrap_or(0) as usize;
    let height: usize = sizes.iter().map(|size| size.height as usize).sum();
    widest * height * 3
}

/// The pictures in a stacked frame.
fn unstack(stacked: &[u8], sizes: &[ThumbnailSize]) -> Vec<RgbFrame> {
    let stride = sizes.iter().map(|size| size.width).max().unwrap_or(0) as usize * 3;
    let mut frames = Vec::with_capacity(sizes.len());
    let mut top = 0;
    for size in sizes {
        let row = size.width as usize * 3;
        let mut pixels = Vec::with_capacity(row * size.height as usize);
        for line in top..top + size.height as usize {
            pixels.extend_from_slice(&stacked[line * stride..line * stride + row]);
        }
        top += size.height as usize;
        frames.push(RgbFrame {
            width: size.width,
            height: size.height,
            pixels,
        });
    }
    frames
}

/// The frame times `showinfo` logs, as they come, and the rest of the
/// log, gathered for an error.
fn read_times(child: &mut Child) -> (mpsc::UnboundedReceiver<i64>, JoinHandle<String>) {
    let stderr = child.stderr.take().expect("stderr is piped");
    let (sender, receiver) = mpsc::unbounded_channel();
    let log = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut rest = String::new();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(ticks) = shown_time(&line) {
                // The receiver stops listening at the end of the output.
                let _ = sender.send(ticks);
            } else if !line.contains("Parsed_showinfo") {
                rest.push_str(&line);
                rest.push('\n');
            }
        }
        rest
    });
    (receiver, log)
}

/// The frame time in a `showinfo` frame line, in ticks.
fn shown_time(line: &str) -> Option<i64> {
    if !line.contains("Parsed_showinfo") {
        return None;
    }
    let (_, after) = line.split_once("pts_time:")?;
    let seconds: f64 = after.split_whitespace().next()?.parse().ok()?;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a video's time in ticks fits"
    )]
    let ticks = (seconds * ticks::PER_SECOND as f64).round() as i64;
    Some(ticks)
}

/// Waits for ffmpeg; its log is the error when it failed.
async fn finish(mut child: Child, log: JoinHandle<String>) -> Result<(), FrameSampleError> {
    let status = child.wait().await.map_err(FrameSampleError::Spawn)?;
    let log = log.await.unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(FrameSampleError::Failed(log.trim().to_owned()))
    }
}

/// Pictures are background work (trickplay, chapter images, screen
/// grabs): ffmpeg runs lowered and reads only the video's folder.
fn sampler_confinement(ffmpeg: &Path, file: &Path) -> Confinement {
    Confinement::for_program(ffmpeg, Priority::Background).read_folder_of(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: ThumbnailSize = ThumbnailSize {
        width: 2,
        height: 1,
    };
    const LARGE: ThumbnailSize = ThumbnailSize {
        width: 4,
        height: 2,
    };

    #[test]
    fn sizes_stack_padded_to_the_widest() {
        assert_eq!(
            stack_filter(&[SMALL]),
            "scale=2:1:flags=bicubic,format=rgb24"
        );
        assert_eq!(
            stack_filter(&[SMALL, LARGE]),
            "split=2[in0][in1];\
             [in0]scale=2:1:flags=bicubic,format=rgb24,pad=4:1[s0];\
             [in1]scale=4:2:flags=bicubic,format=rgb24,pad=4:2[s1];\
             [s0][s1]vstack=inputs=2"
        );
        assert_eq!(stacked_length(&[SMALL, LARGE]), 4 * 3 * 3);
    }

    #[test]
    fn stacked_frames_come_apart() {
        let stacked: Vec<u8> = (0..36).collect();
        let frames = unstack(&stacked, &[SMALL, LARGE]);
        assert_eq!(frames[0].pixels, (0..6).collect::<Vec<u8>>());
        assert_eq!(frames[1].pixels, (12..36).collect::<Vec<u8>>());
    }

    #[test]
    fn showinfo_lines_give_times() {
        let line = "[Parsed_showinfo_1 @ 0x5] n:   2 pts:  20000 pts_time:20.02   duration:1";
        assert_eq!(shown_time(line), Some(200_200_000));
        assert_eq!(
            shown_time("[Parsed_showinfo_1 @ 0x5] config in time_base: 1/1000"),
            None
        );
        assert_eq!(shown_time("frame=1 pts_time:3"), None);
    }
}
