//! `/MediaSegments/{itemId}`: skippable segments from chapter names
//! (ADR 0031).

use jf_core::Chapter;
use jf_db::ItemMedia;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use crate::common;
use crate::common::Fixture;

const MINUTE: i64 = 600_000_000;

fn chapter(minutes: i64, name: &str) -> Chapter {
    Chapter {
        start_position_ticks: minutes * MINUTE,
        name: Some(name.to_owned()),
        image: None,
    }
}

/// Heat, 24 minutes long, with an anime episode's chapters.
async fn with_chapters(f: &Fixture) -> String {
    let mut heat = f.heat.clone();
    heat.run_time_ticks = Some(24 * MINUTE);
    f.database.items().save(&heat).await.expect("saves");
    let media = ItemMedia {
        chapters: vec![
            chapter(0, "Prologue"),
            chapter(1, "Opening"),
            chapter(3, "Part A"),
            chapter(21, "Ending"),
            chapter(23, "Preview"),
        ],
        ..ItemMedia::new(heat.id)
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
    heat.id.as_uuid().simple().to_string()
}

fn spans(body: &str) -> Vec<(String, i64, i64)> {
    let result: Value = serde_json::from_str(body).expect("JSON");
    result["Items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|segment| {
            (
                segment["Type"].as_str().expect("type").to_owned(),
                segment["StartTicks"].as_i64().expect("start") / MINUTE,
                segment["EndTicks"].as_i64().expect("end") / MINUTE,
            )
        })
        .collect()
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn chapters_become_segments(pool: PgPool) {
    let f = common::fixture(pool).await;
    let id = with_chapters(&f).await;
    let (status, body) = common::get(&f, "admin-token", &format!("/MediaSegments/{id}")).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    assert_eq!(
        spans(&body),
        [
            ("Intro".to_owned(), 1, 3),
            ("Outro".to_owned(), 21, 23),
            ("Preview".to_owned(), 23, 24),
        ]
    );
    let result: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(result["TotalRecordCount"], 3);
    assert_eq!(result["Items"][0]["ItemId"], json!(id));
    let uri = format!("/MediaSegments/{id}?includeSegmentTypes=Outro&includeSegmentTypes=Intro");
    let (_, body) = common::get(&f, "admin-token", &uri).await;
    assert_eq!(spans(&body).len(), 2, "only the types asked for");
    let (_, again) = common::get(&f, "admin-token", &format!("/MediaSegments/{id}")).await;
    let first: Value = serde_json::from_str(&again).expect("JSON");
    let earlier: Value = serde_json::from_str(
        &common::get(&f, "admin-token", &format!("/MediaSegments/{id}"))
            .await
            .1,
    )
    .expect("JSON");
    assert_eq!(
        first["Items"][0]["Id"], earlier["Items"][0]["Id"],
        "stable ids"
    );
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn hidden_items_and_disabled_providers(pool: PgPool) {
    let f = common::fixture(pool.clone()).await;
    let id = with_chapters(&f).await;
    let (status, _) = common::get(&f, "erin-token", &format!("/MediaSegments/{id}")).await;
    assert_eq!(
        status,
        axum::http::StatusCode::NOT_FOUND,
        "erin sees only Kids"
    );
    let missing = "00112233445566778899aabbccddeeff";
    let (status, _) = common::get(&f, "admin-token", &format!("/MediaSegments/{missing}")).await;
    assert_eq!(status, axum::http::StatusCode::NOT_FOUND);

    let provider = jf_core::md5_guid("chapter names").simple().to_string();
    let mut library = f
        .database
        .libraries()
        .get(f.movies.id)
        .await
        .expect("reads")
        .expect("library");
    library.options.disabled_media_segment_providers = vec![provider.to_uppercase()];
    f.database
        .libraries()
        .update_options(library.id, &library.options)
        .await
        .expect("saves");
    let (_, body) = common::get(&f, "admin-token", &format!("/MediaSegments/{id}")).await;
    assert!(
        spans(&body).is_empty(),
        "the library disables the provider: {body}"
    );
}
