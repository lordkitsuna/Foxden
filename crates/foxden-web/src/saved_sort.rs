//! `SavedSort`: the sort and order last chosen on a library's tab, kept
//! in a cookie of that library's page (`fd-sort-<tab>`, one per tab), as
//! jellyfin-web keeps them in the browser's local storage: an address
//! without a sort takes it, one with a sort stores it.

use axum::http::HeaderMap;
use axum::http::HeaderValue;

use crate::caller;
use crate::caller::Caller;
use crate::library_query::LibraryParams;
use crate::library_query::LibraryQuery;

/// How long a choice is kept: a year.
const MAX_AGE: u32 = 365 * 24 * 60 * 60;

/// A tab's stored sort and order, as the address names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedSort {
    pub sort: String,
    pub order: String,
}

impl SavedSort {
    /// The choice stored for tab `tab_id`, if any.
    pub fn read(headers: &HeaderMap, tab_id: &str) -> Option<Self> {
        let value = caller::cookie(headers, &cookie_name(tab_id))?;
        let (sort, order) = value.split_once('.')?;
        Some(Self {
            sort: sort.to_owned(),
            order: order.to_owned(),
        })
    }

    /// `params` with the stored sort when the address names none (the
    /// page then checks it as any address's).
    #[must_use]
    pub fn fill(params: LibraryParams, headers: &HeaderMap, tab_id: &str) -> LibraryParams {
        if params.sort.is_some() || params.order.is_some() {
            return params;
        }
        match Self::read(headers, tab_id) {
            Some(saved) => LibraryParams {
                sort: Some(saved.sort),
                order: Some(saved.order),
                ..params
            },
            None => params,
        }
    }

    /// The `Set-Cookie` value storing `query`'s sort for its tab of
    /// library `library_id` (hex digits and dashes, checked by the page).
    pub fn header(caller: &Caller, library_id: &str, query: &LibraryQuery) -> HeaderValue {
        let path = caller.base().web(&format!("library/{library_id}"));
        let mut text = format!(
            "{}={}.{}; Path={path}; Max-Age={MAX_AGE}; SameSite=Lax; HttpOnly",
            cookie_name(query.tab.id),
            query.sort.value,
            query.order.api(),
        );
        if caller.is_https() {
            text.push_str("; Secure");
        }
        HeaderValue::from_str(&text).expect("tab ids, sorts and library ids are header-safe")
    }
}

fn cookie_name(tab_id: &str) -> String {
    format!("fd-sort-{tab_id}")
}

#[cfg(test)]
mod tests {
    use axum::http::header;

    use super::*;

    fn headers(cookie: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(cookie).expect("a header"),
        );
        headers
    }

    #[test]
    fn an_address_without_a_sort_takes_the_stored_one() {
        let stored = headers("other=1; fd-sort-episodes=PremiereDate.Descending");
        let filled = SavedSort::fill(LibraryParams::default(), &stored, "episodes");
        assert_eq!(
            (filled.sort.as_deref(), filled.order.as_deref()),
            (Some("PremiereDate"), Some("Descending"))
        );
        let other_tab = SavedSort::fill(LibraryParams::default(), &stored, "shows");
        assert_eq!(other_tab.sort, None, "each tab its own");
        let named = LibraryParams {
            sort: Some("SortName".to_owned()),
            ..LibraryParams::default()
        };
        let kept = SavedSort::fill(named, &stored, "episodes");
        assert_eq!(
            (kept.sort.as_deref(), kept.order),
            (Some("SortName"), None),
            "the address wins"
        );
    }
}
