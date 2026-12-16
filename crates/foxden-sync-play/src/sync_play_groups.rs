//! `SyncPlayGroups`: every group, and which group each session is in
//! (Jellyfin's `SyncPlayManager`). A session is in one group at most;
//! empty groups go away.

use std::collections::HashMap;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use uuid::Uuid;

use crate::CreatorPlayback;
use crate::Delivery;
use crate::Group;
use crate::GroupId;
use crate::GroupInfo;
use crate::GuestLink;
use crate::GuestLinks;
use crate::GuestPass;
use crate::GuestRefusal;
use crate::Member;
use crate::Message;
use crate::NewGuest;
use crate::NewMember;
use crate::Request;
use crate::SessionId;
use crate::SyncPlaySettings;

/// The groups.
#[derive(Debug, Default)]
pub struct SyncPlayGroups {
    groups: HashMap<GroupId, Group>,
    by_session: HashMap<SessionId, GroupId>,
    settings: SyncPlaySettings,
    guests: GuestLinks,
}

/// A group as listed: its info and its queue's items (to check access).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedGroup {
    pub info: GroupInfo,
    pub item_ids: Vec<ItemId>,
}

/// A link as listed: the link and how many guests it has now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedGuestLink {
    pub link: GuestLink,
    pub guests: usize,
}

impl SyncPlayGroups {
    #[must_use]
    pub fn new(settings: SyncPlaySettings) -> Self {
        Self {
            settings,
            ..Self::default()
        }
    }

    /// New settings, for every group.
    pub fn set_settings(&mut self, settings: SyncPlaySettings) {
        self.settings = settings;
        for group in self.groups.values_mut() {
            group.set_settings(settings);
        }
    }

    /// `NewGroup`: the creator leaves its group first.
    pub fn create(
        &mut self,
        creator: NewMember,
        name: &str,
        playing: Option<&CreatorPlayback>,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) -> GroupInfo {
        self.leave_quietly(&creator.session_id, now, out);
        let id = GroupId::new_random();
        let mut group = Group::new(id, name, self.settings);
        self.by_session.insert(creator.session_id.clone(), id);
        group.create(creator, playing, now, out);
        let info = group.info(now);
        self.groups.insert(id, group);
        info
    }

    /// `JoinGroup` (the caller checked the joiner may see the group's
    /// items); `GroupDoesNotExist` for an unknown group.
    pub fn join(
        &mut self,
        group_id: GroupId,
        member: NewMember,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        if !self.groups.contains_key(&group_id) {
            out.push(no_group(&member.session_id, Message::GroupDoesNotExist));
            return;
        }
        if self.by_session.get(&member.session_id) != Some(&group_id) {
            self.leave_quietly(&member.session_id, now, out);
        }
        self.by_session.insert(member.session_id.clone(), group_id);
        if let Some(group) = self.groups.get_mut(&group_id) {
            group.join(member, now, out);
        }
    }

    /// `LeaveGroup`; `NotInGroup` for a session in none.
    pub fn leave(&mut self, session_id: &SessionId, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        if !self.leave_quietly(session_id, now, out) {
            out.push(no_group(session_id, Message::NotInGroup));
        }
    }

    fn leave_quietly(
        &mut self,
        session_id: &SessionId,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) -> bool {
        let Some(group_id) = self.by_session.remove(session_id) else {
            return false;
        };
        self.guests.session_left(session_id);
        if let Some(group) = self.groups.get_mut(&group_id) {
            group.leave(session_id, now, out);
            if group.is_empty() {
                self.groups.remove(&group_id);
                self.guests.group_ended(group_id);
            }
        }
        true
    }

    /// A request of a member; `NotInGroup` for a session in none.
    pub fn handle(
        &mut self,
        session_id: &SessionId,
        request: Request,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        match self.group_mut(session_id) {
            Some(group) => group.handle(session_id, request, now, out),
            None => out.push(no_group(session_id, Message::NotInGroup)),
        }
    }

    /// The group of a session.
    #[must_use]
    pub fn group_of(&self, session_id: &SessionId) -> Option<&Group> {
        self.by_session
            .get(session_id)
            .and_then(|id| self.groups.get(id))
    }

    fn group_mut(&mut self, session_id: &SessionId) -> Option<&mut Group> {
        let id = self.by_session.get(session_id)?;
        self.groups.get_mut(id)
    }

    #[must_use]
    pub fn get(&self, group_id: GroupId) -> Option<&Group> {
        self.groups.get(&group_id)
    }

    /// Every group someone is connected to, with its items (a group whose
    /// members all dropped out waits for them unlisted).
    #[must_use]
    pub fn list(&self, now: DateTime<Utc>) -> Vec<ListedGroup> {
        let mut listed = Vec::new();
        for group in self.groups.values() {
            if !group.members.iter().any(Member::is_connected) {
                continue;
            }
            listed.push(ListedGroup {
                info: group.info(now),
                item_ids: group.item_ids(),
            });
        }
        listed
    }

    /// `IsUserActive`: one of the user's sessions is in a group.
    #[must_use]
    pub fn is_user_active(&self, user_id: Uuid) -> bool {
        self.groups
            .values()
            .any(|group| group.members.iter().any(|member| member.user_id == user_id))
    }

    /// A session ended; its member waits for it to come back.
    pub fn session_ended(
        &mut self,
        session_id: &SessionId,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        if let Some(group) = self.group_mut(session_id) {
            group.disconnect(session_id, now, out);
        }
    }

    /// A session's socket opened; a member that was gone is resynced.
    pub fn session_connected(
        &mut self,
        session_id: &SessionId,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) {
        if let Some(group) = self.group_mut(session_id) {
            group.reconnect(session_id, now, out);
        }
    }

    /// The timers of every group.
    pub fn tick(&mut self, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        for session_id in self.guests.expire(now) {
            self.leave_quietly(&session_id, now, out);
        }
        let mut empty = Vec::new();
        for (id, group) in &mut self.groups {
            for session_id in group.tick(now, out) {
                self.by_session.remove(&session_id);
                self.guests.session_left(&session_id);
            }
            if group.is_empty() {
                empty.push(*id);
            }
        }
        for id in empty {
            self.groups.remove(&id);
            self.guests.group_ended(id);
        }
    }

    /// Adds a link into its group; false when the group is gone.
    pub fn add_guest_link(&mut self, link: GuestLink) -> bool {
        if !self.groups.contains_key(&link.group_id) {
            return false;
        }
        self.guests.add(link);
        true
    }

    /// The links into `group_id`, oldest first, with their guest counts.
    #[must_use]
    pub fn guest_links(&self, group_id: GroupId) -> Vec<ListedGuestLink> {
        let mut links = Vec::new();
        for link in self.guests.of_group(group_id) {
            links.push(ListedGuestLink {
                guests: self.guest_count(&link.code),
                link: link.clone(),
            });
        }
        links
    }

    /// How many guests hold a pass of link `code`.
    #[must_use]
    pub fn guest_count(&self, code: &str) -> usize {
        self.guests.guest_count(code)
    }

    /// The link `code`, while it lasts.
    #[must_use]
    pub fn guest_link(&self, code: &str, now: DateTime<Utc>) -> Option<&GuestLink> {
        self.guests.link(code, now)
    }

    /// Ends link `code`: its guests leave the group.
    pub fn revoke_guest_link(&mut self, code: &str, now: DateTime<Utc>, out: &mut Vec<Delivery>) {
        for session_id in self.guests.remove_link(code) {
            self.leave_quietly(&session_id, now, out);
        }
    }

    /// Lets a guest in through its link.
    ///
    /// # Errors
    /// The link ended or is full.
    pub fn admit_guest(
        &mut self,
        guest: NewGuest,
        now: DateTime<Utc>,
    ) -> Result<GuestPass, GuestRefusal> {
        self.guests.admit(guest, now)
    }

    /// The pass of the guest token `token`, while its link lasts.
    #[must_use]
    pub fn guest(&self, token: &str, now: DateTime<Utc>) -> Option<&GuestPass> {
        self.guests.pass(token, now)
    }

    /// `JoinGroup` for the guest of `token`, into its link's group only;
    /// false otherwise.
    pub fn join_guest(
        &mut self,
        token: &str,
        group_id: GroupId,
        member: NewMember,
        now: DateTime<Utc>,
        out: &mut Vec<Delivery>,
    ) -> bool {
        if self
            .guest(token, now)
            .is_none_or(|pass| pass.group_id != group_id)
        {
            return false;
        }
        self.guests.bind(token, member.session_id.clone());
        self.join(group_id, member, now, out);
        true
    }

    /// Whether any group exists (the timer may rest otherwise).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }
}

/// A message about there being no group.
fn no_group(session_id: &SessionId, message: Message) -> Delivery {
    Delivery {
        session_id: session_id.clone(),
        group_id: None,
        message,
    }
}
