//! `ItemColumns`: a batch of items as one array per `items` column, for the
//! set-based save statement (`queries/item_save.sql`).

use chrono::DateTime;
use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use serde_json::Value;
use sqlx::Postgres;
use sqlx::Transaction;
use uuid::Uuid;

use crate::Error;

type Time = Option<DateTime<Utc>>;

/// The `items` columns of a batch, one vector per column, in batch order.
#[derive(Debug, Default)]
struct ItemColumns<'a> {
    id: Vec<Uuid>,
    kind: Vec<&'a str>,
    parent_id: Vec<Option<Uuid>>,
    top_parent_id: Vec<Option<Uuid>>,
    owner_id: Vec<Option<Uuid>>,
    extra_type: Vec<Option<&'a str>>,
    series_id: Vec<Option<Uuid>>,
    season_id: Vec<Option<Uuid>>,
    clean_name: Vec<String>,
    is_folder: Vec<bool>,
    is_virtual: Vec<bool>,
    is_locked: Vec<bool>,
    media_type: Vec<Option<&'a str>>,
    name: Vec<&'a str>,
    original_title: Vec<Option<&'a str>>,
    sort_name: Vec<&'a str>,
    forced_sort_name: Vec<Option<&'a str>>,
    path: Vec<Option<&'a str>>,
    presentation_unique_key: Vec<Option<&'a str>>,
    series_presentation_unique_key: Vec<Option<&'a str>>,
    user_data_key: Vec<&'a str>,
    overview: Vec<Option<&'a str>>,
    tagline: Vec<Option<&'a str>>,
    official_rating: Vec<Option<&'a str>>,
    custom_rating: Vec<Option<&'a str>>,
    community_rating: Vec<Option<f32>>,
    critic_rating: Vec<Option<f32>>,
    inherited_rating_value: Vec<Option<i32>>,
    inherited_rating_sub_value: Vec<Option<i32>>,
    unrated_type: Vec<Option<&'a str>>,
    premiere_date: Vec<Time>,
    production_year: Vec<Option<i32>>,
    start_date: Vec<Time>,
    end_date: Vec<Time>,
    index_number: Vec<Option<i32>>,
    parent_index_number: Vec<Option<i32>>,
    run_time_ticks: Vec<Option<i64>>,
    preferred_language: Vec<Option<&'a str>>,
    preferred_country_code: Vec<Option<&'a str>>,
    production_locations: Vec<Value>,
    locked_fields: Vec<Value>,
    date_created: Vec<DateTime<Utc>>,
    date_modified: Vec<DateTime<Utc>>,
    date_last_refreshed: Vec<Time>,
    date_last_saved: Vec<Time>,
    date_last_media_added: Vec<Time>,
    data: Vec<Option<&'a Value>>,
    aspect_ratio: Vec<Option<&'a str>>,
}

impl<'a> ItemColumns<'a> {
    fn from_items(items: &'a [Item]) -> Self {
        let mut columns = Self::default();
        for item in items {
            columns.push(item);
        }
        columns
    }

    fn push(&mut self, item: &'a Item) {
        self.push_identity(item);
        self.push_metadata(item);
    }

    /// Id, kind, links, flags, names, path and keys.
    fn push_identity(&mut self, item: &'a Item) {
        let links = &item.links;
        let names = &item.names;
        self.id.push(item.id.as_uuid());
        self.kind.push(item.kind.as_str());
        self.parent_id.push(links.parent_id.map(ItemId::as_uuid));
        self.top_parent_id
            .push(links.top_parent_id.map(ItemId::as_uuid));
        self.owner_id.push(links.owner_id.map(ItemId::as_uuid));
        self.extra_type
            .push(item.extra_type.map(|extra_type| extra_type.as_str()));
        self.series_id.push(links.series_id.map(ItemId::as_uuid));
        self.season_id.push(links.season_id.map(ItemId::as_uuid));
        self.clean_name.push(foxden_core::clean_name(&names.name));
        self.is_folder.push(item.is_folder);
        self.is_virtual.push(item.is_virtual);
        self.is_locked.push(item.is_locked);
        self.media_type
            .push(item.media_type.map(|media_type| media_type.as_str()));
        self.name.push(&names.name);
        self.original_title.push(names.original_title.as_deref());
        self.sort_name.push(&names.sort_name);
        self.forced_sort_name
            .push(names.forced_sort_name.as_deref());
        self.path.push(item.path.as_deref());
        self.presentation_unique_key
            .push(item.presentation_unique_key.as_deref());
        self.series_presentation_unique_key
            .push(item.series_presentation_unique_key.as_deref());
        self.user_data_key.push(&item.user_data_key);
    }

    /// Texts, ratings, dates, numbers and settings.
    fn push_metadata(&mut self, item: &'a Item) {
        let ratings = &item.ratings;
        let dates = &item.dates;
        let locked: Vec<&str> = item
            .metadata
            .locked_fields
            .iter()
            .map(|field| field.as_str())
            .collect();
        self.overview.push(item.overview.as_deref());
        self.tagline.push(item.tagline.as_deref());
        self.official_rating
            .push(ratings.official_rating.as_deref());
        self.custom_rating.push(ratings.custom_rating.as_deref());
        self.community_rating.push(ratings.community_rating);
        self.critic_rating.push(ratings.critic_rating);
        self.inherited_rating_value
            .push(ratings.inherited_parental_rating_value);
        self.inherited_rating_sub_value
            .push(ratings.inherited_parental_rating_sub_value);
        self.unrated_type.push(ratings.unrated_type.as_deref());
        self.premiere_date.push(dates.premiere_date);
        self.production_year.push(dates.production_year);
        self.start_date.push(dates.start_date);
        self.end_date.push(dates.end_date);
        self.index_number.push(item.index_number);
        self.parent_index_number.push(item.parent_index_number);
        self.run_time_ticks.push(item.run_time_ticks);
        self.preferred_language
            .push(item.metadata.preferred_language.as_deref());
        self.preferred_country_code
            .push(item.metadata.preferred_country_code.as_deref());
        self.production_locations
            .push(Value::from(item.production_locations.clone()));
        self.locked_fields.push(Value::from(locked));
        self.date_created.push(dates.date_created);
        self.date_modified.push(dates.date_modified);
        self.date_last_refreshed.push(dates.date_last_refreshed);
        self.date_last_saved.push(dates.date_last_saved);
        self.date_last_media_added.push(dates.date_last_media_added);
        self.data.push(item.data.as_ref());
        self.aspect_ratio.push(item.aspect_ratio.as_deref());
    }
}

/// Inserts the batch's `items` rows and updates those that differ from the
/// stored ones. Returns how many rows were written.
pub(crate) async fn save_item_rows(
    transaction: &mut Transaction<'_, Postgres>,
    items: &[Item],
) -> Result<u64, Error> {
    let columns = ItemColumns::from_items(items);
    let result = sqlx::query_file!(
        "queries/item_save.sql",
        &columns.id,
        &columns.kind as &[&str],
        &columns.parent_id as &[Option<Uuid>],
        &columns.top_parent_id as &[Option<Uuid>],
        &columns.owner_id as &[Option<Uuid>],
        &columns.extra_type as &[Option<&str>],
        &columns.series_id as &[Option<Uuid>],
        &columns.season_id as &[Option<Uuid>],
        &columns.clean_name,
        &columns.is_folder,
        &columns.is_virtual,
        &columns.is_locked,
        &columns.media_type as &[Option<&str>],
        &columns.name as &[&str],
        &columns.original_title as &[Option<&str>],
        &columns.sort_name as &[&str],
        &columns.forced_sort_name as &[Option<&str>],
        &columns.path as &[Option<&str>],
        &columns.presentation_unique_key as &[Option<&str>],
        &columns.series_presentation_unique_key as &[Option<&str>],
        &columns.user_data_key as &[&str],
        &columns.overview as &[Option<&str>],
        &columns.tagline as &[Option<&str>],
        &columns.official_rating as &[Option<&str>],
        &columns.custom_rating as &[Option<&str>],
        &columns.community_rating as &[Option<f32>],
        &columns.critic_rating as &[Option<f32>],
        &columns.inherited_rating_value as &[Option<i32>],
        &columns.inherited_rating_sub_value as &[Option<i32>],
        &columns.unrated_type as &[Option<&str>],
        &columns.premiere_date as &[Time],
        &columns.production_year as &[Option<i32>],
        &columns.start_date as &[Time],
        &columns.end_date as &[Time],
        &columns.index_number as &[Option<i32>],
        &columns.parent_index_number as &[Option<i32>],
        &columns.run_time_ticks as &[Option<i64>],
        &columns.preferred_language as &[Option<&str>],
        &columns.preferred_country_code as &[Option<&str>],
        &columns.production_locations,
        &columns.locked_fields,
        &columns.date_created,
        &columns.date_modified,
        &columns.date_last_refreshed as &[Time],
        &columns.date_last_saved as &[Time],
        &columns.date_last_media_added as &[Time],
        &columns.data as &[Option<&Value>],
        &columns.aspect_ratio as &[Option<&str>],
    )
    .execute(&mut **transaction)
    .await?;
    Ok(result.rows_affected())
}
