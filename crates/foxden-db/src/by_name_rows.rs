//! What by-name items (genres, music genres, studios, people, artists)
//! should exist, and which do: the names library items use, and the
//! stored by-name items.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use sqlx::Postgres;
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::Error;
use crate::ItemRepository;
use crate::name_filters;

/// The names in use, each list sorted and without duplicates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ByNameNames {
    /// Genres of items other than music.
    pub genres: Vec<String>,
    /// Genres of songs, albums, artists and music videos.
    pub music_genres: Vec<String>,
    pub studios: Vec<String>,
    /// Artists and album artists.
    pub artists: Vec<String>,
    pub people: Vec<PersonName>,
}

/// A credited person: the id their name was first stored with, which
/// stays theirs (ids worked out from names change with
/// `EnableNormalizedItemByNameIds`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonName {
    pub id: ItemId,
    pub name: String,
}

/// Which people to list (`InternalPeopleQuery`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeopleQuery {
    /// Credited as one of these (empty: any).
    pub kinds: Vec<String>,
    /// Never credited only as these.
    pub exclude_kinds: Vec<String>,
    /// Credited on this item.
    pub appears_in: Option<ItemId>,
    /// A substring of the name, ignoring case.
    pub name_contains: Option<String>,
    /// Whose `Person` item this user has (or has not) made a favourite.
    pub favorite: Option<(Uuid, bool)>,
    /// At most this many (0: all).
    pub limit: u32,
}

/// A stored item of a by-name kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByNameItem {
    pub id: ItemId,
    pub kind: ItemKind,
    pub name: String,
    pub is_locked: bool,
    /// For artists: no parent, so not a library folder
    /// (`IsAccessedByName`).
    pub by_name: bool,
}

impl ItemRepository<'_> {
    /// The genre, studio, artist and people names items use (values that
    /// no item links to any more are left out), in byte order as SQLite
    /// sorts them, whatever the database's collation: where names differ
    /// only in case, the first one names the by-name item.
    ///
    /// # Errors
    /// A query fails.
    pub async fn by_name_names(&self) -> Result<ByNameNames, Error> {
        let genres = sqlx::query!(
            r#"SELECT DISTINCT v.value COLLATE "C" AS "value!", i.kind IN ('Audio', 'MusicVideo', 'MusicAlbum', 'MusicArtist') AS "music!"
               FROM item_values v
               JOIN item_value_links l ON l.value_id = v.id
               JOIN items i ON i.id = l.item_id
               WHERE v.kind = 'Genre'
               ORDER BY 1"#
        )
        .fetch_all(self.pool)
        .await?;
        let mut names = ByNameNames::default();
        for row in genres {
            if row.music {
                names.music_genres.push(row.value);
            } else {
                names.genres.push(row.value);
            }
        }
        names.studios = self.linked_values(&["Studio"]).await?;
        names.artists = self.linked_values(&["Artist", "AlbumArtist"]).await?;
        let people = sqlx::query!(
            r#"SELECT p.id, p.name COLLATE "C" AS "name!" FROM people p
             WHERE EXISTS (SELECT 1 FROM item_people ip WHERE ip.person_id = p.id)
             ORDER BY 2"#
        )
        .fetch_all(self.pool)
        .await?;
        for row in people {
            names.people.push(PersonName {
                id: ItemId::from_uuid(row.id),
                name: row.name,
            });
        }
        Ok(names)
    }

    async fn linked_values(&self, kinds: &[&str]) -> Result<Vec<String>, Error> {
        let kinds: Vec<String> = kinds.iter().map(|kind| (*kind).to_owned()).collect();
        Ok(sqlx::query_scalar!(
            r#"SELECT DISTINCT v.value COLLATE "C" AS "value!" FROM item_values v
             WHERE v.kind = ANY($1)
               AND EXISTS (SELECT 1 FROM item_value_links l WHERE l.value_id = v.id)
             ORDER BY 1"#,
            &kinds,
        )
        .fetch_all(self.pool)
        .await?)
    }

    /// The stored id of the person named `name`, if credited ever.
    ///
    /// # Errors
    /// The query fails.
    pub async fn person_id(&self, name: &str) -> Result<Option<ItemId>, Error> {
        let id = sqlx::query_scalar!("SELECT id FROM people WHERE name = $1", name)
            .fetch_optional(self.pool)
            .await?;
        Ok(id.map(ItemId::from_uuid))
    }

    /// The people matching `query`, by name.
    ///
    /// # Errors
    /// The query fails.
    pub async fn people_names(&self, query: &PeopleQuery) -> Result<Vec<PersonName>, Error> {
        use sqlx::Row;

        // Only the conditions asked for: a catch-all `$n IS NULL OR ...`
        // keeps a generic plan off the indexes (the search box runs this
        // on every keystroke).
        let mut sql = QueryBuilder::<Postgres>::new(
            "SELECT p.id, p.name FROM people p WHERE EXISTS (\
             SELECT 1 FROM item_people ip WHERE ip.person_id = p.id",
        );
        if !query.kinds.is_empty() {
            sql.push(" AND ip.kind = ANY(")
                .push_bind(&query.kinds)
                .push(")");
        }
        if !query.exclude_kinds.is_empty() {
            sql.push(" AND NOT (ip.kind = ANY(")
                .push_bind(&query.exclude_kinds)
                .push("))");
        }
        if let Some(item) = query.appears_in {
            sql.push(" AND ip.item_id = ").push_bind(item.as_uuid());
        }
        sql.push(")");
        if let Some(term) = &query.name_contains {
            // Jellyfin's `Name.ToUpper().Contains(term.ToUpper())`, as
            // `people_name_upper_trgm` serves it.
            // upper() in SQL for both sides: the same case mapping.
            let pattern = format!("%{}%", name_filters::escape_like(term));
            sql.push(" AND upper(p.name) LIKE upper(")
                .push_bind(pattern)
                .push(")");
        }
        if let Some((user, favorite)) = query.favorite {
            sql.push(
                " AND EXISTS (SELECT 1 FROM items pi \
                 JOIN user_data ud ON ud.data_key = pi.user_data_key AND ud.user_id = ",
            )
            .push_bind(user)
            .push(" WHERE pi.kind = 'Person' AND pi.name = p.name AND ud.is_favorite = ")
            .push_bind(favorite)
            .push(")");
        }
        sql.push(" ORDER BY p.name");
        if query.limit > 0 {
            sql.push(" LIMIT ").push_bind(i64::from(query.limit));
        }
        let rows = sql.build().fetch_all(self.pool).await?;
        let mut names = Vec::with_capacity(rows.len());
        for row in rows {
            names.push(PersonName {
                id: ItemId::from_uuid(row.try_get("id")?),
                name: row.try_get("name")?,
            });
        }
        Ok(names)
    }

    /// Every stored genre, music genre, studio, person and artist.
    ///
    /// # Errors
    /// A query fails or a stored kind is unknown.
    pub async fn by_name_items(&self) -> Result<Vec<ByNameItem>, Error> {
        let rows = sqlx::query!(
            "SELECT id, kind, name, is_locked, parent_id IS NULL AS \"by_name!\" FROM items
             WHERE kind IN ('Genre', 'MusicGenre', 'Studio', 'Person', 'MusicArtist')"
        )
        .fetch_all(self.pool)
        .await?;
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            items.push(ByNameItem {
                id: ItemId::from_uuid(row.id),
                kind: row.kind.parse()?,
                name: row.name,
                is_locked: row.is_locked,
                by_name: row.by_name,
            });
        }
        Ok(items)
    }

    /// `UpdatePeople`: every person item without a primary image takes
    /// the first photo URL its credits give (an NFO image fetched on first
    /// request), dated `now`. Returns how many were set.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set_missing_person_photos(&self, now: DateTime<Utc>) -> Result<u64, Error> {
        let result = sqlx::query!(
            "INSERT INTO item_images (item_id, image_type, image_index, path, date_modified, source)
             SELECT DISTINCT ON (ip.person_id) ip.person_id, 'Primary', 0, btrim(ip.image_url), $1, 'Nfo'
             FROM item_people ip
             JOIN items i ON i.id = ip.person_id AND i.kind = 'Person'
             WHERE btrim(coalesce(ip.image_url, '')) <> ''
               AND NOT EXISTS (SELECT 1 FROM item_images im
                   WHERE im.item_id = ip.person_id AND im.image_type = 'Primary')
             ORDER BY ip.person_id, ip.item_id, ip.list_order
             ON CONFLICT DO NOTHING",
            now,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected())
    }
}
