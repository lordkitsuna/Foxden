//! The web client's equalizer settings (`/web/settings/equalizer`,
//! P23.8p): an AutoEQ file imported, pasted or chosen, shown with its
//! curve and bands, refused with the server's reason, and deleted.

use axum::body::Body;
use axum::http::Request;
use axum::http::header;
use axum::response::Response;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use crate::web_pages;
use crate::web_pages::Fixture;

const BOUNDARY: &str = "foxden-test-boundary";
const PAGE: &str = "/web/settings/equalizer";

const AUTOEQ: &str = "Preamp: -6.2 dB\r\n\
    Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\r\n\
    Filter 2: ON PK Fc 180 Hz Gain -3.1 dB Q 0.53\r\n";

/// Posts the import form: `name`, a pasted `text` and a chosen `file`.
async fn import(f: &Fixture, cookie: &str, name: &str, text: &str, file: &str) -> Response {
    let mut body = String::new();
    for (field, value) in [("name", name), ("text", text)] {
        body.push_str(&format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n"
        ));
    }
    body.push_str(&format!(
        "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"ParametricEq.txt\"\r\n\
         Content-Type: text/plain\r\n\r\n{file}\r\n--{BOUNDARY}--\r\n"
    ));
    let request = Request::post(format!("{PAGE}/import"))
        .header("sec-fetch-site", "same-origin")
        .header(header::COOKIE, cookie)
        .header(
            header::CONTENT_TYPE,
            format!("multipart/form-data; boundary={BOUNDARY}"),
        )
        .body(Body::from(body))
        .expect("request");
    f.app.clone().oneshot(request).await.expect("infallible")
}

#[foxden_test_database::test]
async fn profiles_are_imported_shown_and_deleted(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let signed_in = web_pages::send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    let cookie = web_pages::cookies(&signed_in, "/web").join("; ");
    let page = web_pages::page_text(&f, &cookie, PAGE).await;
    assert!(page.contains("No profiles yet"), "{page}");
    assert!(
        page.contains("-foxden-equalizer\""),
        "the device's choice: {page}"
    );

    let pasted = import(&f, &cookie, "Buds", AUTOEQ, "").await;
    assert_eq!(web_pages::location(&pasted), PAGE);
    let chosen = import(&f, &cookie, "Cans", "ignored", AUTOEQ).await;
    assert_eq!(web_pages::location(&chosen), PAGE, "the file wins");
    let page = web_pages::page_text(&f, &cookie, PAGE).await;
    for expected in [
        "<h2>Buds</h2>",
        "<h2>Cans</h2>",
        "Preamp: -6.2 dB",
        "<td>Low shelf</td><td>105</td><td>5.5</td><td>0.7</td>",
        "class=\"equalizer-curve\"",
    ] {
        assert!(page.contains(expected), "{expected}: {page}");
    }

    let refused = import(&f, &cookie, "Odd", "Filter 1: ON BP Fc 100 Hz Q 1", "").await;
    let refused = web_pages::text(refused).await;
    assert!(
        refused.contains("line 1: filter type not supported: BP"),
        "{refused}"
    );
    assert!(
        refused.contains("value=\"Odd\""),
        "the name kept: {refused}"
    );

    // A file past the limit, with text pasted too: said, nothing imported.
    let large = "Filter 1: ON PK Fc 180 Hz Gain -3.1 dB Q 0.53\r\n".repeat(2000);
    let refused = import(&f, &cookie, "Large", AUTOEQ, &large).await;
    let refused = web_pages::text(refused).await;
    assert!(refused.contains("too large for filters"), "{refused}");
    let large_kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM equalizer_profiles WHERE name = 'Large'")
            .fetch_one(&pool)
            .await
            .expect("counted");
    assert_eq!(large_kept, 0, "the pasted text is not imported instead");

    let id: Uuid = sqlx::query_scalar("SELECT id FROM equalizer_profiles WHERE name = 'Buds'")
        .fetch_one(&pool)
        .await
        .expect("stored");
    let deleted = web_pages::send(
        &f,
        "POST",
        &format!("{PAGE}/{}/delete", id.simple()),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(web_pages::location(&deleted), PAGE);
    let page = web_pages::page_text(&f, &cookie, PAGE).await;
    assert!(!page.contains("<h2>Buds</h2>"), "{page}");
    assert!(page.contains("<h2>Cans</h2>"));
}
