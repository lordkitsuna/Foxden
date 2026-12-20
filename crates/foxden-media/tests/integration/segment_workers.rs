//! Segment-parallel worker groups (ADR 0024) with real jellyfin-ffmpeg
//! (skipped when it is not installed): chunks that meet on the segment
//! grid, one job's exit, a stop that leaves no half-written segment, and
//! the speed a group learns.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use foxden_media::encoder_preset::EncoderPreset;
use foxden_media::encoder_speeds::EncoderSpeeds;
use foxden_media::encoder_speeds::SpeedKey;
use foxden_media::encoder_speeds::SpeedLearning;
use foxden_media::ffmpeg_binary::FfmpegBinary;
use foxden_media::ffmpeg_command::FfmpegCommand;
use foxden_media::job_pacing::JobPacing;
use foxden_media::job_pacing::PacingSettings;
use foxden_media::segment_workers::Chunk;
use foxden_media::segment_workers::ParallelPlan;
use foxden_media::transcode_manager::JobFiles;
use foxden_media::transcode_manager::JobStart;
use foxden_media::transcode_manager::TranscodeManager;
use foxden_media::transcoding_job::JobIdentity;
use foxden_media::transcoding_job::TranscodingJobKind;
use foxden_os::Confinement;
use foxden_os::Priority;

const SEGMENT_SECONDS: i32 = 2;

/// ffmpeg confined to `folder` (its input and output), as the server
/// confines it (`foxden_os::Confinement`).
fn confined_to(folder: &Path) -> Confinement {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR")
        .map(PathBuf::from)
        .expect("JELLYFIN_FFMPEG_DIR is set (the caller found ffmpeg)");
    Confinement::for_program(&dir.join("ffmpeg"), Priority::Normal).write(folder)
}

fn ffmpeg() -> Option<FfmpegBinary> {
    let dir = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    let ffmpeg = dir.join("ffmpeg");
    if !ffmpeg.exists() {
        return None;
    }
    let found = FfmpegBinary::find(Some(&ffmpeg.to_string_lossy()), None);
    Some(found.expect("jellyfin-ffmpeg is valid"))
}

/// `seconds` of a 640x360 MPEG-2 test pattern with AC-3 (keyframes every
/// 12 frames, so exact seeks must decode from before the boundary).
fn source(ffmpeg: &FfmpegBinary, folder: &Path, seconds: u32) -> PathBuf {
    let path = folder.join("source.mkv");
    let status = Command::new(&ffmpeg.ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440"])
        .args([
            "-t",
            &seconds.to_string(),
            "-c:v",
            "mpeg2video",
            "-q:v",
            "5",
            "-c:a",
            "ac3",
        ])
        .arg(&path)
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "the source is made");
    path
}

/// A group writing `main<n>.ts` segments of `source` into `folder`.
fn plan(source: &Path, folder: &Path, end: i32, chunk_segments: i32) -> ParallelPlan {
    let source = source.to_path_buf();
    let output = folder.to_path_buf();
    let segments = folder.to_path_buf();
    let confinement = confined_to(folder).read_folder_of(&source);
    ParallelPlan {
        workers: 2,
        chunk_segments,
        first: 0,
        end,
        first_start_ticks: 0,
        segment_ticks: i64::from(SEGMENT_SECONDS) * 10_000_000,
        command: Arc::new(move |chunk: Chunk| {
            let start = chunk.first * SEGMENT_SECONDS;
            let mut arguments: Vec<String> = Vec::new();
            if start > 0 {
                arguments.extend(["-ss".to_owned(), start.to_string()]);
            }
            arguments.extend(["-i".to_owned(), source.to_string_lossy().into_owned()]);
            for word in "-map 0:0 -map 0:1 -threads 1 -c:v libx264 -preset ultrafast -force_key_frames:0 expr:gte(t,n_forced*2) -sc_threshold:v:0 0 -c:a aac -ac 2".split(' ') {
                arguments.push(word.to_owned());
            }
            if let Some(count) = chunk.count {
                arguments.extend([
                    "-to".to_owned(),
                    ((chunk.first + count) * SEGMENT_SECONDS).to_string(),
                ]);
            }
            for word in "-copyts -avoid_negative_ts disabled -start_at_zero -f hls -max_delay 5000000 -hls_time 2 -hls_segment_type mpegts -hls_playlist_type vod -hls_list_size 0".split(' ') {
                arguments.push(word.to_owned());
            }
            arguments.extend([
                "-start_number".to_owned(),
                chunk.first.to_string(),
                "-hls_segment_filename".to_owned(),
                output.join("main%d.ts").to_string_lossy().into_owned(),
                "-y".to_owned(),
                output
                    .join(format!("main.chunk{}.m3u8", chunk.first))
                    .to_string_lossy()
                    .into_owned(),
            ]);
            FfmpegCommand {
                arguments,
                working_directory: None,
                log_file: output.join(format!("chunk{}.log", chunk.first)),
                runtime_ticks: None,
                start_ticks: None,
                confinement: confinement.clone(),
            }
        }),
        segment_path: Arc::new(move |index| segments.join(format!("main{index}.ts"))),
    }
}

fn start(folder: &Path, plan: ParallelPlan) -> JobStart {
    JobStart {
        identity: JobIdentity {
            kind: TranscodingJobKind::Hls,
            path: folder.join("main.m3u8"),
            play_session_id: Some("session".to_owned()),
            device_id: Some("device".to_owned()),
            live_stream_id: None,
            user_id: None,
            item_id: foxden_core::ItemId::from_uuid(uuid::Uuid::nil()),
        },
        command: FfmpegCommand {
            arguments: Vec::new(),
            working_directory: None,
            log_file: folder.join("unused.log"),
            runtime_ticks: None,
            start_ticks: None,
            confinement: confined_to(folder),
        },
        wait_for: Some(folder.join("main0.ts")),
        settle: Duration::ZERO,
        pacing: JobPacing::default(),
        learning: None,
        playback_steps: None,
        parallel: Some(plan),
    }
}

fn manager() -> Arc<TranscodeManager> {
    Arc::new(TranscodeManager::new(Arc::new(PacingSettings::default)))
}

/// The video frame times of segments `0..count` joined.
fn frame_times(ffmpeg: &FfmpegBinary, folder: &Path, count: i32) -> Vec<f64> {
    let mut joined = Vec::new();
    for index in 0..count {
        joined.extend(std::fs::read(folder.join(format!("main{index}.ts"))).expect("segment"));
    }
    let path = folder.join("joined.ts");
    std::fs::write(&path, joined).expect("write");
    let output = Command::new(&ffmpeg.ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v",
            "-show_entries",
            "frame=pts_time",
            "-of",
            "csv=p=0",
        ])
        .arg(&path)
        .output()
        .expect("ffprobe runs");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().trim_end_matches(',').parse().ok())
        .collect()
}

/// A segment's video duration in seconds.
fn duration(ffmpeg: &FfmpegBinary, path: &Path) -> f64 {
    let output = Command::new(&ffmpeg.ffprobe)
        .args([
            "-v",
            "error",
            "-select_streams",
            "v",
            "-show_entries",
            "stream=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .expect("ffprobe runs");
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .next()
        .and_then(|line| line.trim().trim_end_matches(',').parse().ok())
        .unwrap_or(0.0)
}

#[tokio::test]
async fn chunks_meet_on_the_segment_grid() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let folder = temp.path().join("transcodes");
    std::fs::create_dir_all(&folder).expect("folder");
    let source = source(&ffmpeg, temp.path(), 40);
    let manager = manager();
    let job = manager
        .start(&ffmpeg, start(&folder, plan(&source, &folder, 20, 5)))
        .await
        .expect("the group starts");
    assert!(job.is_parallel());
    tokio::time::timeout(Duration::from_secs(120), job.wait_exit())
        .await
        .expect("the group finishes");
    assert_eq!(job.exit_code(), Some(0), "every chunk done");
    assert_eq!(job.parallel_frontier(), Some(20));
    let chunk = job.chunk_status(7).expect("a chunk holds segment 7");
    assert_eq!((chunk.first, chunk.end, chunk.done), (5, 10, true));
    for first in [0, 5, 10, 15] {
        assert!(
            folder.join(format!("chunk{first}.log")).exists(),
            "a worker ran chunk {first}"
        );
    }
    let times = frame_times(&ffmpeg, &folder, 20);
    assert_eq!(times.len(), 1000, "40 s at 25 fps, none twice");
    for pair in times.windows(2) {
        let step = pair[1] - pair[0];
        assert!(
            (0.0..=0.05).contains(&step),
            "a gap or overlap at {}: {step}",
            pair[0]
        );
    }
}

#[tokio::test]
async fn a_stopped_group_leaves_only_whole_segments() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let folder = temp.path().join("transcodes");
    std::fs::create_dir_all(&folder).expect("folder");
    let source = source(&ffmpeg, temp.path(), 240);
    let manager = manager();
    let job = manager
        .start(&ffmpeg, start(&folder, plan(&source, &folder, 120, 30)))
        .await
        .expect("the group starts");
    for _ in 0..600 {
        if job.chunk_status(30).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        job.chunk_status(30).is_some(),
        "a second worker took chunk 30"
    );
    manager.kill_jobs("device", None, JobFiles::Keep).await;
    assert!(job.has_exited());
    let mut kept = 0;
    for index in 0..120 {
        let path = folder.join(format!("main{index}.ts"));
        if path.exists() {
            kept += 1;
            let seconds = duration(&ffmpeg, &path);
            assert!(
                (1.95..=2.05).contains(&seconds),
                "segment {index} is whole: {seconds} s"
            );
        }
    }
    assert!(kept > 0, "the whole segments stay");
}

#[tokio::test]
async fn a_group_learns_each_workers_speed() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let folder = temp.path().join("transcodes");
    std::fs::create_dir_all(&folder).expect("folder");
    let source = source(&ffmpeg, temp.path(), 120);
    let speeds = Arc::new(EncoderSpeeds::default());
    let key = SpeedKey {
        height_class: SpeedKey::height_class(360),
        source_codec: "mpeg2video".to_owned(),
        encoder: "libx264".to_owned(),
        preset: EncoderPreset::Ultrafast,
        others: 0,
        workers: SpeedKey::workers(2),
    };
    let mut group = start(&folder, plan(&source, &folder, 60, 10));
    group.learning = Some(SpeedLearning {
        store: Arc::clone(&speeds),
        key: key.clone(),
    });
    let job = manager()
        .start(&ffmpeg, group)
        .await
        .expect("the group starts");
    tokio::time::timeout(Duration::from_secs(120), job.wait_exit())
        .await
        .expect("the group finishes");
    assert_eq!(job.exit_code(), Some(0));
    let learned = speeds.speed(&key).expect("the group's speed is learned");
    assert_eq!(learned.runs, 1);
    assert!(
        learned.speed > 1.0,
        "a small picture at ultrafast outruns real time: {learned:?}"
    );
}
