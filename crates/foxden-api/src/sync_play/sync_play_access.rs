//! `sync_play_access`: who may use SyncPlay (Jellyfin's
//! `SyncPlayAccessHandler`), the caller's session, and whether users may
//! see a queue's items (`IsVisibleStandalone`).

use std::collections::HashMap;
use std::sync::Arc;

use axum::http::StatusCode;
use foxden_core::ItemId;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::TotalCount;
use foxden_db::UserDetails;
use foxden_sync_play::GuestPass;
use foxden_sync_play::QueuedItem;
use foxden_sync_play::SessionId;
use foxden_sync_play::Ticks;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::IgnoreParentalControl;
use crate::sessions::session_activity;
use crate::sessions::session_registry::SharedSession;
use crate::users::user_checks;

/// A route's SyncPlay requirement, besides `SyncPlayHasAccess` (which
/// every route has).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    /// `SyncPlayCreateGroup`: `CreateAndJoinGroups`.
    Create,
    /// `SyncPlayJoinGroup`: `CreateAndJoinGroups` or `JoinGroups`.
    Join,
    /// `SyncPlayIsInGroup`: one of the user's sessions is in a group.
    Member,
}

/// The caller: its user and session (a guest's user is its link's
/// creator).
#[derive(Debug)]
pub struct SyncPlayCaller {
    pub user: UserDetails,
    pub session: SharedSession,
    pub guest: Option<Arc<GuestPass>>,
}

impl SyncPlayCaller {
    #[must_use]
    pub fn session_id(&self) -> SessionId {
        SessionId::new(self.session.id())
    }

    #[must_use]
    pub fn member(&self) -> foxden_sync_play::NewMember {
        let user_name = match &self.guest {
            Some(pass) => format!("{} (guest)", pass.name),
            None => self.user.username.clone(),
        };
        foxden_sync_play::NewMember {
            session_id: self.session_id(),
            user_id: self.user.id,
            user_name,
        }
    }
}

/// Checks the caller against `need` (403; 404 without a user, as
/// Jellyfin's handler throws `ResourceNotFoundException`) and finds its
/// session.
///
/// # Errors
/// As above, or the database fails.
pub async fn caller(
    state: &AppState,
    authorized: &Authorized<IgnoreParentalControl>,
    origin: &ClientOrigin,
    need: Need,
) -> Result<SyncPlayCaller, ApiError> {
    let info = &authorized.auth.info;
    let user_id = info.user_id.unwrap_or_default();
    let Some(user) = user_checks::find_user(state, user_id).await? else {
        return Err(ApiError::Exception(StatusCode::NOT_FOUND));
    };
    let access = user.sync_play_access.as_str();
    let may_join = matches!(access, "CreateAndJoinGroups" | "JoinGroups");
    let in_group = state
        .sync_play
        .read(|groups| groups.is_user_active(user.id));
    let allowed = (may_join || in_group)
        && match need {
            Need::Create => access == "CreateAndJoinGroups",
            Need::Join => may_join,
            Need::Member => in_group,
        };
    if !allowed {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    // Boxed: the session's lookup is a large future, and every SyncPlay
    // route awaits this one.
    let session = Box::pin(session_activity::current_session(
        state,
        info,
        origin.remote_ip,
    ))
    .await?;
    Ok(SyncPlayCaller {
        user,
        session,
        guest: authorized.auth.guest.clone(),
    })
}

/// The items of `ids` with their lengths, when each of `users` may see
/// every one; `None` otherwise (an unknown item counts as unseen).
///
/// # Errors
/// The database fails.
pub async fn queue_items(
    state: &AppState,
    ids: &[ItemId],
    users: &[Uuid],
) -> Result<Option<Vec<QueuedItem>>, ApiError> {
    let mut run_times: HashMap<ItemId, Option<Ticks>> = HashMap::new();
    for user_id in users {
        let Some(user) = user_checks::find_user(state, *user_id).await? else {
            continue;
        };
        let seen = visible(state, &user, ids).await?;
        if ids.iter().any(|id| !seen.contains_key(id)) {
            return Ok(None);
        }
        run_times.extend(seen);
    }
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        items.push(QueuedItem {
            item_id: *id,
            run_time: run_times.get(id).copied().flatten(),
        });
    }
    Ok(Some(items))
}

/// Whether `user` may see every item of `ids`.
///
/// # Errors
/// The database fails.
pub async fn can_see(
    state: &AppState,
    user: &UserDetails,
    ids: &[ItemId],
) -> Result<bool, ApiError> {
    if ids.is_empty() {
        return Ok(true);
    }
    let seen = visible(state, user, ids).await?;
    Ok(ids.iter().all(|id| seen.contains_key(id)))
}

/// The items of `ids` the user sees, with their lengths.
async fn visible(
    state: &AppState,
    user: &UserDetails,
    ids: &[ItemId],
) -> Result<HashMap<ItemId, Option<Ticks>>, ApiError> {
    let mut unique = ids.to_vec();
    unique.sort_unstable();
    unique.dedup();
    let query = ItemQuery {
        ids: unique,
        restrictions: Some(ContentRestrictions::for_user(user)),
        total_count: TotalCount::Skip,
        ..ItemQuery::default()
    };
    let mut seen = HashMap::new();
    for item in state.database.items().query(&query).await?.items {
        seen.insert(item.id, item.run_time_ticks.map(Ticks::new));
    }
    Ok(seen)
}
