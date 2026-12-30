//! Which Jellyfin databases the importer reads: those Jellyfin 10.11 has
//! migrated (`__EFMigrationsHistory`, schema and code migrations alike),
//! and those of Jellyfin's development line after it, up to the
//! migrations listed in `DEVELOPMENT`.

use rusqlite::Connection;

use crate::import_error::ImportError;

/// Migrations a database must have run: the moves out of the legacy
/// databases and files, the UTC dates and the schema the importer reads.
const REQUIRED: [&str; 9] = [
    "MigrateActivityLogDb",
    "MigrateAuthenticationDb",
    "MigrateDisplayPreferencesDb",
    "MigrateUserDb",
    "MigrateLibraryDb",
    "MigrateLibraryUserData",
    "MigrateKeyframeData",
    "FixDates",
    "ExtendPeopleMapKey",
];

/// Every migration Jellyfin 10.11.11 knows (by name, without the date
/// prefix); a database with others comes from a newer Jellyfin.
const KNOWN: [&str; 71] = [
    "AddActivityLog",
    "AddUsers",
    "AddDisplayPreferences",
    "FixDisplayPreferencesIndex",
    "AddMaxActiveSessions",
    "AddCustomDisplayPreferences",
    "AddIndexesAndCollations",
    "NullableCustomPrefValue",
    "AddDevices",
    "AddIndexActivityLogsDateCreated",
    "RemoveEasyPassword",
    "AddTrickplayInfos",
    "UserCastReceiver",
    "AddMediaSegments",
    "MarkSegmentProviderIdNonNullable",
    "LibraryDbMigration",
    "AddedCustomDataKey",
    "AddedCustomDataKeyKey",
    "FixAncestorIdConfig",
    "FixMediaStreams",
    "FixMediaStreams2",
    "EnforceUniqueItemValue",
    "FixedCollation",
    "MakeStartEndDateNullable",
    "ChannelIdGuid",
    "AddInheritedParentalRatingSubValue",
    "AddKeyframeData",
    "AddHdr10PlusFlag",
    "FixAttachmentMigration",
    "FixAncestors",
    "FixItemValuesIndices",
    "DetachUserDataInsteadOfDelete",
    "BaseItemImageInfoDateModifiedNullable",
    "ResetJournalMode",
    "AddProperParentChildRelationBaseItemWithCascade",
    "ExtendPeopleMapKey",
    "AddNormalizedUsername",
    "AddUniqueNormalizedUsernameIndex",
    "CreateNetworkConfiguration",
    "MigrateNetworkConfiguration",
    "MigrateMusicBrainzTimeout",
    "MigrateEncodingOptions",
    "RenameEnableGroupingIntoCollections",
    "DisableTranscodingThrottling",
    "CreateUserLoggingConfigFile",
    "MigrateActivityLogDb",
    "RemoveDuplicateExtras",
    "AddDefaultPluginRepository",
    "MigrateUserDb",
    "ReaddDefaultPluginRepository",
    "MigrateDisplayPreferencesDb",
    "RemoveDownloadImagesInAdvance",
    "MigrateAuthenticationDb",
    "FixPlaylistOwner",
    "AddDefaultCastReceivers",
    "UpdateDefaultPluginRepository",
    "FixAudioData",
    "RemoveDuplicatePlaylistChildren",
    "MigrateLibraryDbCompatibilityCheck",
    "MigrateLibraryDb",
    "MoveExtractedFiles",
    "MigrateRatingLevels",
    "RefreshInternalDateModified",
    "MoveTrickplayFiles",
    "MigrateKeyframeData",
    "MigrateLibraryUserData",
    "FixDates",
    "ReseedFolderFlag",
    "CleanMusicArtist",
    "FixLibrarySubtitleDownloadLanguages",
    "UpdateNormalizedUsername",
];

/// Migrations of Jellyfin's development line after 10.11.11 (its
/// `master`, version 13.0.0, up to 2026-12-30), each read for what it
/// changes in the tables the importer reads. Most add indexes or tidy
/// rows; the ones that matter here: `AddLinkedChildrenTable` with
/// `MigrateLinkedChildren` and `StripEmbeddedLinkedChildren` move the
/// members of playlists and collections out of `Data` into the
/// `LinkedChildren` table (`list_rows`), `DropExtraIdsColumn` drops a
/// column the importer does not read, and `AddAudioSkipAndPartialPlayTracking`
/// adds user data columns with no counterpart here.
const DEVELOPMENT: [&str; 39] = [
    "RefreshCleanNames",
    "DisableLegacyAuthorization",
    "AddLinkedChildrenTable",
    "MigrateLinkedChildren",
    "ChangeOwnerIdToGuid",
    "CleanupOrphanedExtras",
    "AddForeignKeyToOwnerId",
    "DropExtraIdsColumn",
    "FixIncorrectOwnerIdRelationships",
    "AddLatestItemsDateCreatedIndexes",
    "AddIndicesToImageInfo",
    "AddBaseItemNameIndex",
    "IndexOptimizations",
    "ChangePrimaryVersionIdToGuid",
    "AddTypeCleanNameIndex",
    "AddPartialIndexForItemCounts",
    "MergeDuplicateMusicArtists",
    "MergeDuplicatePeople",
    "CleanupOrphanedExternalData",
    "RefreshCleanNamesAndValues",
    "RefreshForcedSortNames",
    "AllowDuplicatePlaylistChildren",
    "RecomputeSeriesPresentationKey",
    "AddPrimaryVersionIdIndex",
    "AddPeopleNameLowerIndex",
    "AddPeopleItemMapCoveringIndex",
    "RestorePlaylistChildrenFromMetadata",
    "AddMediaStreamFilterIndex",
    "RemoveOrphanedUserPermissionsAndPreferences",
    "ConsolidateLocalizedUserViews",
    "EnableLocalSimilarityProviders",
    "RepairAlternateVersionLinks",
    "StripEmbeddedLinkedChildren",
    "HarmonizeConflictingUserData",
    "FixNullEncoderPreset",
    "MakeOwnerIdIndexesPartial",
    "CoverAncestorIdsParentIndex",
    "AddMediaSegmentsItemIdTypeIndex",
    "AddAudioSkipAndPartialPlayTracking",
];

/// Checks that `connection` holds a database Jellyfin 10.11 has
/// migrated and no Jellyfin newer than `DEVELOPMENT` has touched.
///
/// # Errors
/// The history cannot be read, a required migration is missing, or an
/// unknown one is present.
pub fn check(connection: &Connection) -> Result<(), ImportError> {
    let names = migration_names(connection)?;
    let mut missing = Vec::new();
    for required in REQUIRED {
        if !names.iter().any(|name| name == required) {
            missing.push(required);
        }
    }
    if !missing.is_empty() {
        return Err(ImportError::Unsupported(format!(
            "the database has not been migrated by Jellyfin 10.11 (missing {}); \
             start Jellyfin 10.11 on it once, then import",
            missing.join(", ")
        )));
    }
    let mut unknown = Vec::new();
    for name in &names {
        if !KNOWN.contains(&name.as_str()) && !DEVELOPMENT.contains(&name.as_str()) {
            unknown.push(name.as_str());
        }
    }
    if !unknown.is_empty() {
        return Err(ImportError::Unsupported(format!(
            "the database comes from a Jellyfin newer than this importer knows \
             (10.11.11, or the development line up to 2026-12-30; migrations {})",
            unknown.join(", ")
        )));
    }
    Ok(())
}

/// The names of the migrations run (`<yyyyMMddHHmmss>_<Name>` without
/// the date).
fn migration_names(connection: &Connection) -> Result<Vec<String>, ImportError> {
    let context = "reading the migration history";
    let mut statement = connection
        .prepare("SELECT MigrationId FROM __EFMigrationsHistory")
        .map_err(|error| ImportError::database(context, error))?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|error| ImportError::database(context, error))?;
    let mut names = Vec::new();
    for row in rows {
        let id = row.map_err(|error| ImportError::database(context, error))?;
        let name = id.split_once('_').map_or(id.as_str(), |(_, name)| name);
        names.push(name.to_owned());
    }
    Ok(names)
}
