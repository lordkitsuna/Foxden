//! Local metadata: Kodi NFO files as media managers write them.

mod common_fields;
mod nfo_data;
mod nfo_images;
mod people_list;
mod xml_tree;

pub use common_fields::apply_common;
pub use nfo_data::ImageLocation;
pub use nfo_data::NfoData;
pub use nfo_data::NfoDates;
pub use nfo_data::NfoImage;
pub use nfo_data::NfoNames;
pub use nfo_data::NfoPerson;
pub use nfo_data::NfoRatings;
pub use xml_tree::XmlAttribute;
pub use xml_tree::XmlElement;
pub use xml_tree::XmlNode;
pub use xml_tree::parse_roots;
