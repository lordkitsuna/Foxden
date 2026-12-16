//! `NfoData`: what a Kodi NFO file says about an item, as plain values
//! (no database types). Fields are `None` or empty when the file does not
//! set them; merging into items happens elsewhere (P6.6).

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ImageType;
use foxden_core::MetadataField;
use foxden_core::Person;
use foxden_core::ProviderIds;

/// Everything Jellyfin's NFO readers take from a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NfoData {
    pub names: NfoNames,
    pub overview: Option<String>,
    pub tagline: Option<String>,
    pub preferred_language: Option<String>,
    pub country_code: Option<String>,
    pub aspect_ratio: Option<String>,
    pub display_order: Option<String>,
    pub ratings: NfoRatings,
    pub dates: NfoDates,
    pub run_time_ticks: Option<i64>,
    pub locked_fields: Option<Vec<MetadataField>>,
    pub is_locked: Option<bool>,
    pub production_locations: Option<Vec<String>>,
    pub studios: Vec<String>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub trailer_urls: Vec<String>,
    pub people: Vec<NfoPerson>,
    pub provider_ids: ProviderIds,
    pub images: Vec<NfoImage>,
}

/// Titles and sort names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NfoNames {
    pub name: Option<String>,
    pub original_title: Option<String>,
    /// `<sortname>`.
    pub sort_name: Option<String>,
    /// `<sorttitle>`.
    pub forced_sort_name: Option<String>,
}

/// Ratings: parental and the two scores.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NfoRatings {
    pub official_rating: Option<String>,
    pub custom_rating: Option<String>,
    pub community_rating: Option<f32>,
    pub critic_rating: Option<f32>,
}

/// Dates and the production year.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NfoDates {
    pub date_added: Option<DateTime<Utc>>,
    pub premiere_date: Option<DateTime<Utc>>,
    pub end_date: Option<DateTime<Utc>>,
    pub production_year: Option<i32>,
}

/// A credited person with what NFO actors add: their order and picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NfoPerson {
    pub person: Person,
    pub sort_order: Option<i32>,
    pub image_url: Option<String>,
}

/// An image the NFO points at; at most one of each type per location kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NfoImage {
    pub kind: ImageType,
    pub location: ImageLocation,
}

/// Where an NFO image is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageLocation {
    /// An absolute local path (its existence is checked by the caller).
    File(String),
    /// A URL to fetch.
    Remote(String),
}
