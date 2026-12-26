//! `LoudnessRepository`: the `item_loudness` table, the tracks and albums
//! still to measure (Jellyfin's `AudioNormalizationTask`), and
//! `loudness_failures`, the tracks that could not be measured (migration
//! 0049).

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A track to measure: its file and its first audio stream's format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoudnessTrack {
    pub id: ItemId,
    pub path: String,
    pub channels: u32,
    pub sample_rate: u32,
    /// Whether the track needs its own value (none stored, no tag gain);
    /// an album lists its other tracks too.
    pub unmeasured: bool,
    /// The file's write time as the scan saw it, recorded with a failure.
    pub file_modified: Option<DateTime<Utc>>,
}

/// An album to measure, with all its tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoudnessAlbum {
    pub id: ItemId,
    pub tracks: Vec<LoudnessTrack>,
}

/// What a library still needs measured.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unmeasured {
    pub albums: Vec<LoudnessAlbum>,
    /// Tracks outside those albums.
    pub tracks: Vec<LoudnessTrack>,
}

/// A track row as read.
struct TrackRow {
    id: Uuid,
    album_id: Option<Uuid>,
    path: String,
    channels: i32,
    sample_rate: i32,
    unmeasured: bool,
    file_modified: Option<DateTime<Utc>>,
}

impl TrackRow {
    fn into_track(self) -> Option<LoudnessTrack> {
        Some(LoudnessTrack {
            id: ItemId::from_uuid(self.id),
            path: self.path,
            channels: u32::try_from(self.channels)
                .ok()
                .filter(|count| *count > 0)?,
            sample_rate: u32::try_from(self.sample_rate)
                .ok()
                .filter(|rate| *rate > 0)?,
            unmeasured: self.unmeasured,
            file_modified: self.file_modified,
        })
    }
}

/// Reads and writes measured loudness.
#[derive(Debug, Clone, Copy)]
pub struct LoudnessRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> LoudnessRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// What `library` still needs measured: albums of more than one track
    /// without a value (each with all its tracks), then the tracks
    /// without a value or a tag gain outside those albums. Tracks with
    /// no file path or no audio stream format are left out, as are
    /// albums with fewer than two left. A track that failed in the last
    /// 30 days with its file as it is (`record_failure`) is left out, and
    /// so is its album (which would fail again); the album's other
    /// tracks are then listed on their own if they need a value.
    ///
    /// # Errors
    /// The query fails.
    pub async fn unmeasured(&self, library: ItemId) -> Result<Unmeasured, Error> {
        let rows = sqlx::query_as!(
            TrackRow,
            r#"WITH failed AS (
                   SELECT x.item_id FROM loudness_failures x
                   JOIN items ft ON ft.id = x.item_id AND ft.path = x.path
                   LEFT JOIN item_files ff ON ff.item_id = x.item_id
                   WHERE ft.top_parent_id = $1
                     AND x.file_modified IS NOT DISTINCT FROM ff.file_modified
                     AND x.failed_at > now() - interval '30 days'
               ),
               albums AS (
                   SELECT album.id FROM items album
                   WHERE album.top_parent_id = $1 AND album.kind = 'MusicAlbum'
                     AND NOT EXISTS (SELECT 1 FROM item_loudness l WHERE l.item_id = album.id)
                     AND (SELECT count(*) FROM items t
                          WHERE t.parent_id = album.id AND t.kind = 'Audio') > 1
                     AND NOT EXISTS (SELECT 1 FROM items t JOIN failed ON failed.item_id = t.id
                                     WHERE t.parent_id = album.id AND t.kind = 'Audio')
               )
               SELECT t.id, albums.id AS "album_id?", t.path AS "path!",
                      s.channels AS "channels!", s.sample_rate AS "sample_rate!",
                      (NOT EXISTS (SELECT 1 FROM item_loudness l WHERE l.item_id = t.id)
                       AND a.normalization_gain IS NULL) AS "unmeasured!",
                      f.file_modified AS "file_modified?"
               FROM items t
               LEFT JOIN albums ON albums.id = t.parent_id
               LEFT JOIN audio_items a ON a.item_id = t.id
               LEFT JOIN item_files f ON f.item_id = t.id
               JOIN LATERAL (
                   SELECT channels, sample_rate FROM media_streams m
                   WHERE m.item_id = t.id AND m.stream_type = 'Audio' AND NOT m.is_external
                   ORDER BY m.stream_index LIMIT 1
               ) s ON true
               WHERE t.top_parent_id = $1 AND t.kind = 'Audio' AND t.path IS NOT NULL
                 AND s.channels IS NOT NULL AND s.sample_rate IS NOT NULL
                 AND (albums.id IS NOT NULL
                      OR (NOT EXISTS (SELECT 1 FROM item_loudness l WHERE l.item_id = t.id)
                          AND a.normalization_gain IS NULL
                          AND NOT EXISTS (SELECT 1 FROM failed WHERE failed.item_id = t.id)))
               ORDER BY albums.id NULLS LAST, t.parent_id, t.path"#,
            library.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        let mut albums: Vec<LoudnessAlbum> = Vec::new();
        let mut tracks = Vec::new();
        for row in rows {
            let album = row.album_id.map(ItemId::from_uuid);
            let Some(track) = row.into_track() else {
                continue;
            };
            let Some(album) = album else {
                tracks.push(track);
                continue;
            };
            match albums.last_mut() {
                Some(last) if last.id == album => last.tracks.push(track),
                _ => albums.push(LoudnessAlbum {
                    id: album,
                    tracks: vec![track],
                }),
            }
        }
        let (albums, too_small): (Vec<_>, Vec<_>) =
            albums.into_iter().partition(|album| album.tracks.len() > 1);
        for album in too_small {
            tracks.extend(album.tracks.into_iter().filter(|track| track.unmeasured));
        }
        Ok(Unmeasured { albums, tracks })
    }

    /// Stores `lufs` as `item`'s measured loudness (nothing when the item
    /// is gone), forgetting a failure recorded for it.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set(&self, item: ItemId, lufs: f32) -> Result<(), Error> {
        sqlx::query!(
            "WITH cleared AS (DELETE FROM loudness_failures WHERE item_id = $1)
             INSERT INTO item_loudness (item_id, lufs)
             SELECT id, $2 FROM items WHERE id = $1
             ON CONFLICT (item_id) DO UPDATE SET lufs = EXCLUDED.lufs",
            item.as_uuid(),
            lufs,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Records that `track` could not be measured, with its file as the
    /// scan saw it: `unmeasured` leaves it, and its album, out until the
    /// file changes or 30 days have passed (nothing when the item is gone).
    ///
    /// # Errors
    /// The query fails.
    pub async fn record_failure(&self, track: &LoudnessTrack) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO loudness_failures (item_id, path, file_modified)
             SELECT id, $2::text, $3::timestamptz FROM items WHERE id = $1
             ON CONFLICT (item_id) DO UPDATE SET
                 path = EXCLUDED.path, file_modified = EXCLUDED.file_modified,
                 failed_at = now()",
            track.id.as_uuid(),
            track.path.as_str(),
            track.file_modified,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }
}
