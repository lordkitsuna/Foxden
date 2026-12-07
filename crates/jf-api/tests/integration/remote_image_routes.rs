//! `RemoteImageController`: no providers, and downloads by URL.

use crate::common;

use axum::http::Method;
use axum::http::StatusCode;
use image::RgbImage;
use jf_core::ImageSource;
use jf_core::ImageType;
use serde_json::Value;
use sqlx::PgPool;

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn there_are_no_remote_images_or_providers(pool: PgPool) {
    let f = common::fixture(pool).await;
    let heat = f.bluey.id;
    let uri = format!("/Items/{heat}/RemoteImages?type=Nonsense&startIndex=1&limit=5");
    let (status, body) = common::get(&f, "erin-token", &uri).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        result,
        serde_json::json!({"Images": [], "TotalRecordCount": 0, "Providers": []})
    );
    let providers = format!("/Items/{heat}/RemoteImages/Providers");
    assert_eq!(common::get(&f, "erin-token", &providers).await.1, "[]");
    for uri in [
        format!("/Items/{heat}/RemoteImages?limit=many"),
        format!("/Items/{heat}/RemoteImages?includeAllLanguages=1"),
    ] {
        assert_eq!(
            common::get(&f, "erin-token", &uri).await.0,
            StatusCode::BAD_REQUEST,
            "{uri}"
        );
    }
    let missing = uuid::Uuid::from_u128(99);
    let uri = format!("/Items/{missing}/RemoteImages/Providers");
    assert_eq!(
        common::get(&f, "erin-token", &uri).await.0,
        StatusCode::NOT_FOUND
    );
    let hidden = format!("/Items/{}/RemoteImages", f.heat.id);
    assert_eq!(
        common::get(&f, "erin-token", &hidden).await.0,
        StatusCode::NOT_FOUND,
        "another library: not hers to see"
    );
}

/// Serves a PNG on a local port; the image's URL.
async fn png_server() -> String {
    use axum::routing::get;
    let png = || async {
        let mut bytes = std::io::Cursor::new(Vec::new());
        RgbImage::from_pixel(20, 30, image::Rgb([9, 8, 7]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("png");
        bytes.into_inner()
    };
    let app = axum::Router::new()
        .route("/poster.png", get(png))
        .route("/text", get(|| async { "not an image" }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("http://{address}")
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn a_download_becomes_the_items_image(pool: PgPool) {
    let f = common::fixture(pool).await;
    let base = png_server().await;
    let download = |query: &str| format!("/Items/{}/RemoteImages/Download?{query}", f.heat.id);
    let post =
        async |token: &str, uri: String| common::send(&f, Method::POST, token, &uri, None).await.0;
    let poster = format!("type=Primary&imageUrl={base}/poster.png");
    assert_eq!(
        post("erin-token", download(&poster)).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post("admin-token", download(&poster)).await,
        StatusCode::NO_CONTENT
    );
    let heat = f
        .database
        .items()
        .get(f.heat.id)
        .await
        .expect("reads")
        .expect("stored");
    let primary: Vec<_> = heat
        .images
        .iter()
        .filter(|image| image.kind == ImageType::Primary)
        .collect();
    assert_eq!(primary.len(), 1, "{:?}", heat.images);
    assert_eq!(primary[0].source, ImageSource::Uploaded);
    assert_eq!((primary[0].width, primary[0].height), (20, 30));
    let hex = f.heat.id.as_uuid().simple().to_string();
    let stored_under = format!("/metadata/library/{}/{hex}/", &hex[..2]);
    assert!(
        primary[0].path.contains(&stored_under),
        "{}",
        primary[0].path
    );
    assert!(std::path::Path::new(&primary[0].path).exists());
    for (query, expected) in [
        ("imageUrl=x".to_owned(), StatusCode::BAD_REQUEST),
        ("type=Sideways".to_owned(), StatusCode::BAD_REQUEST),
        ("type=Primary".to_owned(), StatusCode::INTERNAL_SERVER_ERROR),
        (
            format!("type=Logo&imageUrl={base}/text"),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
        (
            format!("type=Logo&imageUrl={base}/missing"),
            StatusCode::INTERNAL_SERVER_ERROR,
        ),
    ] {
        assert_eq!(
            post("admin-token", download(&query)).await,
            expected,
            "{query}"
        );
    }
}
