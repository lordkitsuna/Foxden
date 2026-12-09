//! P18.3: the fixture imported into an empty database: libraries, users
//! with their policy and profile image, sessions that stay valid, API
//! keys, display preferences and the activity log.

use std::path::Path;

use jf_core::DisplayPreferences;
use jf_core::HomeSection;
use jf_core::HomeSectionType;
use jf_core::PermissionKind;
use jf_db::ActivityQuery;
use jf_db::Database;
use jf_db::DisplayPreferencesKey;
use jf_db::NewActivity;
use jf_import::ImportError;
use jf_import::ImportTarget;
use jf_import::JellyfinImport;
use jf_import::JellyfinSource;
use jf_import::PathMapping;
use jf_import::SourceOptions;
use sqlx::PgPool;
use uuid::Uuid;
use uuid::uuid;

use crate::common;

const ADMIN: Uuid = uuid!("2CC01668-0B93-4ED9-AFE6-6FB9F2ACE9E2");
const VIEWER: Uuid = uuid!("97FC22D3-E791-4F5F-BB77-2EF0A1D36F14");

fn source() -> JellyfinSource {
    JellyfinSource::open(&SourceOptions {
        program_data: common::program_data(),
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
    let config_dir = folder.join("config");
    let target = ImportTarget {
        data_dir: folder,
        config_dir: &config_dir,
    };
    let import = JellyfinImport::read(&source(), &target).expect("reads");
    import.write(database).await.expect("writes");
    import
}

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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

#[sqlx::test(migrator = "jf_db::MIGRATOR")]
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
