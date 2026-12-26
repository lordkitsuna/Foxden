//! Request body limits per route (audit, 2026-12-25): anonymous routes
//! read a few KiB, uploads keep Kestrel's 30 MB.

use crate::common;

use std::io::Cursor;

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use base64::Engine;
use image::RgbImage;
use sqlx::PgPool;
use tower::ServiceExt;

use common::Fixture;

/// The status of `request` against the fixture's app.
async fn status(f: &Fixture, request: Request<Body>) -> StatusCode {
    let response = f.app.clone().oneshot(request).await.expect("infallible");
    let status = response.status();
    let _ = body::to_bytes(response.into_body(), usize::MAX).await;
    status
}

#[foxden_test_database::test]
async fn long_sign_in_bodies_are_refused_before_they_are_read(pool: PgPool) {
    let f = common::fixture(pool).await;
    // A valid body padded past 64 KiB: the numbers of the audit's attack.
    let padding = vec!["0"; 64 * 1024].join(",");
    let body = format!(r#"{{"Username":"nobody","Pw":"x","Padding":[{padding}]}}"#);
    let request = Request::post("/Users/AuthenticateByName")
        .header(
            header::AUTHORIZATION,
            "MediaBrowser Client=\"Phone\", Device=\"Pixel\", DeviceId=\"pixel-1\", Version=\"3\"",
        )
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .expect("request");
    assert_eq!(status(&f, request).await, StatusCode::PAYLOAD_TOO_LARGE);
}

#[foxden_test_database::test]
async fn image_uploads_may_be_larger_than_other_bodies(pool: PgPool) {
    let f = common::fixture(pool).await;
    // Noise does not compress: over 1 MiB as PNG, more as base64.
    let mut seed: u32 = 1;
    let image = RgbImage::from_fn(700, 700, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [red, green, blue, _] = seed.to_le_bytes();
        image::Rgb([red, green, blue])
    });
    let mut png = Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("png");
    let encoded = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
    assert!(
        encoded.len() > 1024 * 1024,
        "past the default limit: {}",
        encoded.len()
    );
    let request = Request::post("/UserImage")
        .header(header::AUTHORIZATION, "MediaBrowser Token=\"admin-token\"")
        .header(header::CONTENT_TYPE, "image/png")
        .body(Body::from(encoded))
        .expect("request");
    assert_eq!(status(&f, request).await, StatusCode::NO_CONTENT);
}
