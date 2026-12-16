//! The web client's item menu (P23.5f): the "⋯" menu of an item's page
//! and the pages it leads to: delete (`/web/delete`), refresh metadata
//! (`/web/refresh`) and download (`/web/item/{id}/download`).

use axum::http::StatusCode;
use sqlx::PgPool;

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
        "web/add/collection?",
        "web/delete?",
        "web/refresh?",
        "/download",
        "data-copy-url",
        "/subtitles\"",
        "/images\"",
    ] {
        assert!(!page.contains(absent), "{absent}: {page}");
    }

    allow(&pool, Permission::Download, true).await;
    allow(&pool, Permission::Delete, true).await;
    allow(&pool, Permission::Subtitles, true).await;
    allow(&pool, Permission::Collections, true).await;
    let page = web_pages::page_text(&f, &cookie, &item_page).await;
    for present in [
        format!("web/add/collection?id={heat}"),
        format!("web/delete?id={heat}"),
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
    let uri = format!("/web/delete?id={heat}");
    let refused = web_pages::send(&f, "GET", &uri, Some(&cookie), None).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN, "no permission");

    allow(&pool, Permission::Delete, true).await;
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("<li>Heat</li>"), "{page}");
    assert!(page.contains("Delete Item"), "{page}");
    let library = web_pages::api_json(&f, &cookie, &format!("/Items/{heat}")).await["ParentId"]
        .as_str()
        .expect("a parent")
        .to_owned();
    let next = format!("/web/library/{library}");
    assert!(
        page.contains(&format!("name=\"next\" value=\"/web/item/{library}\"")),
        "without next, the parent: {page}"
    );

    let deleted = web_pages::send(
        &f,
        "POST",
        "/web/delete",
        Some(&cookie),
        Some(&format!("id={heat}&next={next}")),
    )
    .await;
    assert_eq!(web_pages::location(&deleted), next);
    let gone = web_pages::send(&f, "GET", &format!("/web/item/{heat}"), Some(&cookie), None).await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);

    let cross_site = web_pages::send_from(
        &f,
        "POST",
        "/web/delete",
        Some(&cookie),
        Some(&format!("id={heat}")),
        "cross-site",
    )
    .await;
    assert_eq!(cross_site.status(), StatusCode::FORBIDDEN);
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

#[foxden_test_database::test]
async fn downloads_go_on_to_the_api(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let heat = f.heat.as_uuid().simple().to_string();
    let response = web_pages::send(
        &f,
        "GET",
        &format!("/web/item/{heat}/download"),
        Some(&cookie),
        None,
    )
    .await;
    let location = web_pages::location(&response);
    assert!(
        location.starts_with(&format!("/Items/{heat}/Download?api_key=")),
        "{location}"
    );
}
