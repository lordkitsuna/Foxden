//! `LinkedChildRepository` and `PlaylistAccessRepository`: playlist and
//! collection children and playlist sharing (ADR 0016).

use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::PathCase;
use jf_core::PlaylistAccess;
use jf_core::PlaylistShare;
use jf_db::Database;
use sqlx::PgPool;
use uuid::Uuid;

fn item(kind: ItemKind, path: &str) -> Item {
    let id = ItemId::from_key(kind, path, "/config", PathCase::Sensitive).expect("an id");
    Item::new(id, kind, path)
}

/// A user with id `number`.
async fn add_user(pool: &PgPool, name: &str, number: u128) -> Uuid {
    let user = Uuid::from_u128(number);
    sqlx::query(
        "INSERT INTO users (id, username, authentication_provider_id, password_reset_provider_id)
         VALUES ($1, $2, 'Default', 'Default')",
    )
    .bind(user)
    .bind(name)
    .execute(pool)
    .await
    .expect("user");
    user
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn children_keep_their_order(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let playlist = item(ItemKind::Playlist, "/data/playlists/Mix");
    database.items().save(&playlist).await.expect("saves");
    let ids: Vec<ItemId> = (1..=3)
        .map(|n| item(ItemKind::Audio, &format!("/music/{n}.flac")).id)
        .collect();
    let children = database.linked_children();
    assert!(
        children
            .children(playlist.id)
            .await
            .expect("reads")
            .is_empty()
    );
    let given = [ids[2], ids[0], ids[2], ids[1]];
    children
        .set_children(playlist.id, &given)
        .await
        .expect("sets");
    assert_eq!(
        children.children(playlist.id).await.expect("reads"),
        [ids[2], ids[0], ids[1]],
        "in order, the first of a repeat counts; missing items allowed"
    );
    children
        .set_children(playlist.id, &ids[..1])
        .await
        .expect("sets");
    assert_eq!(
        children.children(playlist.id).await.expect("reads"),
        [ids[0]],
        "replaced"
    );
    database.items().delete(playlist.id).await.expect("deletes");
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM linked_children")
        .fetch_one(database.pool())
        .await
        .expect("counts");
    assert_eq!(left, 0, "removed with the parent");
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
async fn playlist_sharing_reads_back(pool: PgPool) {
    let owner = add_user(&pool, "owner", 1).await;
    let first = add_user(&pool, "first", 2).await;
    let second = add_user(&pool, "second", 3).await;
    let database = Database::from_pool(pool).await.expect("migrates");
    let playlist = item(ItemKind::Playlist, "/data/playlists/Mix");
    database.items().save(&playlist).await.expect("saves");
    let repository = database.playlist_access();
    assert_eq!(repository.get(playlist.id).await.expect("reads"), None);
    let mut access = PlaylistAccess::new(owner);
    // Listed against id order, which must not decide it.
    access.shares = vec![
        PlaylistShare {
            user_id: second,
            can_edit: true,
        },
        PlaylistShare {
            user_id: first,
            can_edit: false,
        },
    ];
    repository.save(playlist.id, &access).await.expect("saves");
    assert_eq!(
        repository.get(playlist.id).await.expect("reads"),
        Some(access.clone())
    );
    access.open_access = true;
    access.shares.truncate(1);
    repository.save(playlist.id, &access).await.expect("saves");
    assert_eq!(
        repository.get(playlist.id).await.expect("reads"),
        Some(access)
    );
}
