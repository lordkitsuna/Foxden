//! `UserItemTarget`: the user and item a `UserLibraryController` action
//! is about, from either URL form: `/Items/{itemId}?userId=...` or the
//! obsolete `/Users/{userId}/Items/{itemId}`.

use axum::extract::FromRequestParts;
use axum::extract::RawPathParams;
use axum::http::request::Parts;
use uuid::Uuid;

use crate::ApiError;
use crate::QueryParams;
use crate::items::items_request;
use crate::users::user_checks;

/// The requested user (route or query) and item (route), as bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserItemTarget {
    /// `userId`; `None` (or the empty GUID) means the caller.
    pub user_id: Option<Uuid>,
    /// `itemId`, for routes that have one.
    pub item_id: Option<Uuid>,
}

impl<S: Send + Sync> FromRequestParts<S> for UserItemTarget {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        let mut route_user = None;
        let mut item_id = None;
        if let Ok(params) = RawPathParams::from_request_parts(parts, state).await {
            for (name, value) in &params {
                match name {
                    "userId" => route_user = Some(user_checks::route_guid("userId", value)?),
                    "itemId" => item_id = Some(user_checks::route_guid("itemId", value)?),
                    _ => {}
                }
            }
        }
        let user_id = match route_user {
            Some(user) => Some(user),
            None => {
                let query = QueryParams::from_query(parts.uri.query().unwrap_or(""));
                items_request::optional_guid(&query, "userId")?
            }
        };
        Ok(Self { user_id, item_id })
    }
}
