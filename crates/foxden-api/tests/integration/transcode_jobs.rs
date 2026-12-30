//! Playback reports and `DELETE /Videos/ActiveEncodings` reaching the
//! ffmpeg jobs (real jellyfin-ffmpeg; skipped when it is not installed).

use crate::common;

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;

use axum::http::Method;
use axum::http::StatusCode;
use common::Fixture;
use foxden_media::ffmpeg_binary::FfmpegBinary;
use foxden_media::ffmpeg_command::FfmpegCommand;
use foxden_media::job_pacing::JobPacing;
use foxden_media::transcode_manager::JobStart;
use foxden_media::transcoding_job::JobIdentity;
use foxden_media::transcoding_job::TranscodingJob;
use foxden_media::transcoding_job::TranscodingJobKind;
use foxden_os::Confinement;
use foxden_os::Priority;
use serde_json::json;
use sqlx::PgPool;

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

/// A live test pattern into HLS for `session`, in `folder`.
async fn start(
    f: &Fixture,
    ffmpeg: &FfmpegBinary,
    folder: &Path,
    session: &str,
) -> Arc<TranscodingJob> {
    let playlist = folder.join(format!("{session}.m3u8"));
    let command = format!(
        "-hide_banner -re -f lavfi -i testsrc=size=160x90:rate=10 -c:v libx264 -preset ultrafast -g 10 -f hls -hls_time 1 -hls_list_size 0 {}",
        playlist.display()
    );
    let start = JobStart {
        identity: JobIdentity {
            kind: TranscodingJobKind::Hls,
            path: playlist,
            play_session_id: Some(session.to_owned()),
            device_id: Some("admin-dev".to_owned()),
            live_stream_id: None,
            user_id: None,
            item_id: foxden_core::ItemId::from_uuid(uuid::Uuid::nil()),
        },
        command: FfmpegCommand {
            arguments: command.split(' ').map(str::to_owned).collect(),
            working_directory: None,
            log_file: folder.join(format!("{session}.log")),
            runtime_ticks: None,
            start_ticks: None,
            confinement: confined_to(folder),
        },
        wait_for: None,
        settle: Duration::ZERO,
        pacing: JobPacing::default(),
        learning: None,
        playback_steps: None,
        parallel: None,
    };
    f.transcodes
        .start(ffmpeg, start)
        .await
        .expect("ffmpeg starts")
}

#[foxden_test_database::test]
async fn reports_and_stops_reach_the_jobs(pool: PgPool) {
    let Some(ffmpeg) = ffmpeg() else { return };
    let f = common::fixture(pool).await;
    let temp = tempfile::tempdir().expect("temp dir");
    let item = f.heat.id.to_string();

    let first = start(&f, &ffmpeg, temp.path(), "one").await;
    let progress = json!({"ItemId": item, "PlaySessionId": "ONE", "IsPaused": true});
    let (status, _) =
        common::post(&f, "admin-token", "/Sessions/Playing/Progress", &progress).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        first.user_paused(),
        "progress pings the play session's jobs"
    );
    let ping = "/Sessions/Playing/Ping?playSessionId=one";
    let (status, _) = common::send(&f, Method::POST, "admin-token", ping, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(f.transcodes.job_for_session("one").is_some());

    let stop = "/Videos/ActiveEncodings?deviceId=ADMIN-DEV&playSessionId=one";
    let (status, _) = common::send(&f, Method::DELETE, "admin-token", stop, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(first.has_exited(), "killed before the answer");
    assert!(f.transcodes.job_for_session("one").is_none());
    // The files go 1.5 s after the answer, as in Jellyfin.
    let deadline = Instant::now() + Duration::from_secs(10);
    while temp.path().join("one.m3u8").exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!temp.path().join("one.m3u8").exists(), "files deleted");
    assert!(!temp.path().join("one0.ts").exists());

    let second = start(&f, &ffmpeg, temp.path(), "two").await;
    let stopped = json!({"ItemId": item, "PlaySessionId": "two"});
    let (status, _) = common::post(&f, "admin-token", "/Sessions/Playing/Stopped", &stopped).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(second.has_exited(), "a stopped playback kills its jobs");
    assert!(f.transcodes.active_jobs().is_empty());
}
