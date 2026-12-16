//! `ValueFilters`: item queries by linked values (genres, studios, tags,
//! artists, albums) and people.

use foxden_core::ItemId;
use foxden_core::PersonKind;
use sqlx::Postgres;
use sqlx::QueryBuilder;
use uuid::Uuid;

/// Filters on an item's genres, studios, tags, artists, album and people.
/// Names match as clean values (Jellyfin `GetCleanValue`); ids name
/// by-name items (Genre, Studio, MusicArtist, MusicAlbum), matched through
/// their clean names as Jellyfin's `WhereReferencedItem` does. Within a
/// list any entry matches; lists combine with AND.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValueFilters {
    pub genres: Vec<String>,
    pub genre_ids: Vec<ItemId>,
    pub tags: Vec<String>,
    pub studios: Vec<String>,
    pub studio_ids: Vec<ItemId>,
    /// Artist or album artist, by name (Jellyfin looks up the artist
    /// items, matched here by clean value).
    pub artists: Vec<String>,
    /// Artist or album artist.
    pub artist_ids: Vec<ItemId>,
    pub album_artist_ids: Vec<ItemId>,
    /// Artist but not album artist.
    pub contributing_artist_ids: Vec<ItemId>,
    /// Neither artist nor album artist.
    pub exclude_artist_ids: Vec<ItemId>,
    /// Tracks of albums with these names (exact).
    pub albums: Vec<String>,
    /// Tracks of these albums (by album name).
    pub album_ids: Vec<ItemId>,
    pub person_ids: Vec<Uuid>,
    /// A person's exact name.
    pub person: Option<String>,
    /// Limits `person_ids` and `person` to these roles; empty for any.
    /// Jellyfin ignores `personTypes` on `/Items` (ADR 0015).
    pub person_kinds: Vec<PersonKind>,
}

impl ValueFilters {
    /// Appends ` AND ...` conditions on `items i`.
    pub(crate) fn push_conditions(&self, sql: &mut QueryBuilder<Postgres>) {
        for (kind, names) in [
            ("Genre", &self.genres),
            ("Tag", &self.tags),
            ("Studio", &self.studios),
        ] {
            if names.is_empty() {
                continue;
            }
            let clean: Vec<String> = names
                .iter()
                .map(|name| foxden_core::clean_name(name))
                .collect();
            sql.push(" AND EXISTS (SELECT 1 FROM item_value_links l JOIN item_values v ON v.id = l.value_id WHERE l.item_id = i.id AND v.kind = ")
                .push_bind(kind)
                .push(" AND v.clean_value = ANY(")
                .push_bind(clean)
                .push("))");
        }
        if !self.artists.is_empty() {
            let clean: Vec<String> = self
                .artists
                .iter()
                .map(|name| foxden_core::clean_name(name))
                .collect();
            sql.push(" AND EXISTS (SELECT 1 FROM item_value_links l JOIN item_values v ON v.id = l.value_id WHERE l.item_id = i.id AND v.kind IN ('Artist', 'AlbumArtist') AND v.clean_value = ANY(")
                .push_bind(clean)
                .push("))");
        }
        if !self.albums.is_empty() {
            sql.push(" AND EXISTS (SELECT 1 FROM audio_items a WHERE a.item_id = i.id AND a.album = ANY(")
                .push_bind(&self.albums)
                .push("))");
        }
        let referenced: [(&[&str], &[ItemId], bool); 5] = [
            (&["Genre"], &self.genre_ids, true),
            (&["Studio"], &self.studio_ids, true),
            (&["Artist", "AlbumArtist"], &self.artist_ids, true),
            (&["AlbumArtist"], &self.album_artist_ids, true),
            (&["Artist", "AlbumArtist"], &self.exclude_artist_ids, false),
        ];
        for (kinds, ids, wanted) in referenced {
            if !ids.is_empty() {
                sql.push(if wanted { " AND " } else { " AND NOT " });
                push_references(kinds, ids, sql);
            }
        }
        if !self.contributing_artist_ids.is_empty() {
            sql.push(" AND ");
            push_references(&["Artist"], &self.contributing_artist_ids, sql);
            sql.push(" AND NOT ");
            push_references(&["AlbumArtist"], &self.contributing_artist_ids, sql);
        }
        if !self.album_ids.is_empty() {
            sql.push(" AND EXISTS (SELECT 1 FROM audio_items a JOIN items album ON album.name = a.album WHERE a.item_id = i.id AND album.id = ANY(")
                .push_bind(uuids(&self.album_ids))
                .push("))");
        }
        self.push_people(sql);
    }

    fn push_people(&self, sql: &mut QueryBuilder<Postgres>) {
        let person = self
            .person
            .as_deref()
            .filter(|name| !name.trim().is_empty());
        if self.person_ids.is_empty() && person.is_none() {
            return;
        }
        sql.push(" AND EXISTS (SELECT 1 FROM item_people ip JOIN people p ON p.id = ip.person_id WHERE ip.item_id = i.id");
        if !self.person_ids.is_empty() {
            sql.push(" AND ip.person_id = ANY(")
                .push_bind(&self.person_ids)
                .push(")");
        }
        if let Some(name) = person {
            sql.push(" AND p.name = ").push_bind(name);
        }
        if !self.person_kinds.is_empty() {
            let kinds: Vec<&str> = self.person_kinds.iter().map(|kind| kind.as_str()).collect();
            sql.push(" AND ip.kind = ANY(").push_bind(kinds).push(")");
        }
        sql.push(")");
    }
}

/// `EXISTS (...)`: the item has a value of one of `kinds` naming one of the
/// items `ids` (value clean value = item clean name).
fn push_references(kinds: &[&str], ids: &[ItemId], sql: &mut QueryBuilder<Postgres>) {
    sql.push("EXISTS (SELECT 1 FROM item_value_links l JOIN item_values v ON v.id = l.value_id JOIN items r ON r.clean_name = v.clean_value WHERE l.item_id = i.id AND v.kind = ANY(")
        .push_bind(kinds)
        .push(") AND r.id = ANY(")
        .push_bind(uuids(ids))
        .push("))");
}

pub(crate) fn uuids(ids: &[ItemId]) -> Vec<Uuid> {
    ids.iter().map(|id| id.as_uuid()).collect()
}
