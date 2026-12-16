//! The web client's video player as the item page sets it up (P23.6),
//! and a user's pages offering remote control (P23.7a).

use sqlx::PgPool;

use crate::metadata_editor_pages;
use crate::web_pages;

#[foxden_test_database::test]
async fn the_player_gets_the_trickplay_sheets(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    sqlx::query(
        "INSERT INTO trickplay_infos (item_id, width, height, tile_width, tile_height,
                                      thumbnail_count, interval, bandwidth)
         VALUES ($1, 320, 180, 10, 10, 50, 10000, 4000)",
    )
    .bind(f.heat.as_uuid())
    .execute(&pool)
    .await
    .expect("a trickplay set");
    let heat = f.heat.as_uuid().simple().to_string();
    let page = web_pages::page_text(&f, &cookie, &format!("/web/item/{heat}")).await;
    assert!(
        page.contains(
            "&quot;trickplay&quot;:[{&quot;width&quot;:320,&quot;height&quot;:180,\
             &quot;tile_width&quot;:10,&quot;tile_height&quot;:10,&quot;interval_ms&quot;:10000}]"
        ),
        "{page}"
    );
}

#[foxden_test_database::test]
async fn a_users_pages_offer_remote_control(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = metadata_editor_pages::signed_in(&f, &pool, false).await;
    let home = web_pages::page_text(&f, &cookie, "/web/").await;
    assert!(
        home.contains("data-socket=\"socket?api_key=") && home.contains("data-remote=\"\""),
        "{home}"
    );
    let sign_in = web_pages::text(web_pages::send(&f, "GET", "/web/login", None, None).await).await;
    assert!(!sign_in.contains("data-remote"), "nobody signed in");
}
