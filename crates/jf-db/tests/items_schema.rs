//! The items schema (migration 0002): tree, closure, values, people, search.

use sqlx::PgPool;
use uuid::Uuid;

async fn insert_item(
    pool: &PgPool,
    kind: &str,
    name: &str,
    parent: Option<Uuid>,
) -> sqlx::Result<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO items (id, kind, name, sort_name, parent_id, is_folder)
         VALUES ($1, $2, $3, lower($3), $4, $2 IN ('CollectionFolder', 'Series', 'Season'))",
    )
    .bind(id)
    .bind(kind)
    .bind(name)
    .bind(parent)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn link_ancestors(pool: &PgPool, item: Uuid, ancestors: &[Uuid]) -> sqlx::Result<()> {
    for (index, ancestor) in ancestors.iter().enumerate() {
        let depth = i32::try_from(index + 1).expect("few ancestors");
        sqlx::query("INSERT INTO item_ancestors (item_id, ancestor_id, depth) VALUES ($1, $2, $3)")
            .bind(item)
            .bind(ancestor)
            .bind(depth)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// Library → series → season → episode, with closure rows.
async fn tv_tree(pool: &PgPool) -> sqlx::Result<[Uuid; 4]> {
    let library = insert_item(pool, "CollectionFolder", "Shows", None).await?;
    let series = insert_item(pool, "Series", "The Expanse", Some(library)).await?;
    let season = insert_item(pool, "Season", "Season 1", Some(series)).await?;
    let episode = insert_item(pool, "Episode", "Dulcinea", Some(season)).await?;
    link_ancestors(pool, series, &[library]).await?;
    link_ancestors(pool, season, &[series, library]).await?;
    link_ancestors(pool, episode, &[season, series, library]).await?;
    Ok([library, series, season, episode])
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn closure_finds_descendants_and_deletes_cascade(pool: PgPool) -> sqlx::Result<()> {
    let [library, series, _season, episode] = tv_tree(&pool).await?;
    let (descendants,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM item_ancestors WHERE ancestor_id = $1")
            .bind(library)
            .fetch_one(&pool)
            .await?;
    assert_eq!(descendants, 3);
    let (depth,): (i32,) =
        sqlx::query_as("SELECT depth FROM item_ancestors WHERE item_id = $1 AND ancestor_id = $2")
            .bind(episode)
            .bind(series)
            .fetch_one(&pool)
            .await?;
    assert_eq!(depth, 2);

    sqlx::query("DELETE FROM items WHERE id = $1")
        .bind(series)
        .execute(&pool)
        .await?;
    let (left,): (i64,) = sqlx::query_as("SELECT count(*) FROM items")
        .fetch_one(&pool)
        .await?;
    assert_eq!(
        left, 1,
        "deleting the series removes its season and episode"
    );
    Ok(())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn kinds_and_locked_fields_are_checked(pool: PgPool) -> sqlx::Result<()> {
    assert!(insert_item(&pool, "Spaceship", "x", None).await.is_err());
    let movie = insert_item(&pool, "Movie", "Heat", None).await?;
    let lock = |fields: Vec<&'static str>| {
        sqlx::query("UPDATE items SET locked_fields = $2 WHERE id = $1")
            .bind(movie)
            .bind(fields)
            .execute(&pool)
    };
    lock(vec!["Name", "Overview"]).await?;
    assert!(lock(vec!["Name", "Everything"]).await.is_err());
    Ok(())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn values_people_and_provider_ids(pool: PgPool) -> sqlx::Result<()> {
    let movie = insert_item(&pool, "Movie", "Heat", None).await?;
    let (genre,): (i64,) = sqlx::query_as(
        "INSERT INTO item_values (kind, value) VALUES ('Genre', 'Crime') RETURNING id",
    )
    .fetch_one(&pool)
    .await?;
    sqlx::query("INSERT INTO item_value_links (item_id, value_id) VALUES ($1, $2)")
        .bind(movie)
        .bind(genre)
        .execute(&pool)
        .await?;
    let duplicate = sqlx::query("INSERT INTO item_values (kind, value) VALUES ('Genre', 'Crime')")
        .execute(&pool)
        .await;
    assert!(duplicate.is_err(), "duplicate genre value accepted");

    let person = Uuid::new_v4();
    sqlx::query("INSERT INTO people (id, name) VALUES ($1, 'Al Pacino')")
        .bind(person)
        .execute(&pool)
        .await?;
    sqlx::query(
        "INSERT INTO item_people (item_id, person_id, kind, role, list_order)
         VALUES ($1, $2, 'Actor', 'Vincent Hanna', 0)",
    )
    .bind(movie)
    .bind(person)
    .execute(&pool)
    .await?;

    sqlx::query(
        "INSERT INTO item_provider_ids (item_id, provider, value) VALUES ($1, 'Tmdb', '949')",
    )
    .bind(movie)
    .execute(&pool)
    .await?;
    let (found,): (Uuid,) = sqlx::query_as(
        "SELECT item_id FROM item_provider_ids WHERE provider = 'Tmdb' AND value = '949'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(found, movie);

    let (genres, cast): (Vec<String>, Vec<String>) = sqlx::query_as(
        "SELECT
            ARRAY(SELECT v.value FROM item_value_links l JOIN item_values v ON v.id = l.value_id
                  WHERE l.item_id = $1 AND v.kind = 'Genre'),
            ARRAY(SELECT p.name FROM item_people ip JOIN people p ON p.id = ip.person_id
                  WHERE ip.item_id = $1 ORDER BY ip.list_order)",
    )
    .bind(movie)
    .fetch_one(&pool)
    .await?;
    assert_eq!(genres, ["Crime"]);
    assert_eq!(cast, ["Al Pacino"]);
    Ok(())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn full_text_and_trigram_search(pool: PgPool) -> sqlx::Result<()> {
    let [_, _, _, episode] = tv_tree(&pool).await?;
    sqlx::query("UPDATE items SET series_name = 'The Expanse' WHERE id = $1")
        .bind(episode)
        .execute(&pool)
        .await?;
    let (by_series,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM items WHERE search @@ plainto_tsquery('simple', 'expanse')",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(
        by_series, 2,
        "the series by name and the episode by series name"
    );
    let (fuzzy,): (String,) = sqlx::query_as(
        "SELECT name FROM items WHERE name % 'Expanze' ORDER BY similarity(name, 'Expanze') DESC LIMIT 1",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(fuzzy, "The Expanse");
    Ok(())
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn side_tables_cascade_with_their_item(pool: PgPool) -> sqlx::Result<()> {
    let [_, series, _, episode] = tv_tree(&pool).await?;
    sqlx::query(
        "INSERT INTO series (item_id, status, air_days) VALUES ($1, 'Ended', '{Wednesday}')",
    )
    .bind(series)
    .execute(&pool)
    .await?;
    sqlx::query("INSERT INTO episodes (item_id, index_number_end) VALUES ($1, 3)")
        .bind(episode)
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO item_files (item_id, size, container) VALUES ($1, 1024, 'mkv')")
        .bind(episode)
        .execute(&pool)
        .await?;
    sqlx::query("DELETE FROM items WHERE id = $1")
        .bind(series)
        .execute(&pool)
        .await?;
    let (left,): (i64,) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM series) + (SELECT count(*) FROM episodes)
              + (SELECT count(*) FROM item_files)",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(left, 0);
    Ok(())
}
