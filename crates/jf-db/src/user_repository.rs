//! `UserRepository`: users as authorization needs them.

use jf_core::AccessSchedule;
use jf_core::DynamicDayOfWeek;
use jf_core::PermissionKind;
use jf_core::UserAccess;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// One row of `queries/user_access.sql`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "one column per Jellyfin permission"
)]
struct UserAccessRow {
    id: Uuid,
    username: String,
    is_administrator: bool,
    is_hidden: bool,
    is_disabled: bool,
    enable_shared_device_control: bool,
    enable_remote_access: bool,
    enable_live_tv_management: bool,
    enable_live_tv_access: bool,
    enable_media_playback: bool,
    enable_audio_playback_transcoding: bool,
    enable_video_playback_transcoding: bool,
    enable_content_deletion: bool,
    enable_content_downloading: bool,
    enable_sync_transcoding: bool,
    enable_media_conversion: bool,
    enable_all_devices: bool,
    enable_all_channels: bool,
    enable_all_folders: bool,
    enable_public_sharing: bool,
    enable_remote_control_of_other_users: bool,
    enable_playback_remuxing: bool,
    force_remote_source_transcoding: bool,
    enable_collection_management: bool,
    enable_subtitle_management: bool,
    enable_lyric_management: bool,
    schedule_days: Vec<String>,
    schedule_starts: Vec<f64>,
    schedule_ends: Vec<f64>,
}

impl UserAccessRow {
    fn permissions(&self) -> Vec<PermissionKind> {
        use PermissionKind as Kind;
        [
            (Kind::IsAdministrator, self.is_administrator),
            (Kind::IsHidden, self.is_hidden),
            (Kind::IsDisabled, self.is_disabled),
            (
                Kind::EnableSharedDeviceControl,
                self.enable_shared_device_control,
            ),
            (Kind::EnableRemoteAccess, self.enable_remote_access),
            (Kind::EnableLiveTvManagement, self.enable_live_tv_management),
            (Kind::EnableLiveTvAccess, self.enable_live_tv_access),
            (Kind::EnableMediaPlayback, self.enable_media_playback),
            (
                Kind::EnableAudioPlaybackTranscoding,
                self.enable_audio_playback_transcoding,
            ),
            (
                Kind::EnableVideoPlaybackTranscoding,
                self.enable_video_playback_transcoding,
            ),
            (Kind::EnableContentDeletion, self.enable_content_deletion),
            (
                Kind::EnableContentDownloading,
                self.enable_content_downloading,
            ),
            (Kind::EnableSyncTranscoding, self.enable_sync_transcoding),
            (Kind::EnableMediaConversion, self.enable_media_conversion),
            (Kind::EnableAllDevices, self.enable_all_devices),
            (Kind::EnableAllChannels, self.enable_all_channels),
            (Kind::EnableAllFolders, self.enable_all_folders),
            (Kind::EnablePublicSharing, self.enable_public_sharing),
            (
                Kind::EnableRemoteControlOfOtherUsers,
                self.enable_remote_control_of_other_users,
            ),
            (Kind::EnablePlaybackRemuxing, self.enable_playback_remuxing),
            (
                Kind::ForceRemoteSourceTranscoding,
                self.force_remote_source_transcoding,
            ),
            (
                Kind::EnableCollectionManagement,
                self.enable_collection_management,
            ),
            (
                Kind::EnableSubtitleManagement,
                self.enable_subtitle_management,
            ),
            (Kind::EnableLyricManagement, self.enable_lyric_management),
        ]
        .into_iter()
        .filter_map(|(kind, on)| on.then_some(kind))
        .collect()
    }
}

impl TryFrom<UserAccessRow> for UserAccess {
    type Error = Error;

    fn try_from(row: UserAccessRow) -> Result<Self, Error> {
        let permissions = row.permissions();
        let mut access_schedules = Vec::with_capacity(row.schedule_days.len());
        for ((day, start_hour), end_hour) in row
            .schedule_days
            .iter()
            .zip(row.schedule_starts)
            .zip(row.schedule_ends)
        {
            let day_of_week: DynamicDayOfWeek = day.parse()?;
            access_schedules.push(AccessSchedule {
                day_of_week,
                start_hour,
                end_hour,
            });
        }
        Ok(Self {
            id: row.id,
            username: row.username,
            permissions,
            access_schedules,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct UserRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> UserRepository<'pool> {
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The user's permissions and schedules, in one query.
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn access(&self, id: Uuid) -> Result<Option<UserAccess>, Error> {
        let row = sqlx::query_file_as!(UserAccessRow, "queries/user_access.sql", id)
            .fetch_optional(self.pool)
            .await?;
        row.map(UserAccess::try_from).transpose()
    }
}
