//! `ChapterPictureRepository`: the videos whose chapter pictures the
//! daily "Extract Chapter Images" task has something to do for, found in
//! the `chapters` rows instead of visiting every video.

use foxden_core::ItemId;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::value_filters;

/// A video the chapter task refreshes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterVideo {
    pub id: ItemId,
    pub path: String,
}

/// Reads which videos need their chapter pictures refreshed.
#[derive(Debug, Clone, Copy)]
pub struct ChapterPictureRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> ChapterPictureRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The video files (as the trickplay task lists them, shortcuts left
    /// out) with chapter work, by id: in the `extracting` libraries, a
    /// chapter before the run time without a picture, or linked to one
    /// not named for the file as it is now (`{DateModified ticks}_{start
    /// ticks}.jpg`, Jellyfin's name, compared ignoring case); elsewhere, a
    /// chapter still linked to a picture (to drop).
    ///
    /// # Errors
    /// The query fails.
    pub async fn videos_to_refresh(
        &self,
        extracting: &[ItemId],
    ) -> Result<Vec<ChapterVideo>, Error> {
        let libraries: Vec<Uuid> = value_filters::uuids(extracting);
        // .NET ticks: 100 ns since 0001-01-01, the Unix epoch at
        // 621355968000000000 (`dotnet_date::ticks`); timestamps keep
        // microseconds, so the product is whole.
        let rows = sqlx::query!(
            r#"SELECT items.id, items.path AS "path!"
               FROM items
               WHERE items.media_type = 'Video' AND NOT items.is_virtual
                 AND NOT items.is_folder AND items.path IS NOT NULL
                 AND lower(items.path) NOT LIKE '%.strm'
                 AND NOT EXISTS (SELECT 1 FROM libraries owned
                                 WHERE owned.id = items.top_parent_id
                                   AND owned.owner_id IS NOT NULL)
                 AND CASE WHEN COALESCE(items.top_parent_id = ANY($1), false) THEN
                     EXISTS (
                         SELECT 1 FROM chapters c
                         CROSS JOIN LATERAL (
                             SELECT format('/%s_%s.jpg',
                                           621355968000000000
                                           + (extract(epoch FROM items.date_modified)
                                              * 10000000)::bigint,
                                           c.start_position_ticks) AS name
                         ) expected
                         WHERE c.item_id = items.id
                           AND c.start_position_ticks < COALESCE(items.run_time_ticks, 0)
                           AND (c.image_path IS NULL OR c.image_path = ''
                                OR right(lower(c.image_path), length(expected.name))
                                   <> expected.name))
                 ELSE
                     EXISTS (SELECT 1 FROM chapters c
                             WHERE c.item_id = items.id AND c.image_path <> '')
                 END
               ORDER BY items.id"#,
            &libraries,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| ChapterVideo {
                id: ItemId::from_uuid(row.id),
                path: row.path,
            })
            .collect())
    }
}
