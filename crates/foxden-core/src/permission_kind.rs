//! `PermissionKind`: the user permissions (Jellyfin `PermissionKind`).

use crate::name_enum::name_enum;

name_enum! {
    /// One boolean user permission.
    pub enum PermissionKind {
        IsAdministrator,
        IsHidden,
        IsDisabled,
        EnableSharedDeviceControl,
        EnableRemoteAccess,
        EnableLiveTvManagement,
        EnableLiveTvAccess,
        EnableMediaPlayback,
        EnableAudioPlaybackTranscoding,
        EnableVideoPlaybackTranscoding,
        EnableContentDeletion,
        EnableContentDownloading,
        EnableSyncTranscoding,
        EnableMediaConversion,
        EnableAllDevices,
        EnableAllChannels,
        EnableAllFolders,
        EnablePublicSharing,
        EnableRemoteControlOfOtherUsers,
        EnablePlaybackRemuxing,
        ForceRemoteSourceTranscoding,
        EnableCollectionManagement,
        EnableSubtitleManagement,
        EnableLyricManagement,
    }
}
