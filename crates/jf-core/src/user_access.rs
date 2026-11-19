//! `UserAccess`: what authorization needs to know about a user.

use uuid::Uuid;

use crate::AccessSchedule;
use crate::PermissionKind;

/// A user's identity, permissions and access schedules.
#[derive(Debug, Clone, PartialEq)]
pub struct UserAccess {
    pub id: Uuid,
    pub username: String,
    /// The permissions that are on.
    pub permissions: Vec<PermissionKind>,
    pub access_schedules: Vec<AccessSchedule>,
}

impl UserAccess {
    /// Jellyfin `User.HasPermission`.
    #[must_use]
    pub fn has_permission(&self, kind: PermissionKind) -> bool {
        self.permissions.contains(&kind)
    }
}
