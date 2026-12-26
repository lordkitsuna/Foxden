//! The web client's item menu (P23.5f): the "⋯" menu of an item's page
//! and the pages it leads to: delete (`/web/delete`), refresh metadata
//! (`/web/refresh`) and download (`/web/item/{id}/download`).

use axum::body;
use axum::body::Body;
use axum::http::Request;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::Response;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::metadata_editor_pages;
use crate::web_pages;

/// A permission of erin's the tests change.
#[derive(Debug, Clone, Copy)]
enum Permission {
    Delete,
    Download,
    Subtitles,
    Collections,
}

/// Sets erin's `permission`.
async fn allow(pool: &PgPool, permission: Permission, value: bool) {
    let statement = match permission {
        Permission::Delete => {
            "UPDATE users SET enable_content_deletion = $1 WHERE username = 'erin'"
        }
        Permission::Download => {
            "UPDATE users SET enable_content_downloading = $1 WHERE username = 'erin'"
        }
        Permission::Subtitles => {
            "UPDATE users SET enable_subtitle_management = $1 WHERE username = 'erin'"
        }
        Permission::Collections => {
            "UPDATE users SET enable_collection_management = $1 WHERE username = 'erin'"
        }
    };
    sqlx::query(statement)
        .bind(value)
        .execute(pool)
        .await
        .expect("permission");
}

#[foxden_test_database::test]
async fn the_menu_offers_what_the_user_may_do(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let heat = f.heat.as_uuid().simple().to_string();
    let item_page = format!("/web/item/{heat}");
    allow(&pool, Permission::Download, false).await;
    let page = web_pages::page_text(&f, &cookie, &item_page).await;
    assert!(page.contains("id=\"item-more-menu\""), "{page}");
    assert!(
        page.contains(&format!("web/add/playlist?id={heat}")),
        "{page}"
    );
    for absent in [
        "web/add/collection?".to_owned(),
        "web/delete?".to_owned(),
        "web/refresh?".to_owned(),
        format!("web/item/{heat}/download"),
        "data-copy-url".to_owned(),
        "/subtitles\"".to_owned(),
        "/images\"".to_owned(),
    ] {
        assert!(!page.contains(&absent), "{absent}: {page}");
    }

    allow(&pool, Permission::Download, true).await;
    allow(&pool, Permission::Delete, true).await;
    allow(&pool, Permission::Subtitles, true).await;
    allow(&pool, Permission::Collections, true).await;
    let page = web_pages::page_text(&f, &cookie, &item_page).await;
    for present in [
        format!("web/add/collection?id={heat}"),
        format!("web/item/{heat}/download\" download=\"\""),
        format!("data-copy-url=\"/Items/{heat}/Download?api_key="),
        format!("web/item/{heat}/subtitles\""),
    ] {
        assert!(page.contains(&present), "{present}: {page}");
    }
    assert!(
        !page.contains("web/refresh?") && !page.contains("/images\""),
        "administrators only: {page}"
    );
    assert!(
        !page.contains("web/delete?"),
        "media are never deletable (ADR 0070): {page}"
    );

    let admin = metadata_editor_pages::signed_in(&f, &pool, true).await;
    let page = web_pages::page_text(&f, &admin, &item_page).await;
    for present in [
        format!("web/refresh?id={heat}"),
        format!("web/item/{heat}/images\""),
    ] {
        assert!(page.contains(&present), "{present}: {page}");
    }
}

#[foxden_test_database::test]
async fn deleting_asks_first_then_returns_to_the_library(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let heat = f.heat.as_uuid().simple().to_string();
    allow(&pool, Permission::Delete, true).await;
    let media = format!("/web/delete?id={heat}");
    let refused = web_pages::send(&f, "GET", &media, Some(&cookie), None).await;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "media are never deleted (ADR 0070)"
    );

    allow(&pool, Permission::Collections, true).await;
    let created = web_pages::send(
        &f,
        "POST",
        "/web/add/collection",
        Some(&cookie),
        Some(&format!(
            "id={heat}&collection=&name=Michael+Mann+Collection"
        )),
    )
    .await;
    let collection = web_pages::location(&created)
        .strip_prefix("/web/item/")
        .expect("the collection's page")
        .to_owned();
    let uri = format!("/web/delete?id={collection}");
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("<li>Michael Mann Collection</li>"), "{page}");
    assert!(page.contains("Delete Item"), "{page}");
    let parent =
        web_pages::api_json(&f, &cookie, &format!("/Items/{collection}")).await["ParentId"]
            .as_str()
            .expect("a parent")
            .to_owned();
    assert!(
        page.contains(&format!("name=\"next\" value=\"/web/item/{parent}\"")),
        "without next, the parent: {page}"
    );

    let cross_site = web_pages::send_from(
        &f,
        "POST",
        "/web/delete",
        Some(&cookie),
        Some(&format!("id={collection}")),
        "cross-site",
    )
    .await;
    assert_eq!(cross_site.status(), StatusCode::FORBIDDEN);

    let next = format!("/web/item/{heat}");
    let deleted = web_pages::send(
        &f,
        "POST",
        "/web/delete",
        Some(&cookie),
        Some(&format!("id={collection}&next={next}")),
    )
    .await;
    assert_eq!(web_pages::location(&deleted), next);
    let gone = web_pages::send(
        &f,
        "GET",
        &format!("/web/item/{collection}"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let kept = web_pages::send(&f, "GET", &next, Some(&cookie), None).await;
    assert_eq!(kept.status(), StatusCode::OK, "its movie stays");
}

#[foxden_test_database::test]
async fn administrators_queue_a_refresh(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let heat = f.heat.as_uuid().simple().to_string();
    let uri = format!("/web/refresh?id={heat}&next=/web/item/{heat}");
    let refused = web_pages::send(&f, "GET", &uri, Some(&cookie), None).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);

    let admin = metadata_editor_pages::signed_in(&f, &pool, true).await;
    let page = web_pages::page_text(&f, &admin, &uri).await;
    assert!(page.contains("<option value=\"all\">"), "{page}");
    let queued = web_pages::send(
        &f,
        "POST",
        "/web/refresh",
        Some(&admin),
        Some(&format!(
            "id={heat}&mode=all&images=true&next=/web/item/{heat}"
        )),
    )
    .await;
    assert_eq!(web_pages::location(&queued), format!("/web/item/{heat}"));
    let unknown_mode = web_pages::send(
        &f,
        "POST",
        "/web/refresh",
        Some(&admin),
        Some(&format!("id={heat}&mode=everything")),
    )
    .await;
    assert_eq!(unknown_mode.status(), StatusCode::BAD_REQUEST);
}

/// `GET uri` with the session `cookie` and, when given, a `range`.
async fn fetch(f: &web_pages::Fixture, uri: &str, cookie: &str, range: Option<&str>) -> Response {
    let mut request = Request::builder().uri(uri).header(header::COOKIE, cookie);
    if let Some(range) = range {
        request = request.header(header::RANGE, range);
    }
    let request = request.body(Body::empty()).expect("request");
    f.app.clone().oneshot(request).await.expect("infallible")
}

#[foxden_test_database::test]
async fn downloads_come_from_the_web_route(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let folder = tempfile::tempdir().expect("temp dir");
    let file = folder.path().join("Heat.mkv");
    std::fs::write(&file, b"0123456789").expect("the file");
    let items = f.database.items();
    let mut heat = items.get(f.heat).await.expect("query").expect("Heat");
    heat.path = Some(file.to_string_lossy().into_owned());
    items.save(&heat).await.expect("saved");
    let uri = format!("/web/item/{}/download", f.heat.as_uuid().simple());

    // The file itself, not a redirect carrying the session's token.
    let response = fetch(&f, &uri, &cookie, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key(header::LOCATION));
    let disposition = response.headers()[header::CONTENT_DISPOSITION]
        .to_str()
        .expect("ASCII")
        .to_owned();
    assert!(
        disposition.starts_with("attachment") && disposition.contains("Heat.mkv"),
        "{disposition}"
    );
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    assert_eq!(&bytes[..], b"0123456789");

    // A resumed download asks for a range.
    let response = fetch(&f, &uri, &cookie, Some("bytes=2-5")).await;
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    let bytes = body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body");
    assert_eq!(&bytes[..], b"2345");

    allow(&pool, Permission::Download, false).await;
    let refused = fetch(&f, &uri, &cookie, None).await;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "the API's answer to a user who may not download (its Download policy)"
    );
    let signed_out = web_pages::send(&f, "GET", &uri, None, None).await;
    assert!(
        web_pages::location(&signed_out).starts_with("/web/login"),
        "to the sign-in page"
    );
}

/// The page of Heat's library.
async fn library_page(f: &web_pages::Fixture, cookie: &str, heat: &str) -> String {
    let library = web_pages::api_json(f, cookie, &format!("/Items/{heat}")).await["ParentId"]
        .as_str()
        .expect("a parent")
        .to_owned();
    web_pages::page_text(f, cookie, &format!("/web/library/{library}")).await
}

#[foxden_test_database::test]
async fn cards_and_the_selection_offer_the_same(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let heat = f.heat.as_uuid().simple().to_string();
    let page = library_page(&f, &cookie, &heat).await;
    let card_button = page
        .split(&format!("data-menu-id=\"{heat}\""))
        .nth(1)
        .and_then(|rest| rest.split('>').next())
        .expect("Heat's menu button")
        .to_owned();
    for offered in [
        "data-menu-playlist",
        "data-menu-collection",
        "data-menu-download",
        "data-menu-refresh",
    ] {
        assert!(card_button.contains(offered), "{offered}: {card_button}");
    }
    assert!(
        !card_button.contains("data-menu-delete"),
        "CanDelete: {card_button}"
    );
    assert!(
        page.contains("action=\"web/add/playlist\" data-menu-need=\"playlist\""),
        "{page}"
    );
    assert!(
        page.contains("data-menu-href=\"web/item/{id}/download\""),
        "{page}"
    );
    assert!(page.contains("formaction=\"web/add/playlist\""), "{page}");
    for absent in [
        "action=\"web/add/collection\"",
        "formaction=\"web/add/collection\"",
        "formaction=\"web/delete\"",
        "action=\"web/refresh\"",
        "formaction=\"web/refresh\"",
    ] {
        assert!(!page.contains(absent), "{absent}: {page}");
    }

    allow(&pool, Permission::Delete, true).await;
    allow(&pool, Permission::Collections, true).await;
    let admin = metadata_editor_pages::signed_in(&f, &pool, true).await;
    let page = library_page(&f, &admin, &heat).await;
    assert!(
        !page.contains("data-menu-delete"),
        "media are never deletable, even by an administrator (ADR 0070): {page}"
    );
    for present in [
        "action=\"web/add/collection\" data-menu-need=\"collection\"",
        "action=\"web/delete\" data-menu-need=\"delete\"",
        "action=\"web/refresh\" data-menu-need=\"refresh\"",
        "formaction=\"web/add/collection\"",
        "formaction=\"web/delete\"",
        "formaction=\"web/refresh\"",
    ] {
        assert!(page.contains(present), "{present}: {page}");
    }
}
