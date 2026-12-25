//! `VideoFilters`: item queries by a video's definition, size,
//! subtitles and kind of video file (`BaseItemRepository.TranslateQuery`).

use foxden_core::ItemKind;
use sqlx::Postgres;
use sqlx::QueryBuilder;

/// Jellyfin's HD width (`HDWidth`).
const HD_WIDTH: i32 = 1200;
/// Jellyfin's 4K width and height (`UHDWidth`, `UHDHeight`).
const UHD_WIDTH: i32 = 3800;
const UHD_HEIGHT: i32 = 2100;

/// Filters on a video's file. Items without a file size (folders, audio
/// without pictures) match none of the size filters, as in Jellyfin.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoFilters {
    /// `isHd`: true asks for HD (not 4K), false for SD.
    pub is_hd: Option<bool>,
    /// `is4K`: true asks for 4K. False alone matches nothing, as in
    /// Jellyfin (no definition is chosen).
    pub is_4k: Option<bool>,
    pub min_width: Option<i32>,
    pub max_width: Option<i32>,
    pub min_height: Option<i32>,
    pub max_height: Option<i32>,
    /// A subtitle stream, embedded or a sidecar.
    pub has_subtitles: Option<bool>,
    /// `videoTypes`: every video here is a `VideoFile` (no DVD, Blu-ray
    /// or ISO folders), so a list without it matches nothing.
    pub video_types: Vec<String>,
    /// `is3D`: no item is 3D (ADR 0003: no 3D file name tags).
    pub is_3d: Option<bool>,
    /// `isPlaceHolder`: no item is a placeholder (ADR 0003: no stub files).
    pub is_placeholder: Option<bool>,
}

impl VideoFilters {
    /// Appends ` AND ...` conditions on `items i`.
    pub(crate) fn push_conditions(&self, sql: &mut QueryBuilder<Postgres>) {
        if self.is_hd.is_some() || self.is_4k.is_some() {
            let sd = self.is_hd == Some(false);
            let hd = self.is_hd == Some(true);
            let uhd = self.is_4k == Some(true);
            sql.push(" AND EXISTS (SELECT 1 FROM item_files f WHERE f.item_id = i.id AND ((")
                .push_bind(sd)
                .push(" AND f.width < ")
                .push_bind(HD_WIDTH)
                .push(") OR (")
                .push_bind(hd)
                .push(" AND f.width >= ")
                .push_bind(HD_WIDTH)
                .push(" AND NOT (f.width >= ")
                .push_bind(UHD_WIDTH)
                .push(" OR f.height >= ")
                .push_bind(UHD_HEIGHT)
                .push(")) OR (")
                .push_bind(uhd)
                .push(" AND (f.width >= ")
                .push_bind(UHD_WIDTH)
                .push(" OR f.height >= ")
                .push_bind(UHD_HEIGHT)
                .push("))))");
        }
        let sizes = [
            ("f.width >= ", self.min_width),
            ("f.height >= ", self.min_height),
            ("f.width <= ", self.max_width),
            ("f.height <= ", self.max_height),
        ];
        for (condition, value) in sizes {
            if let Some(value) = value {
                sql.push(" AND EXISTS (SELECT 1 FROM item_files f WHERE f.item_id = i.id AND ")
                    .push(condition)
                    .push_bind(value)
                    .push(")");
            }
        }
        if let Some(has) = self.has_subtitles {
            sql.push(" AND EXISTS (SELECT 1 FROM media_streams s WHERE s.item_id = i.id AND s.stream_type = 'Subtitle') = ")
                .push_bind(has);
        }
        if !self.video_types.is_empty() {
            let file = self
                .video_types
                .iter()
                .any(|video_type| video_type.eq_ignore_ascii_case("VideoFile"));
            let videos: Vec<&str> = ItemKind::ALL
                .iter()
                .filter(|kind| file && kind.is_video())
                .map(|kind| kind.as_str())
                .collect();
            sql.push(" AND i.kind = ANY(").push_bind(videos).push(")");
        }
        for wanted in [self.is_3d, self.is_placeholder] {
            if wanted == Some(true) {
                sql.push(" AND FALSE");
            }
        }
    }
}
