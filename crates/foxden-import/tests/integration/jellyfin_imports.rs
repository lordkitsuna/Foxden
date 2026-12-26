//! P18.3: the fixture imported into an empty database: libraries, users
//! with their policy and profile image, sessions that stay valid, API
//! keys, display preferences and the activity log.

use std::path::Path;
use std::path::PathBuf;

use foxden_core::DisplayPreferences;
use foxden_core::HomeSection;
use foxden_core::HomeSectionType;
use foxden_core::PermissionKind;
use foxden_core::ServerIdentity;
use foxden_db::ActivityQuery;
use foxden_db::Database;
use foxden_db::DisplayPreferencesKey;
use foxden_db::NewActivity;
use foxden_import::ImportError;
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

fn source() -> JellyfinSource {
    source_at(common::program_data())
}

/// The installation whose program data folder is `program_data`, with
/// the fixture's media.
fn source_at(program_data: PathBuf) -> JellyfinSource {
    JellyfinSource::open(&SourceOptions {
        program_data,
        config_dir: None,
        mappings: vec![PathMapping {
            from: "/media".to_owned(),
            to: common::fixture().join("media"),
        }],
    })
    .expect("the fixture opens")
}

/// The fixture imported into `database`, this server's folders in
/// `folder`.
async fn imported(database: &Database, folder: &Path) -> JellyfinImport {
    imported_from(&source(), database, folder).await
}

/// `source` imported into `database`, this server's folders in `folder`.
async fn imported_from(
    source: &JellyfinSource,
    database: &Database,
    folder: &Path,
) -> JellyfinImport {
    let config_dir = folder.join("config");
    let target = ImportTarget {
        data_dir: folder,
        config_dir: &config_dir,
        trickplay_dir: &foxden_core::TrickplayStore::default_root(
            &foxden_core::ServerPaths::internal_data_dir_of(folder),
        ),
    };
    let import = JellyfinImport::read(source, &target).expect("reads");
    import.write(database).await.expect("writes");
    import
}

#[foxden_test_database::test]
async fn users_keep_their_ids_policy_and_image(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = imported(&database, folder.path()).await;
    assert!(import.notes().is_empty(), "{:?}", import.notes());
    let users = database
        .users()
        .details(&[ADMIN, VIEWER])
        .await
        .expect("reads");
    let admin = users.iter().find(|user| user.id == ADMIN).expect("admin");
    let viewer = users.iter().find(|user| user.id == VIEWER).expect("viewer");
    assert!(admin.has_permission(PermissionKind::IsAdministrator));
    assert!(!viewer.has_permission(PermissionKind::IsAdministrator));
    assert!(!viewer.has_permission(PermissionKind::EnableAllFolders));
    assert_eq!(viewer.preference("EnabledFolders").len(), 2);
    assert_eq!(viewer.preference("BlockedTags"), ["blocked"]);
    assert_eq!(viewer.subtitle_mode, "Always", "the fixture's choice");
    assert_eq!(viewer.cast_receiver_id.as_deref(), Some("F007D354"));
    let hash = viewer.password_hash.as_deref().expect("a password");
    assert!(
        hash.starts_with("$PBKDF2-SHA512$"),
        "kept as Jellyfin wrote it"
    );
    let image = viewer.profile_image_path.as_deref().expect("an image");
    let expected = folder.path().join("config/users/viewer/profile.png");
    assert_eq!(Path::new(image), expected);
    assert!(expected.is_file(), "the image file was copied");
}

/// The server keeps Jellyfin's id, so clients know it again.
#[foxden_test_database::test]
async fn the_server_keeps_its_id(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    imported(&database, folder.path()).await;
    let identity =
        ServerIdentity::load_or_create(&folder.path().join("data")).expect("reads the id");
    assert_eq!(identity.id, "98a603668873401fb450cbd2871bf469");
}

/// A database Jellyfin never ran `AddNormalizedUsername` on (its May
/// 2026 migrations): the names are filled in as Jellyfin would.
#[foxden_test_database::test]
async fn users_without_a_normalized_name_get_one(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    connection
        .execute_batch(
            "DROP INDEX IX_Users_NormalizedUsername;
             ALTER TABLE Users DROP COLUMN NormalizedUsername;
             DELETE FROM __EFMigrationsHistory WHERE MigrationId LIKE '%NormalizedUsername%';",
        )
        .expect("alters");
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    imported_from(&source_at(program_data), &database, folder.path()).await;
    let users = database.users();
    for (name, id) in [("ADMIN", ADMIN), ("VIEWER", VIEWER)] {
        let found = users.id_by_normalized_name(name).await.expect("reads");
        assert_eq!(found, Some(id), "{name}");
    }
}

/// A user name that cannot be a folder name (audit 2026-12-25): the
/// profile image goes into a folder named after the user's id, as the
/// server's own uploads do, never above `<config>/users`.
#[foxden_test_database::test]
async fn a_name_with_a_slash_keeps_the_image_below_users(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let installation = tempfile::tempdir().expect("a folder");
    let program_data = common::copy_program_data(installation.path());
    let connection = Connection::open(program_data.join("data/jellyfin.db")).expect("opens");
    connection
        .execute_batch(
            "UPDATE Users SET Username = '../../escape', NormalizedUsername = '../../ESCAPE'
             WHERE Username = 'viewer';",
        )
        .expect("renames");
    drop(connection);
    let folder = tempfile::tempdir().expect("a folder");
    let import = imported_from(&source_at(program_data), &database, folder.path()).await;
    assert!(
        import
            .notes()
            .iter()
            .any(|note| note.contains("cannot be a folder name")),
        "{:?}",
        import.notes()
    );
    let users = database.users().details(&[VIEWER]).await.expect("reads");
    let viewer = users.first().expect("viewer");
    let image = viewer.profile_image_path.as_deref().expect("an image");
    let expected = folder
        .path()
        .join("config/users")
        .join(VIEWER.simple().to_string())
        .join("profile.png");
    assert_eq!(Path::new(image), expected);
    assert!(expected.is_file(), "the image file was copied");
    assert!(
        !folder.path().join("escape").exists() && !installation.path().join("escape").exists(),
        "nothing written above the users folder"
    );
}

#[foxden_test_database::test]
async fn sessions_and_api_keys_stay_valid(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    imported(&database, folder.path()).await;
    let source = source();
    let mut statement = source
        .connection()
        .prepare("SELECT UserId, AccessToken FROM Devices")
        .expect("prepares");
    struct Session {
        user_id: String,
        token: String,
    }
    let sessions: Vec<Session> = statement
        .query_map([], |row| {
            Ok(Session {
                user_id: row.get(0)?,
                token: row.get(1)?,
            })
        })
        .expect("queries")
        .map(|row| row.expect("a row"))
        .collect();
    assert_eq!(sessions.len(), 2);
    for session in &sessions {
        let device = database
            .devices()
            .by_access_token(&session.token)
            .await
            .expect("reads")
            .expect("the token still signs in");
        assert_eq!(
            device.user_id,
            Uuid::parse_str(&session.user_id).expect("a GUID")
        );
    }
    let keys = database.api_keys().list().await.expect("reads");
    let names: Vec<&str> = keys.iter().map(|key| key.name.as_str()).collect();
    assert_eq!(names, ["fixture-app"]);
}

#[foxden_test_database::test]
async fn display_preferences_are_merged(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    imported(&database, folder.path()).await;
    let preferences = database
        .display_preferences()
        .get(DisplayPreferencesKey {
            user_id: ADMIN,
            item_id: uuid!("3CE5B65D-E116-D731-65D1-EFC4A30EC35C"),
            client: "emby",
        })
        .await
        .expect("reads")
        .expect("stored");
    let expected = DisplayPreferences {
        home_sections: vec![
            HomeSection {
                order: 0,
                kind: HomeSectionType::Resume,
            },
            HomeSection {
                order: 1,
                kind: HomeSectionType::SmallLibraryTiles,
            },
        ],
        remember_sorting: true,
        enable_next_video_info_overlay: true,
        dashboard_theme: Some(String::new()),
        tv_home: Some(String::new()),
        ..DisplayPreferences::default()
    };
    assert_eq!(preferences, expected);
}

#[foxden_test_database::test]
async fn the_activity_log_keeps_its_entries(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    imported(&database, folder.path()).await;
    let page = database
        .activity_log()
        .page(ActivityQuery {
            limit: 100,
            ..ActivityQuery::default()
        })
        .await
        .expect("reads");
    assert_eq!(page.total, 6);
    let oldest = page.entries.last().expect("entries");
    assert_eq!(oldest.id, 1);
    assert_eq!(oldest.kind, "UserPasswordChanged");
    assert_eq!(oldest.severity, "Information");
    let next = database
        .activity_log()
        .create(&NewActivity {
            name: "after the import".to_owned(),
            overview: None,
            short_overview: None,
            kind: "Test".to_owned(),
            user_id: ADMIN,
            item_id: None,
            severity: "Information".to_owned(),
        })
        .await
        .expect("a new entry gets the next id");
    assert_eq!(next.id, 7);
}

#[foxden_test_database::test]
async fn a_second_import_is_refused(pool: PgPool) {
    let database = Database::from_pool(pool).await.expect("migrates");
    let folder = tempfile::tempdir().expect("a folder");
    let import = imported(&database, folder.path()).await;
    match import.write(&database).await {
        Err(ImportError::Unsupported(message)) => {
            assert!(message.contains("new database"), "{message}");
        }
        other => panic!("a second import is refused, got {other:?}"),
    }
    let libraries = database.libraries().all().await.expect("reads");
    assert_eq!(libraries.len(), 4, "the first import stays");
}
