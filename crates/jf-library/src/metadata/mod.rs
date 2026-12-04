//! Local metadata: Kodi NFO files as media managers write them.

mod common_fields;
mod episode_nfo;
mod item_nfo;
mod movie_nfo;
mod nfo_data;
mod nfo_images;
mod people_list;
mod provider_links;
mod season_nfo;
mod series_nfo;
mod xml_tree;

pub use common_fields::apply_common;
pub use episode_nfo::EpisodeNfo;
pub use episode_nfo::EpisodeNumbers;
pub use episode_nfo::read_episode;
pub use item_nfo::read_item_nfo;
pub use movie_nfo::Collection;
pub use movie_nfo::MovieNfo;
pub use movie_nfo::read_movie;
pub use nfo_data::ImageLocation;
pub use nfo_data::NfoData;
pub use nfo_data::NfoDates;
pub use nfo_data::NfoImage;
pub use nfo_data::NfoNames;
pub use nfo_data::NfoPerson;
pub use nfo_data::NfoRatings;
pub use season_nfo::SeasonNfo;
pub use season_nfo::read_season;
pub use series_nfo::NamedSeason;
pub use series_nfo::SeriesNfo;
pub use series_nfo::read_series;
pub use xml_tree::XmlAttribute;
pub use xml_tree::XmlElement;
pub use xml_tree::XmlNode;
pub use xml_tree::parse_roots;
