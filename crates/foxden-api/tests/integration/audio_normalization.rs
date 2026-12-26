//! `AudioNormalizationTask` (P23.8c): tracks and albums measured with the
//! real jellyfin-ffmpeg decoding (skipped when it is not installed), and
//! `NormalizationGain` in their DTOs.

use std::path::Path;
use std::process::Command;
use std::process::Stdio;
use std::time::Duration;

use axum::http::StatusCode;
use foxden_core::AudioData;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::LibraryType;
use foxden_core::MediaType;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use crate::common;
use crate::common::Fixture;

/// `seconds` of a stereo 1 kHz sine at `amplitude` as FLAC at `path`.
fn sine(ffmpeg: &Path, path: &Path, amplitude: f64, seconds: u32) {
    let wave = format!("{amplitude}*sin(2*PI*1000*t)");
    // `-y`: ffmpeg asks before overwriting, and waits on stdin for it.
    let status = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
        ])
        .arg(format!("aevalsrc={wave}|{wave}:s=48000:d={seconds}"))
        .arg(path)
        .stdin(Stdio::null())
        .status()
        .expect("ffmpeg runs");
    assert!(status.success(), "made {}", path.display());
}

/// A track at `path` under `parent` with its audio stream stored.
async fn add_track(
    f: &Fixture,
    library: &Item,
    parent: &Item,
    path: &Path,
    gain: Option<f32>,
) -> Item {
    let path = path.to_string_lossy();
    let mut track = common::item(ItemKind::Audio, &path, "Track", Some(parent));
    track.links.top_parent_id = Some(library.id);
    track.is_folder = false;
    track.media_type = Some(MediaType::Audio);
    track.audio = Some(AudioData {
        normalization_gain: gain,
        ..AudioData::default()
    });
    track.file = Some(FileData::default());
    common::save_under(f, &track, parent).await;
    sqlx::query(
        "INSERT INTO media_streams (item_id, stream_index, stream_type, codec, channels, sample_rate)
         VALUES ($1, 0, 'Audio', 'flac', 2, 48000)",
    )
    .bind(track.id.as_uuid())
    .execute(f.database.pool())
    .await
    .expect("stream");
    track
}

async fn run_task(f: &Fixture) -> Value {
    let id = foxden_core::md5_guid(
        "Emby.Server.Implementations.ScheduledTasks.Tasks.AudioNormalizationTask",
    )
    .simple()
    .to_string();
    let uri = format!("/ScheduledTasks/Running/{id}");
    let (status, body) = common::post(f, "admin-token", &uri, &json!(null)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (_, body) = common::get(f, "admin-token", &format!("/ScheduledTasks/{id}")).await;
        let task: Value = serde_json::from_str(&body).expect("JSON");
        if task["State"] == "Idle" && !task["LastExecutionResult"].is_null() {
            return task;
        }
    }
    panic!("the task did not finish");
}

async fn gain(f: &Fixture, item: &Item) -> Option<f64> {
    let (status, body) = common::get(f, "admin-token", &format!("/Items/{}", item.id)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let dto: Value = serde_json::from_str(&body).expect("JSON");
    dto["NormalizationGain"].as_f64()
}

fn near(found: Option<f64>, expected: f64) -> bool {
    found.is_some_and(|found| (found - expected).abs() < 0.2)
}

#[foxden_test_database::test]
async fn tracks_and_albums_get_a_normalization_gain(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let ffmpeg = common::real_ffmpeg().expect("found").ffmpeg;
    let folder = tempfile::tempdir().expect("temp dir");
    let music = common::add_library(&f, "Music", LibraryType::Music).await;
    let album_path = folder.path().join("Album");
    let mut album = common::item(
        ItemKind::MusicAlbum,
        &album_path.to_string_lossy(),
        "Album",
        Some(&music),
    );
    album.links.top_parent_id = Some(music.id);
    common::save_under(&f, &album, &music).await;
    let files: Vec<_> = ["loud", "quiet", "single", "tagged"]
        .iter()
        .map(|name| folder.path().join(format!("{name}.flac")))
        .collect();
    // -20 and -40 LUFS: the album is the loud track (the quiet one is
    // gated out); -26 LUFS on its own.
    sine(&ffmpeg, &files[0], 0.1, 4);
    sine(&ffmpeg, &files[1], 0.01, 4);
    sine(&ffmpeg, &files[2], 0.05, 4);
    sine(&ffmpeg, &files[3], 0.05, 4);
    let loud = add_track(&f, &music, &album, &files[0], None).await;
    let quiet = add_track(&f, &music, &album, &files[1], None).await;
    let single = add_track(&f, &music, &music, &files[2], None).await;
    let tagged = add_track(&f, &music, &music, &files[3], Some(-3.5)).await;

    let task = run_task(&f).await;
    assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
    assert_eq!(task["Category"], "Library");
    assert_eq!(gain(&f, &loud).await, None, "the library does not scan");

    let libraries = f.database.libraries();
    let mut stored = libraries
        .get(music.id)
        .await
        .expect("reads")
        .expect("library");
    stored.options.enable_lufs_scan = true;
    libraries
        .update_options(music.id, &stored.options)
        .await
        .expect("saved");
    let task = run_task(&f).await;
    assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
    assert!(near(gain(&f, &loud).await, 2.0), "-18 - -20");
    assert!(near(gain(&f, &quiet).await, 22.0));
    assert!(near(gain(&f, &album).await, 2.0), "gated together");
    assert!(near(gain(&f, &single).await, 8.0));
    assert_eq!(
        gain(&f, &tagged).await,
        Some(-3.5),
        "the tag kept, not measured"
    );
}

/// An album with a track ffmpeg cannot read gets no value, and is not
/// decoded again while that file is as it was: mending the file without
/// the scan noticing changes nothing on the next run.
#[foxden_test_database::test]
async fn an_album_with_an_unreadable_track_is_not_decoded_again(pool: PgPool) {
    let Some(f) = common::fixture_with_real_ffmpeg(pool).await else {
        return;
    };
    let ffmpeg = common::real_ffmpeg().expect("found").ffmpeg;
    let folder = tempfile::tempdir().expect("temp dir");
    let music = common::add_library(&f, "Music", LibraryType::Music).await;
    let libraries = f.database.libraries();
    let mut stored = libraries
        .get(music.id)
        .await
        .expect("reads")
        .expect("library");
    stored.options.enable_lufs_scan = true;
    libraries
        .update_options(music.id, &stored.options)
        .await
        .expect("saved");
    let album_path = folder.path().join("Album");
    let mut album = common::item(
        ItemKind::MusicAlbum,
        &album_path.to_string_lossy(),
        "Album",
        Some(&music),
    );
    album.links.top_parent_id = Some(music.id);
    common::save_under(&f, &album, &music).await;
    let good_file = folder.path().join("good.flac");
    let broken_file = folder.path().join("broken.flac");
    sine(&ffmpeg, &good_file, 0.1, 4);
    std::fs::write(&broken_file, b"not audio").expect("written");
    let good = add_track(&f, &music, &album, &good_file, None).await;
    let broken = add_track(&f, &music, &album, &broken_file, None).await;

    let task = run_task(&f).await;
    assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
    assert!(near(gain(&f, &good).await, 2.0), "the readable track's own");
    assert_eq!(gain(&f, &broken).await, None);
    assert_eq!(gain(&f, &album).await, None, "no album value without it");

    // Readable now, but with the write time the failure recorded.
    let recorded = std::fs::metadata(&broken_file)
        .and_then(|metadata| metadata.modified())
        .expect("write time");
    sine(&ffmpeg, &broken_file, 0.1, 4);
    std::fs::File::options()
        .write(true)
        .open(&broken_file)
        .and_then(|file| file.set_modified(recorded))
        .expect("write time put back");
    let task = run_task(&f).await;
    assert_eq!(task["LastExecutionResult"]["Status"], "Completed", "{task}");
    assert_eq!(
        gain(&f, &broken).await,
        None,
        "not decoded again: the file is as the failure recorded it"
    );
    assert_eq!(gain(&f, &album).await, None, "nor its album");
}
