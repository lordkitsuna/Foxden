//! `GuestLinks`: links that let people without an account into one group
//! (P21.5, ADR 0066), and the passes of the guests who came in through
//! them. A link ends at its expiry, when its group ends or when it is
//! revoked; a pass ends with its link, when its guest leaves the group,
//! or when the guest never joined within [`JOIN_WINDOW`].

use std::collections::HashMap;

use chrono::DateTime;
use chrono::TimeDelta;
use chrono::Utc;
use uuid::Uuid;

use crate::GroupId;
use crate::SessionId;

/// How long a pass waits for its guest to join the group.
pub const JOIN_WINDOW: TimeDelta = TimeDelta::minutes(10);

/// The most guests one link lets in at once, whatever its creator chose:
/// a link is shared, so one without a ceiling could mint passes without
/// end.
pub const MAX_GUESTS_PER_LINK: u32 = 50;

/// What the creator chose for a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuestLinkOptions {
    /// Guests may control playback, not only watch.
    pub control: bool,
    /// The most guests at once; `None` for [`MAX_GUESTS_PER_LINK`] (also
    /// the ceiling of any number given).
    pub max_guests: Option<u32>,
    /// When the link ends at the latest.
    pub expires: DateTime<Utc>,
}

impl GuestLinkOptions {
    /// The most guests the link lets in at once: `max_guests`, at most
    /// [`MAX_GUESTS_PER_LINK`].
    #[must_use]
    pub fn most_guests(&self) -> u32 {
        self.max_guests
            .map_or(MAX_GUESTS_PER_LINK, |most| most.min(MAX_GUESTS_PER_LINK))
    }
}

/// A link into a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestLink {
    /// The secret part of the link.
    pub code: String,
    pub group_id: GroupId,
    /// The user who made it; guests act with this user's access.
    pub creator_id: Uuid,
    pub options: GuestLinkOptions,
    pub created: DateTime<Utc>,
}

/// A guest let in through a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestPass {
    /// The guest's access token.
    pub token: String,
    /// The link it came through.
    pub code: String,
    pub group_id: GroupId,
    pub creator_id: Uuid,
    /// The name the guest gave.
    pub name: String,
    /// The guest's own device id (its session).
    pub device_id: String,
    /// Copied from the link's options.
    pub control: bool,
    /// The guest's session, once it joined the group.
    pub session_id: Option<SessionId>,
    pub issued: DateTime<Utc>,
}

/// Why a guest was not let in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestRefusal {
    /// No such link, or it ended.
    NoLink,
    /// The link has its most guests.
    Full,
}

/// A new guest at a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewGuest {
    pub code: String,
    pub token: String,
    pub name: String,
    pub device_id: String,
}

/// The links and passes.
#[derive(Debug, Default)]
pub struct GuestLinks {
    links: HashMap<String, GuestLink>,
    passes: HashMap<String, GuestPass>,
}

impl GuestLinks {
    pub fn add(&mut self, link: GuestLink) {
        self.links.insert(link.code.clone(), link);
    }

    /// The links into `group_id`, oldest first.
    #[must_use]
    pub fn of_group(&self, group_id: GroupId) -> Vec<&GuestLink> {
        let mut links: Vec<&GuestLink> = self
            .links
            .values()
            .filter(|link| link.group_id == group_id)
            .collect();
        links.sort_by_key(|link| link.created);
        links
    }

    /// The link `code`, while it lasts.
    #[must_use]
    pub fn link(&self, code: &str, now: DateTime<Utc>) -> Option<&GuestLink> {
        self.links
            .get(code)
            .filter(|link| now < link.options.expires)
    }

    /// How many guests hold a pass of link `code`.
    #[must_use]
    pub fn guest_count(&self, code: &str) -> usize {
        self.passes
            .values()
            .filter(|pass| pass.code == code)
            .count()
    }

    /// Lets `guest` in, unless the link ended or is full.
    ///
    /// # Errors
    /// As above.
    pub fn admit(
        &mut self,
        guest: NewGuest,
        now: DateTime<Utc>,
    ) -> Result<GuestPass, GuestRefusal> {
        let link = self.link(&guest.code, now).ok_or(GuestRefusal::NoLink)?;
        let most = link.options.most_guests();
        let count = u32::try_from(self.guest_count(&guest.code)).unwrap_or(u32::MAX);
        if count >= most {
            return Err(GuestRefusal::Full);
        }
        let pass = GuestPass {
            token: guest.token,
            code: guest.code,
            group_id: link.group_id,
            creator_id: link.creator_id,
            name: guest.name,
            device_id: guest.device_id,
            control: link.options.control,
            session_id: None,
            issued: now,
        };
        self.passes.insert(pass.token.clone(), pass.clone());
        Ok(pass)
    }

    /// The pass of `token`, while its link lasts.
    #[must_use]
    pub fn pass(&self, token: &str, now: DateTime<Utc>) -> Option<&GuestPass> {
        let pass = self.passes.get(token)?;
        self.link(&pass.code, now)?;
        Some(pass)
    }

    /// The guest of `token` joined as `session_id`.
    pub fn bind(&mut self, token: &str, session_id: SessionId) {
        if let Some(pass) = self.passes.get_mut(token) {
            pass.session_id = Some(session_id);
        }
    }

    /// Removes link `code` and its passes; the sessions of its guests
    /// that joined.
    pub fn remove_link(&mut self, code: &str) -> Vec<SessionId> {
        self.links.remove(code);
        let mut sessions = Vec::new();
        self.passes.retain(|_, pass| {
            if pass.code != code {
                return true;
            }
            sessions.extend(pass.session_id.take());
            false
        });
        sessions
    }

    /// The session left its group: its pass ends.
    pub fn session_left(&mut self, session_id: &SessionId) {
        self.passes
            .retain(|_, pass| pass.session_id.as_ref() != Some(session_id));
    }

    /// The group ended: so do its links and passes.
    pub fn group_ended(&mut self, group_id: GroupId) {
        self.links.retain(|_, link| link.group_id != group_id);
        self.passes.retain(|_, pass| pass.group_id != group_id);
    }

    /// Ends expired links and passes never used; the sessions of the
    /// guests that joined through them.
    pub fn expire(&mut self, now: DateTime<Utc>) -> Vec<SessionId> {
        let mut ended = Vec::new();
        for link in self.links.values() {
            if now >= link.options.expires {
                ended.push(link.code.clone());
            }
        }
        let mut sessions = Vec::new();
        for code in ended {
            sessions.extend(self.remove_link(&code));
        }
        self.passes
            .retain(|_, pass| pass.session_id.is_some() || now - pass.issued < JOIN_WINDOW);
        sessions
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(code: &str, max_guests: Option<u32>, now: DateTime<Utc>) -> GuestLink {
        GuestLink {
            code: code.to_owned(),
            group_id: GroupId::from_uuid(Uuid::from_u128(1)),
            creator_id: Uuid::from_u128(2),
            options: GuestLinkOptions {
                control: false,
                max_guests,
                expires: now + TimeDelta::hours(1),
            },
            created: now,
        }
    }

    fn guest(code: &str, token: &str) -> NewGuest {
        NewGuest {
            code: code.to_owned(),
            token: token.to_owned(),
            name: "Ann".to_owned(),
            device_id: format!("guest-{token}"),
        }
    }

    #[test]
    fn a_full_link_refuses_until_a_guest_leaves() {
        let now = Utc::now();
        let mut links = GuestLinks::default();
        links.add(link("c", Some(1), now));
        let pass = links.admit(guest("c", "t1"), now).unwrap();
        assert!(!pass.control, "the link's choice");
        assert_eq!(links.admit(guest("c", "t2"), now), Err(GuestRefusal::Full));
        links.bind("t1", SessionId::new("s1"));
        links.session_left(&SessionId::new("s1"));
        assert!(links.pass("t1", now).is_none(), "left");
        assert!(
            links.admit(guest("c", "t2"), now).is_ok(),
            "a place is free"
        );
    }

    #[test]
    fn a_link_without_a_limit_still_has_a_ceiling() {
        let now = Utc::now();
        let mut links = GuestLinks::default();
        links.add(link("c", None, now));
        for number in 0..MAX_GUESTS_PER_LINK {
            assert!(links.admit(guest("c", &format!("t{number}")), now).is_ok());
        }
        assert_eq!(
            links.admit(guest("c", "one-more"), now),
            Err(GuestRefusal::Full)
        );
    }

    #[test]
    fn a_link_lets_in_its_number_up_to_the_ceiling() {
        let now = Utc::now();
        assert_eq!(
            link("c", None, now).options.most_guests(),
            MAX_GUESTS_PER_LINK
        );
        assert_eq!(link("c", Some(3), now).options.most_guests(), 3);
        assert_eq!(
            link("c", Some(MAX_GUESTS_PER_LINK + 1), now)
                .options
                .most_guests(),
            MAX_GUESTS_PER_LINK
        );
    }

    #[test]
    fn passes_end_with_their_link() {
        let now = Utc::now();
        let mut links = GuestLinks::default();
        links.add(link("c", None, now));
        links.admit(guest("c", "t1"), now).unwrap();
        links.bind("t1", SessionId::new("s1"));
        let later = now + TimeDelta::hours(2);
        assert!(links.pass("t1", later).is_none(), "expired");
        assert_eq!(
            links.admit(guest("c", "t2"), later),
            Err(GuestRefusal::NoLink)
        );
        assert_eq!(links.expire(later), vec![SessionId::new("s1")]);
        assert!(
            links.of_group(link("c", None, now).group_id).is_empty(),
            "the link is gone"
        );
    }

    #[test]
    fn unused_passes_lapse() {
        let now = Utc::now();
        let mut links = GuestLinks::default();
        links.add(link("c", None, now));
        links.admit(guest("c", "t1"), now).unwrap();
        links.admit(guest("c", "t2"), now).unwrap();
        links.bind("t2", SessionId::new("s2"));
        assert!(links.expire(now + JOIN_WINDOW).is_empty(), "no one put out");
        assert!(links.pass("t1", now).is_none(), "never joined");
        assert!(links.pass("t2", now).is_some(), "joined");
    }

    #[test]
    fn revoking_names_the_joined_guests() {
        let now = Utc::now();
        let mut links = GuestLinks::default();
        links.add(link("c", None, now));
        links.add(link("d", None, now));
        links.admit(guest("c", "t1"), now).unwrap();
        links.admit(guest("d", "t2"), now).unwrap();
        links.bind("t1", SessionId::new("s1"));
        assert_eq!(links.remove_link("c"), vec![SessionId::new("s1")]);
        assert!(links.pass("t2", now).is_some(), "another link");
        assert_eq!(links.guest_count("c"), 0);
    }
}
