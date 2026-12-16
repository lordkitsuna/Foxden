//! The web client's profile page (`/web/settings/profile`, P23.5g): the
//! user's own image and password.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::image_editor_pages;
use crate::metadata_editor_pages;
use crate::web_pages;

/// Posts the password form.
async fn change_password(f: &web_pages::Fixture, cookie: &str, form: &str) -> String {
    let response = web_pages::send(
        f,
        "POST",
        "/web/settings/profile/password",
        Some(cookie),
        Some(form),
    )
    .await;
    web_pages::location(&response).to_owned()
}

#[foxden_test_database::test]
async fn users_change_their_own_password(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let page = web_pages::page_text(&f, &cookie, "/web/settings/profile").await;
    assert!(page.contains("aria-current=\"page\""), "the tab: {page}");
    assert!(page.contains("name=\"current\""), "{page}");

    let mismatch = change_password(&f, &cookie, "current=secret&new=a1&confirm=b2").await;
    assert_eq!(mismatch, "/web/settings/profile?done=mismatch");
    let wrong = change_password(&f, &cookie, "current=guess&new=a1&confirm=a1").await;
    assert_eq!(wrong, "/web/settings/profile?done=refused");
    let page = web_pages::page_text(&f, &cookie, &wrong).await;
    assert!(page.contains("the current password is wrong"), "{page}");
    let saved = change_password(&f, &cookie, "current=secret&new=a1&confirm=a1").await;
    assert_eq!(saved, "/web/settings/profile?done=password");

    let signed_in = web_pages::send(
        &f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=a1"),
    )
    .await;
    assert!(
        !web_pages::cookies(&signed_in, "/web").is_empty(),
        "the new password signs in"
    );
}

#[foxden_test_database::test]
async fn users_set_and_delete_their_image(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let page = web_pages::page_text(&f, &cookie, "/web/settings/profile").await;
    assert!(!page.contains("class=\"profile-image\""), "{page}");

    let uploaded = image_editor_pages::upload(
        &f,
        &cookie,
        "/web/settings/profile/image",
        "Primary",
        "image/png",
        &image_editor_pages::png(9),
    )
    .await;
    assert_eq!(web_pages::location(&uploaded), "/web/settings/profile");
    let page = web_pages::page_text(&f, &cookie, "/web/settings/profile").await;
    assert!(page.contains("class=\"profile-image\""), "{page}");
    assert!(
        page.contains("class=\"avatar\"><img src=\"UserImage?userId="),
        "the avatar shows it: {page}"
    );

    let deleted = web_pages::send(
        &f,
        "POST",
        "/web/settings/profile/image/delete",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::SEE_OTHER);
    let page = web_pages::page_text(&f, &cookie, "/web/settings/profile").await;
    assert!(!page.contains("class=\"profile-image\""), "{page}");
}
