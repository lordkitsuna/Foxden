//! `PlaylistAccess`: who may see and change a playlist (Jellyfin's
//! `OwnerUserId`, `OpenAccess` and `Shares`).

use uuid::Uuid;

/// A user the playlist is shared with (`PlaylistUserPermissions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaylistShare {
    pub user_id: Uuid,
    pub can_edit: bool,
}

/// A playlist's owner and sharing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistAccess {
    pub owner_user_id: Uuid,
    /// Every user may see it.
    pub open_access: bool,
    /// In the order they were added.
    pub shares: Vec<PlaylistShare>,
}

impl PlaylistAccess {
    /// A private playlist of `owner_user_id`, shared with no one.
    #[must_use]
    pub const fn new(owner_user_id: Uuid) -> Self {
        Self {
            owner_user_id,
            open_access: false,
            shares: Vec::new(),
        }
    }

    /// `Playlist.IsVisible` for a playlist the server keeps: open, owned
    /// by the user or shared with them.
    #[must_use]
    pub fn is_visible_to(&self, user_id: Uuid) -> bool {
        self.open_access
            || self.owner_user_id == user_id
            || self.shares.iter().any(|share| share.user_id == user_id)
    }

    /// The user's share, if the playlist is shared with them.
    #[must_use]
    pub fn share_for(&self, user_id: Uuid) -> Option<PlaylistShare> {
        self.shares
            .iter()
            .copied()
            .find(|share| share.user_id == user_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_when_open_owned_or_shared() {
        let owner = Uuid::from_u128(1);
        let friend = Uuid::from_u128(2);
        let stranger = Uuid::from_u128(3);
        let mut access = PlaylistAccess::new(owner);
        assert!(access.is_visible_to(owner));
        assert!(!access.is_visible_to(friend));
        access.shares.push(PlaylistShare {
            user_id: friend,
            can_edit: true,
        });
        assert!(access.is_visible_to(friend));
        assert_eq!(
            access.share_for(friend).map(|share| share.can_edit),
            Some(true)
        );
        assert!(!access.is_visible_to(stranger));
        access.open_access = true;
        assert!(access.is_visible_to(stranger));
        assert_eq!(access.share_for(stranger), None);
    }
}
