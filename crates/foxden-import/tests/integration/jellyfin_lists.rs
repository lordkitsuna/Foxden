//! P18.5: user data under the keys items have here, detached rows
//! reattached by key, and playlists and collections with their members,
//! owner and shares.

use std::path::Path;

use foxden_core::PlaylistShare;
use foxden_core::UserItemData;
use foxden_db::Database;
use foxden_import::ImportTarget;
use foxden_import::JellyfinImport;
use foxden_import::JellyfinSource;
use foxden_import::PathMapping;
use foxden_import::SourceOptions;
use rusqlite::Connection;
use sqlx::PgPool;
use uuid::Uuid;
use uuid::uuid;

use crate::common;

const ADMIN: Uuid = uuid!("2CC01668-0B93-4ED9-AFE6-6FB9F2ACE9E2");
const VIEWER: Uuid = uuid!("97FC22D3-E791-4F5F-BB77-2EF0A1D36F14");
/// The viewer in `testdata/jellyfin-unstable` (items keep their ids there).
const UNSTABLE_VIEWER: Uuid = uuid!("64F0CFD2-2FFC-47C2-A1ED-96E6A2EC0A83");
const HEAT: Uuid = uuid!("E1245117-2622-A2DD-E24D-629C942B1433");
const BIG_BUCK_BUNNY: Uuid = uuid!("4216013F-9573-0304-F9D9-979A8C67A36F");
const SINTEL: Uuid = uuid!("4D9BAE7B-A369-F704-2226-5CC2C7634E95");
const EPISODE_2: Uuid = uuid!("E410C6F2-D432-FFEE-6305-97DA6A87D457");
const FIXTURE_SONG: Uuid = uuid!("8236908C-0B6F-648E-336D-B6859B0B56E7");
const FLAC_TRACK: Uuid = uuid!("1BCE0C0E-4BE4-F5F0-94F8-20A9B9CD512A");
const MP3_TRACK: Uuid = uuid!("CE309023-BBA4-2A65-2188-A3104E97F38C");

/// The installation at `program_data` imported into `database`, with
/// `folder` as this server's program data folder.
async fn import(database: &Database, program_data: &Path, folder: &Path) -> JellyfinImport {
    import_with_media(
        database,
        program_data,
        &common::fixture().join("media"),
        folder,
    )
    .await
}

/// `import`, with Jellyfin's `/media` at `media`.
async fn import_with_media(
    database: &Database,
    program_data: &Path,
    media: &Path,
    folder: &Path,
) -> JellyfinImport {
    let source = JellyfinSource::open(&SourceOptions {
        program_data: program_data.to_owned(),
        config_dir: None,
        mappings: vec![PathMapping {
            from: "/media".to_owned(),
            to: media.to_owned(),
        }],
    })
    .expect("the installation opens");
    let config_dir = folder.join("config");
    let target = ImportTarget {
        data_dir: folder,
        config_dir: &config_dir,
        trickplay_dir: &foxden_core::TrickplayStore::default_root(
            &foxden_core::ServerPaths::internal_data_dir_of(folder),
        ),
    };
    let import = JellyfinImport::read(&source, &target).expect("reads");
    import.write(database).await.expect("writes");
    import
}

/// `user`'s data on `item`, under the item's key here.
async fn user_data(
    database: &Database,
    import: &JellyfinImport,
    user: Uuid,
    item: Uuid,
) -> UserItemData {
    let id = common::ours(import, item);
    let key = &import
        .items()
        .iter()
        .find(|candidate| candidate.id == id)
        .expect("the item is imported")
        .user_data_key;
    database
        .user_data()
        .get(user, key)
        .await
        .expect("reads")
        .expect("imported")
}

#[foxden_test_database::test]
async fn played_state_positions_and_ratings_carry_over(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &common::program_data(), folder.path()).await;
    let heat = user_data(&database, &import, ADMIN, HEAT).await;
    assert!(heat.played);
    assert_eq!(heat.play_count, 1);
    let played = heat.last_played_date.map(|date| date.to_rfc3339());
    assert_eq!(played.as_deref(), Some("2026-01-02T03:04:05+00:00"));
    let episode = user_data(&database, &import, ADMIN, EPISODE_2).await;
    assert_eq!(episode.playback_position_ticks, 12_345_678);
    let song = user_data(&database, &import, VIEWER, FIXTURE_SONG).await;
    assert_eq!(song.rating.map(|rating| rating.value()), Some(8.5));
    let track = user_data(&database, &import, VIEWER, FLAC_TRACK).await;
    assert!(track.is_favorite);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM user_data")
        .fetch_one(database.pool())
        .await
        .expect("counts");
    assert_eq!(rows, 7, "one row per user and item, not per key");
}

#[foxden_test_database::test]
async fn detached_user_data_is_reattached_by_key(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    // Detached rows under each of Sintel's keys (one is the key it has
    // here) and under a key no item has; stale ones under Heat's keys,
    // which has live rows.
    let admin = ADMIN.to_string().to_uppercase();
    let keys = [
        "45745",
        "4d9bae7b-a369-f704-2226-5cc2c7634e95",
        "gone",
        "949",
        "tt0113277",
        "e1245117-2622-a2dd-e24d-629c942b1433",
    ];
    for key in keys {
        connection
            .execute(
                "INSERT INTO UserData (ItemId, UserId, CustomDataKey, IsFavorite, PlayCount,
                                       PlaybackPositionTicks, Played)
                 VALUES ('00000000-0000-0000-0000-000000000001', ?1, ?2, 1, 0, 777, 0)",
                [admin.as_str(), key],
            )
            .expect("adds a detached row");
    }
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &program_data, folder.path()).await;
    let sintel = user_data(&database, &import, ADMIN, SINTEL).await;
    assert!(sintel.is_favorite);
    assert_eq!(sintel.playback_position_ticks, 777);
    let heat = user_data(&database, &import, ADMIN, HEAT).await;
    assert!(heat.played && !heat.is_favorite, "the live rows win");
    assert_eq!(heat.playback_position_ticks, 0);
    assert_eq!(
        import.notes(),
        ["4 user data rows belong to no imported item or user and are left out"]
    );
}

#[foxden_test_database::test]
async fn playlists_and_collections_keep_members_and_shares(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &common::program_data(), folder.path()).await;
    let named = |name: &str| {
        import
            .items()
            .iter()
            .find(|item| item.names.name == name)
            .expect("imported")
            .id
    };
    let playlist = named("Fixture Mix");
    let members = database
        .linked_children()
        .children(playlist)
        .await
        .expect("reads");
    assert_eq!(
        members,
        [
            common::ours(&import, MP3_TRACK),
            common::ours(&import, FLAC_TRACK)
        ]
    );
    let access = database
        .playlist_access()
        .get(playlist)
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(access.owner_user_id, ADMIN);
    assert!(!access.open_access);
    assert_eq!(
        access.shares,
        [PlaylistShare {
            user_id: VIEWER,
            can_edit: false,
        }]
    );
    let collection = database
        .linked_children()
        .children(named("Fixture Set"))
        .await
        .expect("reads");
    assert_eq!(
        collection,
        [
            common::ours(&import, HEAT),
            common::ours(&import, BIG_BUCK_BUNNY)
        ],
        "found by path"
    );
}

#[foxden_test_database::test]
async fn members_in_the_development_lines_table_are_imported(pool: PgPool) {
    // That line keeps them in a LinkedChildren table, no longer in Data.
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let fixture = common::unstable_fixture();
    let import = import_with_media(
        &database,
        &fixture.join("program-data"),
        &fixture.join("media"),
        folder.path(),
    )
    .await;
    let named = |name: &str| {
        import
            .items()
            .iter()
            .find(|item| item.names.name == name)
            .expect("imported")
            .id
    };
    let linked = database.linked_children();
    assert_eq!(
        linked.children(named("Fixture Mix")).await.expect("reads"),
        [
            common::ours(&import, MP3_TRACK),
            common::ours(&import, FLAC_TRACK)
        ]
    );
    assert_eq!(
        linked.children(named("Fixture Set")).await.expect("reads"),
        [
            common::ours(&import, HEAT),
            common::ours(&import, BIG_BUCK_BUNNY)
        ]
    );
    let access = database
        .playlist_access()
        .get(named("Fixture Mix"))
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(access.shares.len(), 1, "owner and shares stay in Data");
    let song = user_data(&database, &import, UNSTABLE_VIEWER, FIXTURE_SONG).await;
    assert_eq!(song.rating.map(|rating| rating.value()), Some(8.5));
}

/// A user shared twice (Jellyfin keeps the list a client sent) is
/// imported once, with the first share; the second broke the import.
#[foxden_test_database::test]
async fn a_playlist_shared_twice_with_a_user_keeps_the_first_share(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    let shares = format!(
        r#"[{{"UserId": "{VIEWER}", "CanEdit": false}}, {{"UserId": "{VIEWER}", "CanEdit": true}}]"#
    );
    let changed = connection
        .execute(
            "UPDATE BaseItems SET Data = json_set(Data, '$.Shares', json(?1))
             WHERE Name = 'Fixture Mix'",
            [shares],
        )
        .expect("shares the playlist twice");
    assert_eq!(changed, 1, "the fixture has the playlist");
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let import = import(&database, &program_data, folder.path()).await;
    let playlist = import
        .items()
        .iter()
        .find(|item| item.names.name == "Fixture Mix")
        .expect("imported")
        .id;
    let access = database
        .playlist_access()
        .get(playlist)
        .await
        .expect("reads")
        .expect("stored");
    assert_eq!(
        access.shares,
        [PlaylistShare {
            user_id: VIEWER,
            can_edit: false,
        }],
        "one share, the first"
    );
}
