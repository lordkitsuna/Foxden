//! The transcode manager running real jellyfin-ffmpeg (skipped when it is
//! not installed here).

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use jf_media::ffmpeg_command::FfmpegCommand;
use jf_media::transcode_manager;
use jf_media::transcode_manager::JobFiles;
use jf_media::transcode_manager::JobStart;
use jf_media::transcode_manager::TranscodeError;
use jf_media::transcode_manager::TranscodeManager;
use jf_media::transcode_manager::TranscodeTimings;
use jf_media::transcoding_job::JobIdentity;
use jf_media::transcoding_job::TranscodingJobKind;

fn ffmpeg() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

fn fast() -> Arc<TranscodeManager> {
    Arc::new(TranscodeManager::with_timings(TranscodeTimings {
        progressive_ping: Duration::from_millis(400),
        hls_ping: Duration::from_millis(400),
        delete_delay: Duration::from_millis(50),
    }))
}

fn arguments(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

/// A live test pattern into HLS: `<folder>/abc.m3u8` and `abc<n>.ts`.
fn hls_start(folder: &Path, session: &str) -> JobStart {
    let playlist = folder.join("abc.m3u8");
    let command = format!(
        "-hide_banner -re -f lavfi -i testsrc=size=160x90:rate=10 -c:v libx264 -preset ultrafast -g 10 -f hls -hls_time 1 -hls_list_size 0 -hls_segment_filename {} {}",
        folder.join("abc%d.ts").display(),
        playlist.display()
    );
    JobStart {
        identity: JobIdentity {
            kind: TranscodingJobKind::Hls,
            path: playlist,
            play_session_id: Some(session.to_owned()),
            device_id: Some("device-1".to_owned()),
            live_stream_id: None,
        },
        command: FfmpegCommand {
            arguments: arguments(&command),
            working_directory: None,
            log_file: folder.join("ffmpeg.log"),
            runtime_ticks: Some(600_000_000),
            start_ticks: None,
        },
        wait_for: None,
        settle: Duration::ZERO,
    }
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn an_hls_job_runs_until_stopped_and_leaves_no_files() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let folder = temp.path().join("transcodes");
    let manager = Arc::new(TranscodeManager::new());
    let job = manager
        .start(&ffmpeg, hls_start(&folder, "Session-1"))
        .await
        .expect("ffmpeg starts");
    assert!(
        folder.join("abc.m3u8").exists(),
        "start waits for the playlist"
    );
    std::fs::write(folder.join("other.ts"), b"x").expect("unrelated file");
    let found = manager
        .job_for_session("session-1")
        .expect("found ignoring case");
    assert!(Arc::ptr_eq(&found, &job));
    let by_path = manager.job_for_path(&folder.join("ABC.m3u8"), TranscodingJobKind::Hls);
    assert!(by_path.is_some(), "paths match ignoring case");
    assert!(
        manager
            .job_for_path(&folder.join("abc.m3u8"), TranscodingJobKind::Progressive)
            .is_none()
    );
    assert_eq!(job.active_requests(), 1);

    tokio::time::sleep(Duration::from_millis(1500)).await;
    let progress = job.progress();
    assert!(progress.framerate.is_some(), "{progress:?}");
    assert!(
        progress.position_ticks.is_some_and(|ticks| ticks > 0),
        "{progress:?}"
    );

    // Another play session of the device is not touched; the device's is.
    manager
        .kill_jobs("device-1", Some("session-2"), JobFiles::Delete)
        .await;
    assert!(!job.has_exited());
    manager.kill_jobs("DEVICE-1", None, JobFiles::Delete).await;
    assert!(job.has_exited());
    assert!(manager.active_jobs().is_empty());
    assert_eq!(names(&folder), ["ffmpeg.log", "other.ts"]);
    let log = std::fs::read_to_string(folder.join("ffmpeg.log")).expect("log");
    assert!(log.contains("-f hls"), "the command line");
    assert!(log.contains("frame="), "stderr lines");
}

#[tokio::test]
async fn pings_keep_an_hls_job_alive() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let manager = fast();
    let job = manager
        .start(&ffmpeg, hls_start(temp.path(), "s"))
        .await
        .expect("ffmpeg starts");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        !job.has_exited(),
        "no timer while the starting request runs"
    );
    manager.end_request(&job);
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        manager.ping("S", Some(true));
    }
    assert!(
        manager.job_for_session("s").is_some(),
        "pinged within the timeout"
    );
    assert!(job.user_paused());
    let request = manager
        .begin_request(&temp.path().join("abc.m3u8"), TranscodingJobKind::Hls)
        .expect("job");
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(
        job.has_exited(),
        "a play session's job times out even during requests"
    );
    assert!(manager.active_jobs().is_empty());
    assert_eq!(names(temp.path()), ["ffmpeg.log"]);
    manager.end_request(&request);
}

#[tokio::test]
async fn progressive_check_ins_do_not_start_the_timer() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let output = temp.path().join("out.ts");
    let command = format!(
        "-hide_banner -re -f lavfi -i testsrc=size=160x90:rate=10 -c:v libx264 -preset ultrafast -f mpegts {}",
        output.display()
    );
    let mut start = hls_start(temp.path(), "p");
    start.identity.kind = TranscodingJobKind::Progressive;
    start.identity.path.clone_from(&output);
    start.command.arguments = arguments(&command);
    start.settle = Duration::from_millis(200);
    let manager = fast();
    let job = manager.start(&ffmpeg, start).await.expect("ffmpeg starts");
    manager.ping("p", None);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(
        manager.job_for_session("p").is_some(),
        "a check-in alone arms nothing"
    );
    manager.end_request(&job);
    tokio::time::sleep(Duration::from_millis(250)).await;
    manager.ping("p", None);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        manager.job_for_session("p").is_some(),
        "a check-in moves the started timer"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(manager.job_for_session("p").is_none(), "killed");
    job.wait_exit().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!output.exists());
}

#[tokio::test]
async fn a_failing_ffmpeg_is_an_error() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let mut start = hls_start(temp.path(), "f");
    start.command.arguments = arguments("-hide_banner -f lavfi -i nosuchfilter -f hls out.m3u8");
    let manager = fast();
    let error = manager.start(&ffmpeg, start).await.expect_err("fails");
    assert!(
        matches!(error, TranscodeError::Exited { code: Some(code) } if code != 0),
        "{error}"
    );
    assert!(manager.active_jobs().is_empty());
}

#[test]
fn the_transcode_folder_is_emptied() {
    let temp = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir_all(temp.path().join("a/b")).expect("folders");
    std::fs::write(temp.path().join("x.ts"), b"x").expect("file");
    std::fs::write(temp.path().join("a/b/y.ts"), b"y").expect("file");
    transcode_manager::empty_transcode_folder(temp.path());
    assert!(!temp.path().join("x.ts").exists());
    assert!(!temp.path().join("a/b/y.ts").exists());
    assert!(
        temp.path().join("a/b").is_dir(),
        "folders stay, as in Jellyfin"
    );
}
