//! `UserDataRows`: Jellyfin's `UserData` (played state, positions,
//! favourites, ratings) as rows of `user_data`, which is keyed by user
//! and data key here. Jellyfin writes one row per key of an item; they
//! collapse onto the one key the item has here. Rows detached onto the
//! placeholder item are reattached when their key is an imported item's,
//! else dropped and counted.

use std::collections::BTreeMap;
use std::collections::HashMap;
use std::collections::HashSet;

use foxden_core::Item;
use foxden_core::ItemId;
use foxden_db::CopyRows;
use foxden_db::CopyValue;
use rusqlite::Row;
use uuid::Uuid;

use crate::import_error::ImportError;
use crate::item_ids::ItemIds;
use crate::jellyfin_source::JellyfinSource;
use crate::jellyfin_source::PLACEHOLDER_ID;
use crate::source_values;

const COLUMNS: &[&str] = &[
    "user_id",
    "data_key",
    "played",
    "play_count",
    "playback_position_ticks",
    "last_played_date",
    "is_favorite",
    "rating",
    "likes",
    "audio_stream_index",
    "subtitle_stream_index",
    "retention_date",
];

/// The user data rows, and what was dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UserDataRows {
    pub rows: CopyRows,
    pub notes: Vec<String>,
}

/// A `UserData` row.
struct SourceUserData {
    item_id: String,
    user_id: String,
    key: String,
    played: bool,
    play_count: i64,
    position: i64,
    last_played: Option<String>,
    is_favorite: bool,
    rating: Option<f64>,
    likes: Option<bool>,
    audio_stream_index: Option<i64>,
    subtitle_stream_index: Option<i64>,
    retention_date: Option<String>,
}

impl SourceUserData {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            item_id: row.get("ItemId")?,
            user_id: row.get("UserId")?,
            key: row.get("CustomDataKey")?,
            played: row.get("Played")?,
            play_count: row.get("PlayCount")?,
            position: row.get("PlaybackPositionTicks")?,
            last_played: row.get("LastPlayedDate")?,
            is_favorite: row.get("IsFavorite")?,
            rating: row.get("Rating")?,
            likes: row.get("Likes")?,
            audio_stream_index: row.get("AudioStreamIndex")?,
            subtitle_stream_index: row.get("SubtitleStreamIndex")?,
            retention_date: row.get("RetentionDate")?,
        })
    }
}

/// Whose data under which key.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DataKey {
    user_id: Uuid,
    key: String,
}

/// How well a row stands for its item's data, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    /// Stored under the item's id, the row Jellyfin reads first.
    ItemId,
    /// Stored under another of the item's keys.
    OtherKey,
    /// Detached onto the placeholder item.
    Detached,
}

/// The row kept for a key so far.
struct Choice {
    rank: Rank,
    entry: SourceUserData,
}

impl UserDataRows {
    /// The user data of `items` (`ids` gives their ids from Jellyfin's)
    /// for the installation's users.
    ///
    /// # Errors
    /// A query fails or a value is not as Jellyfin stores it.
    pub(crate) fn read(
        source: &JellyfinSource,
        items: &[Item],
        ids: &ItemIds,
    ) -> Result<Self, ImportError> {
        let users = source_values::user_ids(source.connection())?;
        let keys: HashMap<Uuid, &str> = items
            .iter()
            .map(|item| (item.id.as_uuid(), item.user_data_key.as_str()))
            .collect();
        let known_keys: HashSet<&str> = keys.values().copied().collect();
        let placeholder = source_values::guid(PLACEHOLDER_ID)?;
        let stored = source_values::rows(
            source.connection(),
            "reading user data",
            "SELECT * FROM UserData ORDER BY rowid",
            SourceUserData::read,
        )?;
        let mut chosen: BTreeMap<DataKey, Choice> = BTreeMap::new();
        let mut dropped = 0;
        for entry in stored {
            let item = source_values::guid(&entry.item_id)?;
            let user_id = source_values::guid(&entry.user_id)?;
            let ours = ids.get(ItemId::from_uuid(item));
            let key = match ours.and_then(|ours| keys.get(&ours.as_uuid())) {
                Some(key) => (*key).to_owned(),
                None if item == placeholder && known_keys.contains(entry.key.as_str()) => {
                    entry.key.clone()
                }
                None => {
                    dropped += 1;
                    continue;
                }
            };
            if key.is_empty() || !users.contains(&user_id) {
                dropped += 1;
                continue;
            }
            let data_key = DataKey { user_id, key };
            // As Jellyfin reads it: the row under the item's id, else the
            // first one; detached rows only when the item has none.
            let rank = if item == placeholder {
                Rank::Detached
            } else if entry.key == item.simple().to_string() {
                Rank::ItemId
            } else {
                Rank::OtherKey
            };
            let better = chosen
                .get(&data_key)
                .is_none_or(|existing| rank < existing.rank);
            if better {
                chosen.insert(data_key, Choice { rank, entry });
            }
        }
        let mut rows = CopyRows::new("user_data", COLUMNS);
        for (key, choice) in &chosen {
            push(&mut rows, key, &choice.entry)?;
        }
        let mut notes = Vec::new();
        if dropped > 0 {
            notes.push(format!(
                "{dropped} user data rows belong to no imported item or user and are left out"
            ));
        }
        Ok(Self { rows, notes })
    }
}

fn push(rows: &mut CopyRows, key: &DataKey, entry: &SourceUserData) -> Result<(), ImportError> {
    let last_played = source_values::optional_time(entry.last_played.as_deref())?;
    let retention = source_values::optional_time(entry.retention_date.as_deref())?;
    rows.push(&[
        CopyValue::Uuid(key.user_id),
        CopyValue::Text(&key.key),
        CopyValue::Bool(entry.played),
        CopyValue::Integer(entry.play_count),
        CopyValue::Integer(entry.position),
        CopyValue::timestamp(last_played),
        CopyValue::Bool(entry.is_favorite),
        CopyValue::float(entry.rating),
        entry.likes.map_or(CopyValue::Null, CopyValue::Bool),
        CopyValue::integer(entry.audio_stream_index),
        CopyValue::integer(entry.subtitle_stream_index),
        CopyValue::timestamp(retention),
    ]);
    Ok(())
}
