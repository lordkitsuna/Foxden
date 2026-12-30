//! `ContentRestrictions`: what a user may see, applied to every item query
//! made for them (Jellyfin `InternalItemsQuery.SetUser` and
//! `LibraryManager.AddUserToQuery`).

use foxden_core::ItemId;
use foxden_core::PermissionKind;
use foxden_core::localization::RatingScore;
use sqlx::Postgres;
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::UserDetails;

/// A user's limits on browsable content. The default is a user with
/// access to everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContentRestrictions {
    /// The user they are for: playlists show only when open to everyone,
    /// theirs or shared with them (`Playlist.IsVisible`). `None` leaves
    /// playlists unfiltered.
    pub user_id: Option<Uuid>,
    /// The libraries (CollectionFolder ids) the user may browse; `None`
    /// for all of them.
    pub libraries: Option<Vec<ItemId>>,
    /// For a request made for no user (an API key): the library scope is
    /// not narrowed, as Jellyfin sets no user, but the users' own
    /// libraries stay hidden (P20.9).
    pub without_user: bool,
    /// Items rated above this are hidden; unrated items are not.
    pub max_parental_rating: Option<RatingScore>,
    /// `UnratedItem` names whose unrated items are hidden.
    pub blocked_unrated: Vec<String>,
    /// Clean tag values (`foxden_core::clean_name`): an item with one, or in a
    /// series with one, is hidden.
    pub blocked_tags: Vec<String>,
    /// Clean tag values: when not empty, only items with one, or in a
    /// series with one, are shown.
    pub allowed_tags: Vec<String>,
}

/// How the library restriction applies to a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LibraryScope {
    /// Only items inside the allowed libraries (a query over everything):
    /// Jellyfin keeps items whose `TopParent` is one of the user's views,
    /// which leaves out root folders, the libraries themselves, by-name
    /// items (people, genres) and extras (no parent, so no top parent).
    /// The playlists view is every user's, so the playlists folder and
    /// playlists pass (`PLAYLIST_KINDS`).
    Inside,
    /// `Inside` for library items and playlists (not the playlists
    /// folder), plus by-name items (genres, music genres, studios,
    /// people, years, artists without a library folder): Jellyfin's
    /// `IncludeItemsByName`, used by search.
    InsideOrByName,
    /// Items outside every library (roots, people, genres) pass too: the
    /// query names its parent or its items.
    NotInOthers,
}

/// The playlists folder and playlists: Jellyfin's playlists view is one
/// of every user's views, whatever their libraries; which playlists a
/// user sees is decided by `push_linked_visibility`.
const PLAYLIST_KINDS: &str = "i.kind IN ('Playlist', 'PlaylistsFolder')";

impl ContentRestrictions {
    /// The restrictions of `user`: enabled folders unless all are, the
    /// maximum parental rating, blocked unrated kinds (never `Other`, as
    /// Jellyfin), and blocked and allowed tags compared as clean values.
    #[must_use]
    pub fn for_user(user: &UserDetails) -> Self {
        let libraries = if user.has_permission(PermissionKind::EnableAllFolders) {
            None
        } else {
            let mut ids = Vec::new();
            for value in user.preference("EnabledFolders") {
                if let Ok(id) = Uuid::parse_str(value) {
                    ids.push(ItemId::from_uuid(id));
                }
            }
            Some(ids)
        };
        let max_parental_rating = user.max_parental_rating_score.map(|score| RatingScore {
            score,
            sub_score: user.max_parental_rating_sub_score,
        });
        let blocked_unrated = user
            .preference("BlockUnratedItems")
            .iter()
            .filter(|kind| kind.as_str() != "Other")
            .cloned()
            .collect();
        Self {
            user_id: Some(user.id),
            libraries,
            max_parental_rating,
            blocked_unrated,
            blocked_tags: clean_tags(user.preference("BlockedTags")),
            allowed_tags: clean_tags(user.preference("AllowedTags")),
            without_user: false,
        }
    }

    /// The restrictions of `user`, or `without_user` for none.
    #[must_use]
    pub fn for_viewer(user: Option<&UserDetails>) -> Self {
        user.map_or_else(
            || Self {
                without_user: true,
                ..Self::default()
            },
            Self::for_user,
        )
    }

    /// Appends ` AND ...` conditions for these restrictions on `items i`.
    pub(crate) fn push_conditions(&self, scope: LibraryScope, sql: &mut QueryBuilder<Postgres>) {
        if !self.without_user {
            self.push_library_scope(scope, sql);
        }
        self.push_others_libraries_hidden(sql);
        self.push_linked_visibility(sql);
        self.push_rating_and_tags(sql);
        // A version (ADR 0080: owned, no extra type) has no ratings or tags
        // of its own, so its owner must pass them too. Queries over
        // everything leave owned items out already (`Inside`).
        let owned_listed = self.without_user || scope == LibraryScope::NotInOthers;
        if owned_listed && self.limits_rating_or_tags() {
            // `versioned` names the outer row, as the owner is `i` too.
            sql.push(
                " AND (i.owner_id IS NULL OR i.extra_type IS NOT NULL OR (SELECT EXISTS \
                 (SELECT 1 FROM items i WHERE i.id = versioned.owner_id",
            );
            self.push_rating_and_tags(sql);
            sql.push(") FROM (SELECT i.owner_id) versioned))");
        }
    }

    /// Whether a rating or tag restriction is set.
    fn limits_rating_or_tags(&self) -> bool {
        self.max_parental_rating.is_some()
            || !self.blocked_unrated.is_empty()
            || !self.blocked_tags.is_empty()
            || !self.allowed_tags.is_empty()
    }

    /// ` AND` the item `i` passes the rating, unrated and tag restrictions.
    fn push_rating_and_tags(&self, sql: &mut QueryBuilder<Postgres>) {
        if let Some(max) = self.max_parental_rating {
            push_rating_at_most(max, sql);
        }
        if !self.blocked_unrated.is_empty() {
            sql.push(" AND (i.inherited_parental_rating_value IS NOT NULL OR i.unrated_type IS NULL OR NOT (i.unrated_type = ANY(")
                .push_bind(&self.blocked_unrated)
                .push(")))");
        }
        if !self.blocked_tags.is_empty() {
            // Two anti-joins (an OR on the correlated column would probe
            // the tags once per candidate row).
            for owner in ["i.id", "i.series_id"] {
                sql.push(" AND NOT ");
                push_has_tag(owner, &self.blocked_tags, sql);
            }
        }
        if !self.allowed_tags.is_empty() {
            sql.push(" AND (");
            push_has_tag("i.id", &self.allowed_tags, sql);
            sql.push(" OR ");
            push_has_tag("i.series_id", &self.allowed_tags, sql);
            sql.push(")");
        }
    }

    /// ` AND` the item is in `scope` of the user's libraries.
    fn push_library_scope(&self, scope: LibraryScope, sql: &mut QueryBuilder<Postgres>) {
        let ids: Option<Vec<Uuid>> = self
            .libraries
            .as_ref()
            .map(|libraries| libraries.iter().map(|id| id.as_uuid()).collect());
        match (scope, ids) {
            (LibraryScope::Inside, ids) => {
                // `<>` also drops items without a top parent.
                sql.push(" AND i.owner_id IS NULL AND (");
                sql.push(PLAYLIST_KINDS);
                sql.push(" OR (i.top_parent_id <> i.id");
                if let Some(ids) = ids {
                    sql.push(" AND i.top_parent_id = ANY(");
                    self.push_allowed_ids(ids, sql);
                    sql.push(")");
                }
                sql.push("))");
            }
            (LibraryScope::InsideOrByName, ids) => {
                sql.push(
                    " AND ((i.kind IN ('Genre', 'MusicGenre', 'Studio', 'Person', 'Year') \
                     OR (i.kind = 'MusicArtist' AND i.parent_id IS NULL)) \
                     OR (i.owner_id IS NULL AND i.kind = 'Playlist') \
                     OR (i.owner_id IS NULL AND i.top_parent_id <> i.id",
                );
                if let Some(ids) = ids {
                    sql.push(" AND i.top_parent_id = ANY(");
                    self.push_allowed_ids(ids, sql);
                    sql.push(")");
                }
                sql.push("))");
            }
            (LibraryScope::NotInOthers, Some(ids)) => {
                sql.push(" AND (i.top_parent_id IS NULL OR ");
                sql.push(PLAYLIST_KINDS);
                sql.push(" OR i.top_parent_id = ANY(");
                self.push_allowed_ids(ids, sql);
                sql.push("))");
            }
            (LibraryScope::NotInOthers, None) => {}
        }
    }

    /// The enabled libraries `ids` as an array, with the libraries the
    /// user owns, which they see whatever their folder access.
    fn push_allowed_ids(&self, ids: Vec<Uuid>, sql: &mut QueryBuilder<Postgres>) {
        sql.push_bind(ids);
        if let Some(user) = self.user_id {
            sql.push(" || ARRAY(SELECT id FROM libraries WHERE owner_id = ")
                .push_bind(user)
                .push(")");
        }
    }

    /// Hides the items of libraries another user owns (P20.9), also from
    /// users with access to every folder; without a user (the public
    /// splashscreen, API keys), those of every owned library. Not
    /// `i.owner_id`, an extra's owning item.
    ///
    /// `NOT IN`, not `NOT EXISTS`: PostgreSQL makes the latter an anti
    /// join, and for a query of one library (`top_parent_id` fixed) it
    /// then expects the library to match and nearly every row to go, so
    /// it planned one row and joined user data by scanning it for each
    /// of 12,000 episodes (latest shows: 3.6 s; now 0.13 s). `NOT IN` is
    /// computed once and checked per row with a neutral estimate.
    fn push_others_libraries_hidden(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push(" AND (i.top_parent_id IS NULL OR i.top_parent_id NOT IN (");
        self.push_others_libraries(sql);
        sql.push("))");
    }

    /// `SELECT` the libraries other users own (all owned ones without a
    /// user).
    fn push_others_libraries(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push("SELECT owned.id FROM libraries owned WHERE owned.owner_id IS NOT NULL");
        if let Some(user) = self.user_id {
            sql.push(" AND owned.owner_id <> ").push_bind(user);
        }
    }

    /// ` AND` playlists the user may see (ADR 0016) and collections with
    /// no items in libraries or one in the user's (`BoxSet.IsVisible`;
    /// with every folder, one outside other users' own libraries).
    fn push_linked_visibility(&self, sql: &mut QueryBuilder<Postgres>) {
        if let Some(user) = self.user_id {
            sql.push(
                " AND (i.kind <> 'Playlist' OR EXISTS (SELECT 1 FROM playlist_access pa \
                 WHERE pa.playlist_id = i.id AND (pa.open_access OR pa.owner_user_id = ",
            )
            .push_bind(user)
            .push(
                " OR EXISTS (SELECT 1 FROM playlist_shares ps \
                 WHERE ps.playlist_id = i.id AND ps.user_id = ",
            )
            .push_bind(user)
            .push("))))");
        }
        if let Some(libraries) = &self.libraries {
            let ids: Vec<Uuid> = libraries.iter().map(|id| id.as_uuid()).collect();
            sql.push(
                " AND (i.kind <> 'BoxSet' OR NOT EXISTS (SELECT 1 FROM linked_children lc \
                 JOIN items c ON c.id = lc.child_id \
                 WHERE lc.parent_id = i.id AND c.top_parent_id IS NOT NULL) \
                 OR EXISTS (SELECT 1 FROM linked_children lc JOIN items c ON c.id = lc.child_id \
                 WHERE lc.parent_id = i.id AND c.top_parent_id = ANY(",
            );
            self.push_allowed_ids(ids, sql);
            sql.push(")))");
        } else {
            // Every folder: any library but another user's own (P20.9).
            sql.push(
                " AND (i.kind <> 'BoxSet' OR NOT EXISTS (SELECT 1 FROM linked_children lc \
                 JOIN items c ON c.id = lc.child_id \
                 WHERE lc.parent_id = i.id AND c.top_parent_id IS NOT NULL) \
                 OR EXISTS (SELECT 1 FROM linked_children lc JOIN items c ON c.id = lc.child_id \
                 WHERE lc.parent_id = i.id AND c.top_parent_id IS NOT NULL \
                 AND c.top_parent_id NOT IN (",
            );
            self.push_others_libraries(sql);
            sql.push(")))");
        }
    }
}

/// ` AND` the item's inherited rating is unset or at most `max`.
pub(crate) fn push_rating_at_most(max: RatingScore, sql: &mut QueryBuilder<Postgres>) {
    sql.push(
        " AND (i.inherited_parental_rating_value IS NULL OR i.inherited_parental_rating_value < ",
    )
    .push_bind(max.score)
    .push(" OR (i.inherited_parental_rating_value = ")
    .push_bind(max.score)
    .push(" AND coalesce(i.inherited_parental_rating_sub_value, 0) <= ")
    .push_bind(max.sub_score.unwrap_or(0))
    .push("))");
}

/// ` AND` the item's inherited rating is unset or at least `min`.
pub(crate) fn push_rating_at_least(min: RatingScore, sql: &mut QueryBuilder<Postgres>) {
    sql.push(
        " AND (i.inherited_parental_rating_value IS NULL OR i.inherited_parental_rating_value > ",
    )
    .push_bind(min.score)
    .push(" OR (i.inherited_parental_rating_value = ")
    .push_bind(min.score)
    .push(" AND coalesce(i.inherited_parental_rating_sub_value, 0) >= ")
    .push_bind(min.sub_score.unwrap_or(0))
    .push("))");
}

/// `EXISTS (...)`: the item whose id is in the column `owner` (the
/// item's, or its series') has a tag among `clean_tags`.
fn push_has_tag(owner: &'static str, clean_tags: &[String], sql: &mut QueryBuilder<Postgres>) {
    sql.push(
        "EXISTS (SELECT 1 FROM item_value_links l JOIN item_values v ON v.id = l.value_id \
         WHERE l.item_id = ",
    )
    .push(owner)
    .push(" AND v.kind = 'Tag' AND v.clean_value = ANY(")
    .push_bind(clean_tags.to_vec())
    .push("))");
}

/// Non-blank tags as clean values (Jellyfin `RemoveDiacritics` and
/// `ToLowerInvariant`).
fn clean_tags(tags: &[String]) -> Vec<String> {
    tags.iter()
        .filter(|tag| !tag.trim().is_empty())
        .map(|tag| foxden_core::clean_name(tag))
        .collect()
}
