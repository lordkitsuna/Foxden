//! `LoudnessRepository` and the `item_loudness` triggers (migration 0043).

use foxden_core::ItemId;
use foxden_db::Database;
use foxden_db::LoudnessTrack;
use sqlx::PgPool;
use uuid::Uuid;

struct Music {
    db: Database,
    pool: PgPool,
    library: Uuid,
    album: Uuid,
    tracks: Vec<Uuid>,
    single: Uuid,
}

async fn add(
    pool: &PgPool,
    kind: &str,
    parent: Option<Uuid>,
    library: Option<Uuid>,
    path: Option<&str>,
) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO items (id, kind, name, parent_id, top_parent_id, path, is_folder)
         VALUES ($1, $2, $2, $3, $4, $5, $2 <> 'Audio')",
    )
    .bind(id)
    .bind(kind)
    .bind(parent)
    .bind(library)
    .bind(path)
    .execute(pool)
    .await
    .expect("item");
    id
}

async fn add_track(pool: &PgPool, parent: Uuid, library: Uuid, path: &str) -> Uuid {
    let id = add(pool, "Audio", Some(parent), Some(library), Some(path)).await;
    sqlx::query(
        "INSERT INTO media_streams (item_id, stream_index, stream_type, codec, channels, sample_rate)
         VALUES ($1, 0, 'Audio', 'flac', 2, 44100)",
    )
    .bind(id)
    .execute(pool)
    .await
    .expect("stream");
    sqlx::query("INSERT INTO item_files (item_id, size) VALUES ($1, 100)")
        .bind(id)
        .execute(pool)
        .await
        .expect("file");
    id
}

/// A library with a two-track album and a track of its own.
async fn music(pool: PgPool) -> Music {
    let db = Database::from_pool(pool.clone()).await.expect("migrates");
    let library = add(&pool, "CollectionFolder", None, None, None).await;
    let album = add(
        &pool,
        "MusicAlbum",
        Some(library),
        Some(library),
        Some("/m/a"),
    )
    .await;
    let tracks = vec![
        add_track(&pool, album, library, "/m/a/1.flac").await,
        add_track(&pool, album, library, "/m/a/2.flac").await,
    ];
    let single = add_track(&pool, library, library, "/m/single.flac").await;
    Music {
        db,
        pool,
        library,
        album,
        tracks,
        single,
    }
}

impl Music {
    async fn unmeasured(&self) -> (Vec<Uuid>, Vec<Uuid>) {
        let found = self
            .db
            .loudness()
            .unmeasured(ItemId::from_uuid(self.library))
            .await
            .expect("lists");
        (
            found
                .albums
                .iter()
                .map(|album| album.id.as_uuid())
                .collect(),
            found
                .tracks
                .iter()
                .map(|track| track.id.as_uuid())
                .collect(),
        )
    }

    async fn set(&self, id: Uuid) {
        self.db
            .loudness()
            .set(ItemId::from_uuid(id), -14.0)
            .await
            .expect("sets");
    }

    async fn measured(&self) -> Vec<Uuid> {
        let mut ids: Vec<Uuid> = sqlx::query_scalar("SELECT item_id FROM item_loudness")
            .fetch_all(&self.pool)
            .await
            .expect("ids");
        ids.sort();
        ids
    }
}

#[foxden_test_database::test]
async fn albums_and_tracks_wait_until_measured(pool: PgPool) {
    let m = music(pool).await;
    let foxden_db::Unmeasured { albums, tracks } =
        m.db.loudness()
            .unmeasured(ItemId::from_uuid(m.library))
            .await
            .expect("lists");
    assert_eq!(albums.len(), 1);
    assert_eq!(albums[0].id.as_uuid(), m.album);
    let paths: Vec<&str> = albums[0]
        .tracks
        .iter()
        .map(|track| track.path.as_str())
        .collect();
    assert_eq!(paths, ["/m/a/1.flac", "/m/a/2.flac"]);
    assert_eq!(
        (
            albums[0].tracks[0].channels,
            albums[0].tracks[0].sample_rate
        ),
        (2, 44_100)
    );
    assert_eq!(
        tracks
            .iter()
            .map(|track| track.id.as_uuid())
            .collect::<Vec<_>>(),
        [m.single]
    );

    for id in [m.album, m.tracks[0], m.tracks[1], m.single] {
        m.set(id).await;
    }
    assert_eq!(m.unmeasured().await, (vec![], vec![]), "all measured");
    m.set(Uuid::new_v4()).await;
    assert_eq!(m.measured().await.len(), 4, "a gone item gets nothing");

    sqlx::query("INSERT INTO audio_items (item_id, normalization_gain) VALUES ($1, -3)")
        .bind(m.single)
        .execute(&m.pool)
        .await
        .expect("a tag gain");
    sqlx::query("UPDATE item_files SET size = 200 WHERE item_id = ANY($1)")
        .bind(vec![m.tracks[0], m.single])
        .execute(&m.pool)
        .await
        .expect("files change");
    assert_eq!(
        m.measured().await,
        [m.tracks[1]],
        "a changed file drops its value and its album's"
    );
    let (albums, tracks) = m.unmeasured().await;
    assert_eq!(albums, [m.album], "the album again, with both tracks");
    assert!(tracks.is_empty(), "the tag gain is enough for the single");
}

#[foxden_test_database::test]
async fn tracks_joining_or_leaving_drop_the_albums_value(pool: PgPool) {
    let m = music(pool).await;
    m.set(m.album).await;
    let third = add_track(&m.pool, m.album, m.library, "/m/a/3.flac").await;
    assert!(m.measured().await.is_empty(), "a track joined");
    m.set(m.album).await;
    sqlx::query("DELETE FROM items WHERE id = $1")
        .bind(third)
        .execute(&m.pool)
        .await
        .expect("deletes");
    assert!(m.measured().await.is_empty(), "a track left");
    m.set(m.album).await;
    sqlx::query("UPDATE items SET parent_id = $2 WHERE id = $1")
        .bind(m.tracks[0])
        .bind(m.library)
        .execute(&m.pool)
        .await
        .expect("moves");
    assert!(m.measured().await.is_empty(), "a track moved out");
    let (albums, tracks) = m.unmeasured().await;
    assert!(albums.is_empty(), "one track left is no album");
    assert_eq!(tracks.len(), 3, "every track on its own");
}

/// The album's first track, as `unmeasured` lists it.
async fn first_album_track(m: &Music) -> LoudnessTrack {
    let found =
        m.db.loudness()
            .unmeasured(ItemId::from_uuid(m.library))
            .await
            .expect("lists");
    found.albums[0].tracks[0].clone()
}

#[foxden_test_database::test]
async fn a_failed_track_keeps_it_and_its_album_out_until_its_file_changes(pool: PgPool) {
    let m = music(pool).await;
    let broken = first_album_track(&m).await;
    assert_eq!(broken.id.as_uuid(), m.tracks[0]);
    m.db.loudness()
        .record_failure(&broken)
        .await
        .expect("records");
    let (albums, mut tracks) = m.unmeasured().await;
    tracks.sort();
    let mut expected = vec![m.tracks[1], m.single];
    expected.sort();
    assert!(albums.is_empty(), "the album would fail again");
    assert_eq!(
        tracks, expected,
        "its other track on its own, not the failed one"
    );
    m.set(m.tracks[1]).await;
    m.set(m.single).await;
    assert_eq!(
        m.unmeasured().await,
        (vec![], vec![]),
        "nothing to decode on the next run"
    );

    sqlx::query("UPDATE item_files SET file_modified = now() WHERE item_id = $1")
        .bind(m.tracks[0])
        .execute(&m.pool)
        .await
        .expect("the file changes");
    let (albums, _) = m.unmeasured().await;
    assert_eq!(albums, [m.album], "tried again with the changed file");

    let broken = first_album_track(&m).await;
    assert!(broken.file_modified.is_some(), "the scan's write time");
    m.db.loudness()
        .record_failure(&broken)
        .await
        .expect("records again");
    assert!(m.unmeasured().await.0.is_empty(), "failed again");
    sqlx::query("UPDATE loudness_failures SET failed_at = now() - interval '31 days'")
        .execute(&m.pool)
        .await
        .expect("ages");
    let (albums, _) = m.unmeasured().await;
    assert_eq!(albums, [m.album], "tried again after 30 days");
    m.set(m.tracks[0]).await;
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM loudness_failures")
        .fetch_one(&m.pool)
        .await
        .expect("counts");
    assert_eq!(left, 0, "a value forgets the failure");
}
