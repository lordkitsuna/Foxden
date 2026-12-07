//! Media and user data schema (migration 0003).

use sqlx::PgPool;
use uuid::Uuid;

async fn insert_movie(pool: &PgPool, user_data_key: Option<&str>) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO items (id, kind, name, user_data_key) VALUES ($1, 'Movie', 'Heat', $2)",
    )
    .bind(id)
    .bind(user_data_key)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn insert_user(pool: &PgPool) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, 'dana', 'Default', 'Default')",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(id)
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn user_data_key_defaults_to_the_item_id(pool: PgPool) -> sqlx::Result<()> {
    let plain = insert_movie(&pool, None).await?;
    let keyed = insert_movie(&pool, Some("tmdb-949")).await?;
    let keys: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, user_data_key FROM items ORDER BY name, user_data_key")
            .fetch_all(&pool)
            .await?;
    assert!(keys.contains(&(plain, plain.to_string())), "{keys:?}");
    assert!(keys.contains(&(keyed, "tmdb-949".to_owned())), "{keys:?}");
    Ok(())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn user_data_survives_item_recreation(pool: PgPool) -> sqlx::Result<()> {
    let user = insert_user(&pool).await?;
    let old = insert_movie(&pool, Some("tmdb-949")).await?;
    sqlx::query(
        "INSERT INTO user_data (user_id, data_key, played, play_count) VALUES ($1, 'tmdb-949', true, 1)",
    )
    .bind(user)
    .execute(&pool)
    .await?;
    // The file is replaced: the old item goes, a new item with a new id but
    // the same key comes.
    sqlx::query("DELETE FROM items WHERE id = $1")
        .bind(old)
        .execute(&pool)
        .await?;
    let new = insert_movie(&pool, Some("tmdb-949")).await?;
    let (played,): (bool,) = sqlx::query_as(
        "SELECT ud.played FROM items i
         JOIN user_data ud ON ud.user_id = $1 AND ud.data_key = i.user_data_key
         WHERE i.id = $2",
    )
    .bind(user)
    .bind(new)
    .fetch_one(&pool)
    .await?;
    assert!(played);
    Ok(())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn media_rows_are_checked_and_cascade(pool: PgPool) -> sqlx::Result<()> {
    let movie = insert_movie(&pool, None).await?;
    sqlx::query(
        "INSERT INTO media_streams (item_id, stream_index, stream_type, codec, width, height, dv_profile)
         VALUES ($1, 0, 'Video', 'hevc', 3840, 2160, 8), ($1, 1, 'Audio', 'eac3', NULL, NULL, NULL)",
    )
    .bind(movie)
    .execute(&pool)
    .await?;
    let bad_stream = sqlx::query(
        "INSERT INTO media_streams (item_id, stream_index, stream_type) VALUES ($1, 2, 'Hologram')",
    )
    .bind(movie)
    .execute(&pool)
    .await;
    assert!(bad_stream.is_err(), "unknown stream type accepted");

    sqlx::query("INSERT INTO chapters (item_id, chapter_index, start_position_ticks, name) VALUES ($1, 0, 0, 'Start')")
        .bind(movie)
        .execute(&pool)
        .await?;
    sqlx::query(
        "INSERT INTO item_images (item_id, image_type, image_index, path) VALUES
         ($1, 'Primary', 0, '/m/poster.jpg'), ($1, 'Backdrop', 0, '/m/fanart.jpg'),
         ($1, 'Backdrop', 1, '/m/fanart1.jpg')",
    )
    .bind(movie)
    .execute(&pool)
    .await?;
    let duplicate_image = sqlx::query(
        "INSERT INTO item_images (item_id, image_type, image_index, path) VALUES ($1, 'Primary', 0, '/x.jpg')",
    )
    .bind(movie)
    .execute(&pool)
    .await;
    assert!(duplicate_image.is_err(), "two primary images at index 0");

    let backwards = sqlx::query(
        "INSERT INTO media_segments (id, item_id, segment_type, start_ticks, end_ticks, segment_provider_id)
         VALUES ($1, $2, 'Intro', 100, 50, 'p')",
    )
    .bind(Uuid::new_v4())
    .bind(movie)
    .execute(&pool)
    .await;
    assert!(
        backwards.is_err(),
        "segment ending before it starts accepted"
    );
    sqlx::query("INSERT INTO keyframes (item_id, total_duration, keyframe_ticks) VALUES ($1, 100, '{0,50}')")
        .bind(movie)
        .execute(&pool)
        .await?;
    sqlx::query(
        "INSERT INTO trickplay_infos (item_id, width, height, tile_width, tile_height, thumbnail_count, interval, bandwidth)
         VALUES ($1, 320, 180, 10, 10, 42, 10000, 50000)",
    )
    .bind(movie)
    .execute(&pool)
    .await?;

    sqlx::query("DELETE FROM items WHERE id = $1")
        .bind(movie)
        .execute(&pool)
        .await?;
    let (left,): (i64,) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM media_streams) + (SELECT count(*) FROM chapters)
              + (SELECT count(*) FROM item_images) + (SELECT count(*) FROM keyframes)
              + (SELECT count(*) FROM trickplay_infos)",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(left, 0);
    Ok(())
}
