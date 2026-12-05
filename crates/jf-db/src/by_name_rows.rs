//! What by-name items (genres, music genres, studios, people, artists)
//! should exist, and which do: the names library items use, and the
//! stored by-name items.

use jf_core::ItemId;
use jf_core::ItemKind;

use crate::Error;
use crate::ItemRepository;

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
    pub people: Vec<String>,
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
    /// no item links to any more are left out).
    ///
    /// # Errors
    /// A query fails.
    pub async fn by_name_names(&self) -> Result<ByNameNames, Error> {
        let genres = sqlx::query!(
            r#"SELECT DISTINCT v.value, i.kind IN ('Audio', 'MusicVideo', 'MusicAlbum', 'MusicArtist') AS "music!"
               FROM item_values v
               JOIN item_value_links l ON l.value_id = v.id
               JOIN items i ON i.id = l.item_id
               WHERE v.kind = 'Genre'
               ORDER BY v.value"#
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
        names.people = sqlx::query_scalar!(
            "SELECT DISTINCT p.name FROM people p
             WHERE EXISTS (SELECT 1 FROM item_people ip WHERE ip.person_id = p.id)
             ORDER BY p.name"
        )
        .fetch_all(self.pool)
        .await?;
        Ok(names)
    }

    async fn linked_values(&self, kinds: &[&str]) -> Result<Vec<String>, Error> {
        let kinds: Vec<String> = kinds.iter().map(|kind| (*kind).to_owned()).collect();
        Ok(sqlx::query_scalar!(
            "SELECT DISTINCT v.value FROM item_values v
             WHERE v.kind = ANY($1)
               AND EXISTS (SELECT 1 FROM item_value_links l WHERE l.value_id = v.id)
             ORDER BY v.value",
            &kinds,
        )
        .fetch_all(self.pool)
        .await?)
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
}
