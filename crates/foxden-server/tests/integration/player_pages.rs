//! The web client's video player as the item page sets it up (P23.6).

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
