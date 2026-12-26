//! The transcode manager running real jellyfin-ffmpeg (skipped when it is
//! not installed here).

use std::path::Path;
use std::path::PathBuf;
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
use foxden_media::transcode_manager;
use foxden_media::transcode_manager::JobFiles;
use foxden_media::transcode_manager::JobStart;
use foxden_media::transcode_manager::TranscodeError;
use foxden_media::transcode_manager::TranscodeManager;
use foxden_media::transcode_manager::TranscodeTimings;
use foxden_media::transcoding_job::JobIdentity;
use foxden_media::transcoding_job::TranscodingJobKind;
use foxden_os::Confinement;
use foxden_os::Priority;

fn ffmpeg() -> Option<FfmpegBinary> {
    let dir = PathBuf::from(std::env::var_os("JELLYFIN_FFMPEG_DIR")?);
    let ffmpeg = dir.join("ffmpeg");
    if !ffmpeg.exists() {
        return None;
    }
    let found = FfmpegBinary::find(Some(&ffmpeg.to_string_lossy()), None);
    Some(found.expect("jellyfin-ffmpeg is valid"))
}

fn timings() -> TranscodeTimings {
    TranscodeTimings {
        progressive_ping: Duration::from_millis(400),
        hls_ping: Duration::from_millis(400),
        delete_delay: Duration::from_millis(50),
        throttle_interval: Duration::from_millis(200),
        segment_clean_interval: Duration::from_millis(200),
        segment_delete_delay: Duration::from_millis(50),
    }
}

fn fast() -> Arc<TranscodeManager> {
    let settings = Arc::new(PacingSettings::default);
    Arc::new(TranscodeManager::new_with_timings(settings, timings()))
}

fn arguments(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

/// A live test pattern into HLS: `<folder>/abc.m3u8` and `abc<n>.ts`.
/// ffmpeg confined to `folder` (its input and output), as the server
/// confines it (`foxden_os::Confinement`).
fn confined_to(folder: &Path) -> Confinement {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR")
        .map(PathBuf::from)
        .expect("JELLYFIN_FFMPEG_DIR is set (the caller found ffmpeg)");
    Confinement::for_program(&dir.join("ffmpeg"), Priority::Normal).write(folder)
}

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
            user_id: None,
            item_id: foxden_core::ItemId::from_uuid(uuid::Uuid::nil()),
        },
        command: FfmpegCommand {
            arguments: arguments(&command),
            working_directory: None,
            log_file: folder.join("ffmpeg.log"),
            runtime_ticks: Some(600_000_000),
            start_ticks: None,
            confinement: confined_to(folder),
        },
        wait_for: None,
        settle: Duration::ZERO,
        pacing: JobPacing::default(),
        learning: None,
        playback_steps: None,
        parallel: None,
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
    let manager = Arc::new(TranscodeManager::new(Arc::new(PacingSettings::default)));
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

    // Another play session of the device is not touched, nor this one
    // from another device; the device's is.
    manager
        .kill_jobs("device-1", Some("session-2"), JobFiles::Delete)
        .await;
    assert!(!job.has_exited());
    manager
        .kill_jobs("device-2", Some("session-1"), JobFiles::Delete)
        .await;
    assert!(!job.has_exited(), "another device may not stop the job");
    manager.kill_jobs("DEVICE-1", None, JobFiles::Delete).await;
    assert!(job.has_exited());
    assert!(manager.active_jobs().is_empty());
    assert_eq!(names(&folder), ["ffmpeg.log", "other.ts"]);
    let log = std::fs::read_to_string(folder.join("ffmpeg.log")).expect("log");
    assert!(log.contains("-f hls"), "the command line");
    assert!(log.contains("frame="), "stderr lines");
}

/// A job whose ffmpeg has finished stays listed until its client stops,
/// but no longer counts as an encode sharing the CPU (ADR 0024).
#[tokio::test]
async fn finished_encodes_are_not_counted_as_running() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let live_folder = temp.path().join("live");
    let done_folder = temp.path().join("done");
    let manager = Arc::new(TranscodeManager::new(Arc::new(PacingSettings::default)));
    let live = manager
        .start(&ffmpeg, hls_start(&live_folder, "session-1"))
        .await
        .expect("ffmpeg starts");
    let mut short = hls_start(&done_folder, "session-2");
    let command = format!(
        "-hide_banner -f lavfi -i testsrc=size=160x90:rate=10:duration=1 -c:v libx264 -preset ultrafast -g 10 -f hls -hls_time 1 -hls_list_size 0 -hls_segment_filename {} {}",
        done_folder.join("abc%d.ts").display(),
        done_folder.join("abc.m3u8").display()
    );
    short.command.arguments = arguments(&command);
    short.identity.device_id = Some("device-2".to_owned());
    let done = manager.start(&ffmpeg, short).await.expect("ffmpeg starts");
    wait_until("the short encode ends", || done.has_exited()).await;

    assert_eq!(
        manager.active_jobs().len(),
        2,
        "the finished job stays listed"
    );
    assert_eq!(manager.running_encodes(), 1);

    manager.kill_jobs("device-1", None, JobFiles::Delete).await;
    assert!(live.has_exited());
    assert_eq!(manager.running_encodes(), 0);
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
    // The timer fires 400 ms after the last ping; ffmpeg (reading an
    // endless pattern, so it never ends by itself) then gets `q` and up
    // to five seconds to quit, which under the whole suite's load takes
    // longer than the second this used to allow.
    wait_until(
        "a play session's job times out even during requests",
        || job.has_exited(),
    )
    .await;
    assert!(manager.active_jobs().is_empty());
    // Its files go `delete_delay` after it stopped.
    wait_until("its files are deleted", || {
        names(temp.path()) == ["ffmpeg.log"]
    })
    .await;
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

#[test]
fn emptying_the_transcode_folder_follows_no_link() {
    let temp = tempfile::tempdir().expect("temp dir");
    let folder = temp.path().join("transcodes");
    let elsewhere = temp.path().join("media");
    std::fs::create_dir_all(&folder).expect("folder");
    std::fs::create_dir_all(&elsewhere).expect("folder");
    std::fs::write(elsewhere.join("film.mkv"), b"film").expect("file");
    std::os::unix::fs::symlink(&elsewhere, folder.join("link")).expect("link");
    transcode_manager::empty_transcode_folder(&folder);
    assert!(elsewhere.join("film.mkv").exists(), "the target is kept");
    assert!(
        std::fs::symlink_metadata(folder.join("link")).is_err(),
        "the link itself goes"
    );
}

/// A test pattern into one-second HLS segments as fast as ffmpeg can.
fn fast_hls_start(folder: &Path, session: &str, pacing: JobPacing) -> JobStart {
    let mut start = hls_start(folder, session);
    let command = format!(
        "-hide_banner -f lavfi -i testsrc=size=160x90:rate=10:duration=36000 -c:v libx264 -preset ultrafast -g 10 -f hls -hls_time 1 -hls_list_size 0 -hls_segment_filename {} {}",
        folder.join("abc%d.ts").display(),
        folder.join("abc.m3u8").display()
    );
    start.command.arguments = arguments(&command);
    start.command.runtime_ticks = Some(360_000_000_000);
    start.pacing = pacing;
    start
}

/// Waits up to 30 s: the encodes share the machine with the whole test
/// suite.
async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..600 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting until {what}");
}

#[tokio::test]
async fn the_throttler_pauses_ffmpeg_ahead_of_the_client() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let settings = Arc::new(|| PacingSettings {
        enable_throttling: true,
        throttle_delay_seconds: 0,
        ..PacingSettings::default()
    });
    let manager = Arc::new(TranscodeManager::new_with_timings(settings, timings()));
    let pacing = JobPacing {
        throttle: true,
        segment_length_seconds: None,
    };
    let job = manager
        .start(&ffmpeg, fast_hls_start(temp.path(), "t", pacing))
        .await
        .expect("ffmpeg starts");
    job.set_download_position(1);
    wait_until("paused", || job.throttle_paused()).await;
    let ahead = job.progress().position_ticks.expect("position");
    assert!(ahead >= 600_000_000, "paused at least 60 s ahead: {ahead}");
    // At full speed ffmpeg's reports and a segment it was writing trail
    // the pause; let both settle (longer under load).
    let mut files = names(temp.path()).len();
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = names(temp.path()).len();
        if now == files {
            break;
        }
        files = now;
    }
    let held = job.progress().position_ticks.expect("position");
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(names(temp.path()).len(), files, "no segments while paused");
    assert_eq!(job.progress().position_ticks, Some(held), "ffmpeg holds");

    job.set_download_position(held);
    wait_until("resumed", || !job.throttle_paused()).await;
    wait_until("writing again", || names(temp.path()).len() > files).await;

    wait_until("paused again", || job.throttle_paused()).await;
    let started = std::time::Instant::now();
    manager
        .kill_jobs("device-1", Some("t"), JobFiles::Delete)
        .await;
    assert!(job.has_exited());
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "resumed, then quit on q: {:?}",
        started.elapsed()
    );
    assert!(!job.throttle_paused(), "resumed before q");
}

#[tokio::test]
async fn the_cleaner_deletes_segments_behind_the_client() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let settings = Arc::new(|| PacingSettings {
        enable_segment_deletion: true,
        segment_keep_seconds: 0,
        ..PacingSettings::default()
    });
    let manager = Arc::new(TranscodeManager::new_with_timings(settings, timings()));
    let pacing = JobPacing {
        throttle: false,
        segment_length_seconds: Some(1),
    };
    let job = manager
        .start(&ffmpeg, fast_hls_start(temp.path(), "c", pacing))
        .await
        .expect("ffmpeg starts");
    let segment = |index: u32| temp.path().join(format!("abc{index}.ts"));
    wait_until("45 segments", || segment(45).exists()).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(
        segment(0).exists(),
        "nothing deleted without a download position"
    );

    // 60 s downloaded, 20 s kept (the minimum): segments 0 to 40 go.
    job.set_download_position(600_000_000);
    wait_until("segment 0 deleted", || !segment(0).exists()).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!segment(40).exists());
    assert!(segment(41).exists());
    assert!(temp.path().join("abc.m3u8").exists(), "the playlist stays");
    manager
        .kill_jobs("device-1", Some("c"), JobFiles::Delete)
        .await;
}

#[tokio::test]
async fn a_finished_encode_teaches_its_speed() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let folder = temp.path().join("transcodes");
    std::fs::create_dir_all(&folder).expect("folder");
    let output = folder.join("abc.ts");
    let speeds = Arc::new(EncoderSpeeds::open(
        &temp.path().join("speeds.txt"),
        "test host",
    ));
    let key = SpeedKey {
        height_class: SpeedKey::height_class(90),
        source_codec: "rawvideo".to_owned(),
        encoder: "libx264".to_owned(),
        preset: EncoderPreset::Ultrafast,
        others: 0,
        workers: 1,
    };
    let command = format!(
        "-hide_banner -f lavfi -i testsrc=size=160x90:rate=10:duration=20 -c:v libx264 -preset ultrafast -f mpegts {}",
        output.display()
    );
    let start = JobStart {
        identity: JobIdentity {
            kind: TranscodingJobKind::Progressive,
            path: output,
            play_session_id: Some("session-1".to_owned()),
            device_id: Some("device-1".to_owned()),
            live_stream_id: None,
            user_id: None,
            item_id: foxden_core::ItemId::from_uuid(uuid::Uuid::nil()),
        },
        command: FfmpegCommand {
            arguments: arguments(&command),
            working_directory: None,
            log_file: folder.join("ffmpeg.log"),
            runtime_ticks: Some(200_000_000),
            start_ticks: None,
            confinement: confined_to(&folder),
        },
        wait_for: None,
        settle: Duration::ZERO,
        pacing: JobPacing::default(),
        learning: Some(SpeedLearning {
            store: Arc::clone(&speeds),
            key: key.clone(),
        }),
        playback_steps: None,
        parallel: None,
    };
    let manager = Arc::new(TranscodeManager::new(Arc::new(PacingSettings::default)));
    let _job = manager.start(&ffmpeg, start).await.expect("ffmpeg starts");
    wait_until("the speed is learned", || speeds.speed(&key).is_some()).await;
    let learned = speeds.speed(&key).expect("learned");
    assert!(
        learned.speed > 1.0,
        "a tiny picture encodes fast: {learned:?}"
    );
    // Learned in memory first, then written: wait for the file.
    let file = temp.path().join("speeds.txt");
    wait_until("kept on disk", || {
        EncoderSpeeds::open(&file, "test host").speed(&key) == Some(learned)
    })
    .await;
}

#[tokio::test]
async fn a_running_encode_reports_its_recent_speed() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let folder = temp.path().join("transcodes");
    let mut start = hls_start(&folder, "session-1");
    start.learning = Some(SpeedLearning {
        store: Arc::new(EncoderSpeeds::default()),
        key: SpeedKey {
            height_class: SpeedKey::height_class(90),
            source_codec: "rawvideo".to_owned(),
            encoder: "libx264".to_owned(),
            preset: EncoderPreset::Ultrafast,
            others: 0,
            workers: 1,
        },
    });
    start.playback_steps = Some(EncoderPreset::Ultrafast);
    let manager = fast();
    let job = manager.start(&ffmpeg, start).await.expect("ffmpeg starts");
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let encode = job.running_encode().expect("a steppable encode");
    let speed = encode.recent_speed.expect("measured over the last seconds");
    assert!(
        (0.7..1.3).contains(&speed),
        "read at the native rate: {speed}"
    );
    assert!(encode.running_for >= Duration::from_secs(4));
    manager.kill_jobs("device-1", None, JobFiles::Delete).await;
}

#[tokio::test]
async fn a_start_given_up_on_is_stopped_by_its_timer() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let manager = fast();
    let mut start = hls_start(temp.path(), "given-up");
    // An output that never appears: the start waits until dropped.
    start.wait_for = Some(temp.path().join("never.ts"));
    let waited =
        tokio::time::timeout(Duration::from_millis(500), manager.start(&ffmpeg, start)).await;
    assert!(waited.is_err(), "the start was still waiting");
    assert_eq!(
        manager.active_jobs().len(),
        1,
        "ffmpeg runs on for a moment"
    );
    let mut stopped = false;
    for _ in 0..50 {
        if manager.active_jobs().is_empty() {
            stopped = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(stopped, "the kill timer stops a job nobody received");
}

#[tokio::test]
async fn jobs_past_the_servers_cap_are_refused() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let settings = Arc::new(PacingSettings::default);
    let manager =
        Arc::new(TranscodeManager::new_with_timings(settings, timings()).with_encode_limit(1));
    assert_eq!(manager.encode_limit(), 1);
    let first_folder = temp.path().join("first");
    let second_folder = temp.path().join("second");
    let first = manager
        .start(&ffmpeg, hls_start(&first_folder, "first"))
        .await
        .expect("ffmpeg starts");
    let refused = manager
        .start(&ffmpeg, hls_start(&second_folder, "second"))
        .await
        .expect_err("past the cap");
    assert!(
        matches!(refused, TranscodeError::Busy { limit: 1 }),
        "{refused:?}"
    );
    // A stopped job frees its place.
    manager
        .kill_jobs("device-1", Some("first"), JobFiles::Delete)
        .await;
    assert!(first.has_exited(), "stopped");
    let second = manager
        .start(&ffmpeg, hls_start(&second_folder, "second"))
        .await
        .expect("room again");
    assert!(!second.has_exited(), "the second runs");
    manager.kill_jobs("device-1", None, JobFiles::Delete).await;
}

#[tokio::test]
async fn a_restart_kills_the_old_job_at_once() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let temp = tempfile::tempdir().expect("temp dir");
    let folder = temp.path().join("transcodes");
    let manager = fast();
    let job = manager
        .start(&ffmpeg, hls_start(&folder, "seek"))
        .await
        .expect("ffmpeg starts");
    manager
        .kill_jobs("device-1", Some("seek"), JobFiles::Keep)
        .await;
    assert!(job.has_exited(), "stopped");
    assert_eq!(
        job.exit_code(),
        None,
        "killed by a signal, not asked to quit"
    );
    assert!(folder.join("abc.m3u8").exists(), "its files kept");
}
