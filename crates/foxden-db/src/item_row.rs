//! `ItemRow`: one row of `queries/item_get.sql` and its mapping to `Item`.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::AudioData;
use foxden_core::BoxSetData;
use foxden_core::EpisodeData;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemDates;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ItemLinks;
use foxden_core::ItemNames;
use foxden_core::ItemRatings;
use foxden_core::ItemValues;
use foxden_core::MetadataField;
use foxden_core::MetadataSettings;
use foxden_core::ProviderIds;
use foxden_core::SeriesData;
use serde_json::Value;
use uuid::Uuid;

use crate::Error;

/// An `items` row with its side-table columns (`queries/item_get.sql`).
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the query's columns, including the side-table presence flags"
)]
pub(crate) struct ItemRow {
    pub id: Uuid,
    pub kind: String,
    pub parent_id: Option<Uuid>,
    pub top_parent_id: Option<Uuid>,
    pub owner_id: Option<Uuid>,
    pub extra_type: Option<String>,
    pub series_id: Option<Uuid>,
    pub season_id: Option<Uuid>,
    pub is_folder: bool,
    pub is_virtual: bool,
    pub is_locked: bool,
    pub media_type: Option<String>,
    pub name: String,
    pub original_title: Option<String>,
    pub sort_name: String,
    pub forced_sort_name: Option<String>,
    pub path: Option<String>,
    pub presentation_unique_key: Option<String>,
    pub series_presentation_unique_key: Option<String>,
    pub user_data_key: String,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    pub aspect_ratio: Option<String>,
    pub official_rating: Option<String>,
    pub custom_rating: Option<String>,
    pub community_rating: Option<f32>,
    pub critic_rating: Option<f32>,
    pub inherited_parental_rating_value: Option<i32>,
    pub inherited_parental_rating_sub_value: Option<i32>,
    pub unrated_type: Option<String>,
    pub premiere_date: Option<DateTime<Utc>>,
    pub production_year: Option<i32>,
    pub start_date: Option<DateTime<Utc>>,
    pub end_date: Option<DateTime<Utc>>,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    pub run_time_ticks: Option<i64>,
    pub preferred_metadata_language: Option<String>,
    pub preferred_metadata_country_code: Option<String>,
    pub production_locations: Vec<String>,
    pub locked_fields: Vec<String>,
    pub date_created: DateTime<Utc>,
    pub date_modified: DateTime<Utc>,
    pub date_last_refreshed: Option<DateTime<Utc>>,
    pub date_last_saved: Option<DateTime<Utc>>,
    pub date_last_media_added: Option<DateTime<Utc>>,
    pub data: Option<Value>,
    pub has_episode: bool,
    pub index_number_end: Option<i32>,
    pub airs_before_season: Option<i32>,
    pub airs_after_season: Option<i32>,
    pub airs_before_episode: Option<i32>,
    pub has_series: bool,
    pub series_status: Option<String>,
    pub air_days: Option<Vec<String>>,
    pub air_time: Option<String>,
    pub display_order: Option<String>,
    pub has_box_set: bool,
    pub box_set_display_order: Option<String>,
    pub has_audio: bool,
    pub album: Option<String>,
    pub lufs: Option<f32>,
    pub normalization_gain: Option<f32>,
    pub has_lyrics: bool,
    pub has_file: bool,
    pub size: Option<i64>,
    pub file_modified: Option<DateTime<Utc>>,
    pub container: Option<String>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub total_bitrate: Option<i32>,
    pub has_subtitles: Option<bool>,
    pub transport_timestamp: Option<String>,
    pub peak_bitrate: Option<i32>,
    pub sidecar_files: Option<Vec<String>>,
    pub hidden_sidecars: Option<Vec<String>>,
}

impl TryFrom<ItemRow> for Item {
    type Error = Error;

    #[allow(
        clippy::too_many_lines,
        reason = "maps a 64-column row field by field; splitting it hides the mapping"
    )]
    fn try_from(row: ItemRow) -> Result<Self, Self::Error> {
        let mut locked_fields = Vec::with_capacity(row.locked_fields.len());
        for field in &row.locked_fields {
            locked_fields.push(field.parse::<MetadataField>()?);
        }
        Ok(Item {
            id: ItemId::from_uuid(row.id),
            kind: row.kind.parse::<ItemKind>()?,
            links: ItemLinks {
                parent_id: row.parent_id.map(ItemId::from_uuid),
                top_parent_id: row.top_parent_id.map(ItemId::from_uuid),
                owner_id: row.owner_id.map(ItemId::from_uuid),
                series_id: row.series_id.map(ItemId::from_uuid),
                season_id: row.season_id.map(ItemId::from_uuid),
            },
            names: ItemNames {
                name: row.name,
                original_title: row.original_title,
                sort_name: row.sort_name,
                forced_sort_name: row.forced_sort_name,
            },
            is_folder: row.is_folder,
            is_virtual: row.is_virtual,
            is_locked: row.is_locked,
            media_type: row.media_type.as_deref().map(str::parse).transpose()?,
            extra_type: row.extra_type.as_deref().map(str::parse).transpose()?,
            path: row.path,
            presentation_unique_key: row.presentation_unique_key,
            series_presentation_unique_key: row.series_presentation_unique_key,
            user_data_key: row.user_data_key,
            overview: row.overview,
            tagline: row.tagline,
            aspect_ratio: row.aspect_ratio,
            ratings: ItemRatings {
                official_rating: row.official_rating,
                custom_rating: row.custom_rating,
                community_rating: row.community_rating,
                critic_rating: row.critic_rating,
                inherited_parental_rating_value: row.inherited_parental_rating_value,
                inherited_parental_rating_sub_value: row.inherited_parental_rating_sub_value,
                unrated_type: row.unrated_type,
            },
            index_number: row.index_number,
            parent_index_number: row.parent_index_number,
            run_time_ticks: row.run_time_ticks,
            dates: ItemDates {
                premiere_date: row.premiere_date,
                production_year: row.production_year,
                start_date: row.start_date,
                end_date: row.end_date,
                date_created: row.date_created,
                date_modified: row.date_modified,
                date_last_refreshed: row.date_last_refreshed,
                date_last_saved: row.date_last_saved,
                date_last_media_added: row.date_last_media_added,
            },
            production_locations: row.production_locations,
            metadata: MetadataSettings {
                preferred_language: row.preferred_metadata_language,
                preferred_country_code: row.preferred_metadata_country_code,
                locked_fields,
            },
            data: row.data,
            episode: row.has_episode.then_some(EpisodeData {
                index_number_end: row.index_number_end,
                airs_before_season: row.airs_before_season,
                airs_after_season: row.airs_after_season,
                airs_before_episode: row.airs_before_episode,
            }),
            series: if row.has_series {
                Some(SeriesData {
                    status: row.series_status.as_deref().map(str::parse).transpose()?,
                    air_days: row.air_days.unwrap_or_default(),
                    air_time: row.air_time,
                    display_order: row.display_order,
                })
            } else {
                None
            },
            box_set: row.has_box_set.then_some(BoxSetData {
                display_order: row.box_set_display_order,
            }),
            audio: row.has_audio.then_some(AudioData {
                album: row.album,
                normalization_gain: row.normalization_gain,
                has_lyrics: row.has_lyrics,
            }),
            lufs: row.lufs,
            file: row.has_file.then_some(FileData {
                size: row.size,
                file_modified: row.file_modified,
                container: row.container,
                width: row.width,
                height: row.height,
                total_bitrate: row.total_bitrate,
                peak_bitrate: row.peak_bitrate,
                has_subtitles: row.has_subtitles.unwrap_or_default(),
                sidecar_files: row.sidecar_files.unwrap_or_default(),
                hidden_sidecars: row.hidden_sidecars.unwrap_or_default(),
                // The column's check only admits `TransportStreamTimestamp` names.
                timestamp: row
                    .transport_timestamp
                    .and_then(|timestamp| timestamp.parse().ok()),
            }),
            // Filled by `item_lists::load_item_lists`.
            provider_ids: ProviderIds::default(),
            values: ItemValues::default(),
            people: Vec::new(),
            images: Vec::new(),
            hidden_images: Vec::new(),
        })
    }
}
