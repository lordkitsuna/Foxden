//! `/System/Configuration`: the server configuration, named
//! configurations, default metadata options and the branding update.

use crate::common;

use axum::http::StatusCode;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).expect("JSON")
}

#[foxden_test_database::test]
async fn the_server_configuration_is_replaced_whole(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, _) = common::get(&f, "erin-token", "/System/Configuration").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators read it");
    let (status, body) = common::get(&f, "admin-token", "/System/Configuration").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&body)["LogFileRetentionDays"], 3);
    let (status, _) = common::post(&f, "erin-token", "/System/Configuration", &json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "administrators write it");

    let mut changed = (*f.config.server()).clone();
    changed.max_resume_pct = 80;
    f.config.save_server(changed).expect("saves");
    let update = json!({"logFileRetentionDays": 7, "ServerName": "Den"});
    let (status, body) = common::post(&f, "admin-token", "/System/Configuration", &update).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, body) = common::get(&f, "admin-token", "/System/Configuration").await;
    let saved = json_of(&body);
    assert_eq!(
        saved["LogFileRetentionDays"], 7,
        "named properties, any case"
    );
    assert_eq!(saved["ServerName"], "Den");
    assert_eq!(
        saved["MaxResumePct"], 90,
        "left out: the constructor's default"
    );
    assert_eq!(saved["CorsHosts"], json!(["*"]));

    let missing = json!({"MetadataPath": "/nonexistent/metadata"});
    let (status, _) = common::post(&f, "admin-token", "/System/Configuration", &missing).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "DirectoryNotFoundException");
    assert_eq!(
        f.config.server().log_file_retention_days,
        7,
        "nothing saved"
    );
}

#[foxden_test_database::test]
async fn metadata_and_cache_paths_stay_out_of_the_media(pool: PgPool) {
    let f = common::fixture(pool).await;
    let media = tempfile::tempdir().expect("temp dir");
    let season = media.path().join("Season 1");
    std::fs::create_dir(&season).expect("a folder");
    let mut movies = f
        .database
        .libraries()
        .get(f.movies.id)
        .await
        .expect("query")
        .expect("the library");
    movies.options.path_infos = vec![foxden_core::MediaPathInfo::new(
        &media.path().to_string_lossy(),
    )];
    f.database
        .libraries()
        .update_options(movies.id, &movies.options)
        .await
        .expect("a media folder");
    for field in ["MetadataPath", "CachePath"] {
        for folder in [media.path(), season.as_path()] {
            let body = json!({ field: folder });
            let (status, answer) =
                common::post(&f, "admin-token", "/System/Configuration", &body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{field} {body}: {answer}");
            assert!(answer.contains(field), "{answer}");
        }
    }
    let left: Vec<_> = std::fs::read_dir(media.path()).expect("lists").collect();
    assert_eq!(left.len(), 1, "no probe file was written into the media");
    assert_eq!(f.config.server().metadata_path, "", "nothing saved");

    let own = tempfile::tempdir().expect("temp dir");
    let body = json!({ "MetadataPath": own.path() });
    let (status, answer) = common::post(&f, "admin-token", "/System/Configuration", &body).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "a folder of its own: {answer}"
    );
}

#[foxden_test_database::test]
async fn named_configurations(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (status, body) = common::get(&f, "erin-token", "/System/Configuration/encoding").await;
    assert_eq!(status, StatusCode::OK);
    let encoding = json_of(&body);
    assert_eq!(encoding["H264Crf"], 23, "{encoding}");
    assert_eq!(encoding["DownMixStereoAlgorithm"], "Dave750", "ADR 0011");
    assert_eq!(encoding["HardwareDecodingCodecs"], json!(["h264", "vc1"]));
    assert_eq!(encoding["EncoderAppPathDisplay"], Value::Null, "no paths");
    assert_eq!(encoding["TranscodingTempPath"], Value::Null);
    for (key, status) in [
        ("branding", StatusCode::OK),
        ("network", StatusCode::FORBIDDEN),
        ("livetv", StatusCode::FORBIDDEN),
        ("nothing", StatusCode::NOT_FOUND),
    ] {
        let uri = format!("/System/Configuration/{key}");
        let (answer, _) = common::get(&f, "erin-token", &uri).await;
        assert_eq!(answer, status, "{key}, as a user");
    }

    let crf = json!({"H264Crf": 20});
    let (status, body) =
        common::post(&f, "admin-token", "/System/Configuration/Encoding", &crf).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (_, body) = common::get(&f, "admin-token", "/System/Configuration/encoding").await;
    let encoding = json_of(&body);
    assert_eq!(encoding["H264Crf"], 20, "saved");
    assert_eq!(
        encoding["EnableSubtitleExtraction"], true,
        "defaults for the rest"
    );
    let stored = f.config.encoding().expect("reads encoding.toml");
    assert_eq!(stored.h264_crf, 20, "what ffmpeg jobs read");

    let encoder = json!({"EncoderAppPath": "/bin/sh"});
    let (status, _) = common::post(
        &f,
        "admin-token",
        "/System/Configuration/encoding",
        &encoder,
    )
    .await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "the encoder path is fixed"
    );
    let folder = json!({"TranscodingTempPath": "/nonexistent/transcodes"});
    let (status, _) =
        common::post(&f, "admin-token", "/System/Configuration/encoding", &folder).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the folder must exist");
    let folder = json!({"TranscodingTempPath": "/"});
    let (status, body) =
        common::post(&f, "admin-token", "/System/Configuration/encoding", &folder).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a folder emptied at every start holds no server folder: {body}"
    );
    assert!(body.contains("TranscodingTempPath"), "{body}");

    let (status, body) = common::get(&f, "admin-token", "/System/Configuration/XBMCMETADATA").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json_of(&body)["ReleaseDateFormat"],
        "yyyy-MM-dd",
        "keys ignore case"
    );
    let (status, body) = common::get(&f, "admin-token", "/System/Configuration/livetv").await;
    assert_eq!(
        json_of(&body)["RecordingPostProcessorArguments"],
        "\"{path}\"",
        "{status}"
    );
    let (status, _) = common::get(&f, "admin-token", "/System/Configuration/nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "ResourceNotFoundException");
    let (status, _) =
        common::post(&f, "admin-token", "/System/Configuration/nope", &json!({})).await;
    assert_eq!(
        status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "First() finds none"
    );
    let (status, _) = common::post(
        &f,
        "erin-token",
        "/System/Configuration/metadata",
        &json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let wrong = json!({"UseFileCreationTimeForDateAdded": [1]});
    let (status, _) =
        common::post(&f, "admin-token", "/System/Configuration/metadata", &wrong).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "does not fit the type");
}

#[foxden_test_database::test]
async fn branding_keeps_the_uploaded_splashscreen(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut branding = (*f.config.branding()).clone();
    branding.splashscreen_location = Some("/data/splashscreen-upload.png".to_owned());
    f.config.save_branding(branding).expect("saves");
    let update = json!({"LoginDisclaimer": "Hi", "SplashscreenEnabled": true});
    let (status, body) =
        common::post(&f, "admin-token", "/System/Configuration/Branding", &update).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, body) = common::get(&f, "admin-token", "/System/Configuration/Branding").await;
    assert_eq!(status, StatusCode::OK, "GET on the literal path: {body}");
    let branding = json_of(&body);
    assert_eq!(branding["LoginDisclaimer"], "Hi");
    assert_eq!(branding["SplashscreenEnabled"], true);
    assert_eq!(
        branding["SplashscreenLocation"], "/data/splashscreen-upload.png",
        "kept"
    );

    // Through `{key}` (an escaped letter misses the literal route), a
    // posted location is ignored too (audit 2026-12-25).
    let update = json!({"SplashscreenLocation": "/etc/passwd"});
    for path in [
        "/System/Configuration/%62randing",
        "/System/Configuration/Branding",
    ] {
        let (status, body) = common::post(&f, "admin-token", path, &update).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{path}: {body}");
        assert_eq!(
            f.config.branding().splashscreen_location.as_deref(),
            Some("/data/splashscreen-upload.png"),
            "{path}: only the upload sets the location"
        );
    }

    let (status, body) = common::get(
        &f,
        "admin-token",
        "/System/Configuration/MetadataOptions/Default",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json_of(&body)["DisabledMetadataFetchers"], json!([]));
    let (status, _) = common::get(
        &f,
        "erin-token",
        "/System/Configuration/MetadataOptions/Default",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
