//! Jellyfin's `DisplayPreferences` (with `HomeSection`),
//! `ItemDisplayPreferences` and `CustomItemDisplayPreferences`, merged
//! by user, item and client into rows of `display_preferences` as its
//! controller merges them; a part without a row takes the constructor's
//! values (`foxden_core::DisplayPreferences::default`).

use std::collections::BTreeMap;

use foxden_core::DisplayPreferences;
use foxden_core::ItemId;
use foxden_db::CopyRows;
use foxden_db::CopyValue;
use rusqlite::Row;
use uuid::Uuid;

use crate::import_error::ImportError;
use crate::item_ids::ItemIds;
use crate::jellyfin_source::JellyfinSource;
use crate::source_values;

/// `ScrollDirection` by stored integer.
const SCROLL_DIRECTIONS: &[&str] = &["Horizontal", "Vertical"];

/// `IndexingKind` by stored integer.
const INDEXING_KINDS: &[&str] = &["PremiereDate", "ProductionYear", "CommunityRating"];

/// `ChromecastVersion` by stored integer.
const CHROMECAST_VERSIONS: &[&str] = &["Stable", "Unstable"];

/// `HomeSectionType` by stored integer.
const HOME_SECTION_TYPES: &[&str] = &[
    "None",
    "SmallLibraryTiles",
    "LibraryButtons",
    "ActiveRecordings",
    "Resume",
    "ResumeAudio",
    "LatestMedia",
    "NextUp",
    "LiveTv",
    "ResumeBook",
];

/// `SortOrder` by stored integer.
const SORT_ORDERS: &[&str] = &["Ascending", "Descending"];

const COLUMNS: &[&str] = &[
    "user_id",
    "item_id",
    "client",
    "show_sidebar",
    "show_backdrop",
    "scroll_direction",
    "index_by",
    "skip_forward_length",
    "skip_backward_length",
    "chromecast_version",
    "enable_next_video_info_overlay",
    "dashboard_theme",
    "tv_home",
    "home_section_orders",
    "home_section_kinds",
    "sort_by",
    "sort_order",
    "remember_indexing",
    "remember_sorting",
    "custom_keys",
    "custom_values",
];

/// Whose preferences, for which view, in which client.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    user_id: Uuid,
    item_id: Uuid,
    client: String,
}

/// The `DisplayPreferences` part.
struct ViewPart {
    show_sidebar: bool,
    show_backdrop: bool,
    scroll_direction: &'static str,
    index_by: Option<&'static str>,
    skip_forward_length: i64,
    skip_backward_length: i64,
    chromecast_version: &'static str,
    enable_next_video_info_overlay: bool,
    dashboard_theme: Option<String>,
    tv_home: Option<String>,
    home_section_orders: Vec<i64>,
    home_section_kinds: Vec<String>,
}

/// The `ItemDisplayPreferences` part.
struct SortPart {
    sort_by: String,
    sort_order: &'static str,
    remember_indexing: bool,
    remember_sorting: bool,
}

/// The three parts of one key.
#[derive(Default)]
struct Merged {
    view: Option<ViewPart>,
    sort: Option<SortPart>,
    custom_keys: Vec<String>,
    custom_values: Vec<Option<String>>,
}

/// The merged rows, with the ids of items whose media folder moved
/// followed (`ids`).
///
/// # Errors
/// A query fails or a value is not as Jellyfin stores it.
pub(crate) fn read(source: &JellyfinSource, ids: &ItemIds) -> Result<CopyRows, ImportError> {
    let mut merged: BTreeMap<Key, Merged> = BTreeMap::new();
    read_views(source, &mut merged)?;
    read_sorts(source, &mut merged)?;
    read_custom(source, &mut merged)?;
    let defaults = DisplayPreferences::default();
    let default_view = ViewPart {
        show_sidebar: defaults.show_sidebar,
        show_backdrop: defaults.show_backdrop,
        scroll_direction: defaults.scroll_direction.as_str(),
        index_by: None,
        skip_forward_length: i64::from(defaults.skip_forward_length),
        skip_backward_length: i64::from(defaults.skip_backward_length),
        chromecast_version: defaults.chromecast_version.as_str(),
        enable_next_video_info_overlay: defaults.enable_next_video_info_overlay,
        dashboard_theme: None,
        tv_home: None,
        home_section_orders: Vec::new(),
        home_section_kinds: Vec::new(),
    };
    let default_sort = SortPart {
        sort_by: defaults.sort_by.clone(),
        sort_order: defaults.sort_order.as_str(),
        remember_indexing: defaults.remember_indexing,
        remember_sorting: defaults.remember_sorting,
    };
    let mut rows = CopyRows::new("display_preferences", COLUMNS);
    for (key, parts) in &merged {
        let view = parts.view.as_ref().unwrap_or(&default_view);
        let sort = parts.sort.as_ref().unwrap_or(&default_sort);
        rows.push(&[
            CopyValue::Uuid(key.user_id),
            CopyValue::Uuid(ids.follow(ItemId::from_uuid(key.item_id)).as_uuid()),
            CopyValue::Text(&key.client),
            CopyValue::Bool(view.show_sidebar),
            CopyValue::Bool(view.show_backdrop),
            CopyValue::Text(view.scroll_direction),
            CopyValue::text(view.index_by),
            CopyValue::Integer(view.skip_forward_length),
            CopyValue::Integer(view.skip_backward_length),
            CopyValue::Text(view.chromecast_version),
            CopyValue::Bool(view.enable_next_video_info_overlay),
            CopyValue::text(view.dashboard_theme.as_deref()),
            CopyValue::text(view.tv_home.as_deref()),
            CopyValue::IntegerArray(&view.home_section_orders),
            CopyValue::TextArray(&view.home_section_kinds),
            CopyValue::Text(&sort.sort_by),
            CopyValue::Text(sort.sort_order),
            CopyValue::Bool(sort.remember_indexing),
            CopyValue::Bool(sort.remember_sorting),
            CopyValue::TextArray(&parts.custom_keys),
            CopyValue::NullableTextArray(&parts.custom_values),
        ]);
    }
    Ok(rows)
}

/// A `DisplayPreferences` row as stored.
struct View {
    id: i64,
    user_id: String,
    item_id: String,
    client: String,
    show_sidebar: bool,
    show_backdrop: bool,
    scroll_direction: i64,
    index_by: Option<i64>,
    skip_forward_length: i64,
    skip_backward_length: i64,
    chromecast_version: i64,
    enable_next_video_info_overlay: bool,
    dashboard_theme: Option<String>,
    tv_home: Option<String>,
}

impl View {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("Id")?,
            user_id: row.get("UserId")?,
            item_id: row.get("ItemId")?,
            client: row.get("Client")?,
            show_sidebar: row.get("ShowSidebar")?,
            show_backdrop: row.get("ShowBackdrop")?,
            scroll_direction: row.get("ScrollDirection")?,
            index_by: row.get("IndexBy")?,
            skip_forward_length: row.get("SkipForwardLength")?,
            skip_backward_length: row.get("SkipBackwardLength")?,
            chromecast_version: row.get("ChromecastVersion")?,
            enable_next_video_info_overlay: row.get("EnableNextVideoInfoOverlay")?,
            dashboard_theme: row.get("DashboardTheme")?,
            tv_home: row.get("TvHome")?,
        })
    }
}

fn read_views(
    source: &JellyfinSource,
    merged: &mut BTreeMap<Key, Merged>,
) -> Result<(), ImportError> {
    let views = source_values::rows(
        source.connection(),
        "reading display preferences",
        "SELECT * FROM DisplayPreferences ORDER BY Id",
        View::read,
    )?;
    let mut sections = read_home_sections(source)?;
    for view in views {
        let home = sections.remove(&view.id).unwrap_or_default();
        let key = Key {
            user_id: source_values::guid(&view.user_id)?,
            item_id: source_values::guid(&view.item_id)?,
            client: view.client,
        };
        let index_by = view
            .index_by
            .map(|value| source_values::enum_name("IndexingKind", INDEXING_KINDS, value))
            .transpose()?;
        merged.entry(key).or_default().view = Some(ViewPart {
            show_sidebar: view.show_sidebar,
            show_backdrop: view.show_backdrop,
            scroll_direction: source_values::enum_name(
                "ScrollDirection",
                SCROLL_DIRECTIONS,
                view.scroll_direction,
            )?,
            index_by,
            skip_forward_length: view.skip_forward_length,
            skip_backward_length: view.skip_backward_length,
            chromecast_version: source_values::enum_name(
                "ChromecastVersion",
                CHROMECAST_VERSIONS,
                view.chromecast_version,
            )?,
            enable_next_video_info_overlay: view.enable_next_video_info_overlay,
            dashboard_theme: view.dashboard_theme,
            tv_home: view.tv_home,
            home_section_orders: home.orders,
            home_section_kinds: home.kinds,
        });
    }
    Ok(())
}

/// A view's home sections, in stored order.
#[derive(Default)]
struct HomeSections {
    orders: Vec<i64>,
    kinds: Vec<String>,
}

/// The home sections of each `DisplayPreferences` row, by its id.
fn read_home_sections(source: &JellyfinSource) -> Result<BTreeMap<i64, HomeSections>, ImportError> {
    struct Section {
        owner: i64,
        order: i64,
        kind: i64,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading home sections",
        r#"SELECT DisplayPreferencesId, "Order", Type FROM HomeSection ORDER BY Id"#,
        |row| {
            Ok(Section {
                owner: row.get("DisplayPreferencesId")?,
                order: row.get("Order")?,
                kind: row.get("Type")?,
            })
        },
    )?;
    let mut sections: BTreeMap<i64, HomeSections> = BTreeMap::new();
    for section in stored {
        let kind = source_values::enum_name("HomeSectionType", HOME_SECTION_TYPES, section.kind)?;
        let home = sections.entry(section.owner).or_default();
        home.orders.push(section.order);
        home.kinds.push(kind.to_owned());
    }
    Ok(sections)
}

fn read_sorts(
    source: &JellyfinSource,
    merged: &mut BTreeMap<Key, Merged>,
) -> Result<(), ImportError> {
    struct Sort {
        user_id: String,
        item_id: String,
        client: String,
        sort_by: String,
        sort_order: i64,
        remember_indexing: bool,
        remember_sorting: bool,
    }
    let sorts = source_values::rows(
        source.connection(),
        "reading item display preferences",
        "SELECT * FROM ItemDisplayPreferences ORDER BY Id",
        |row| {
            Ok(Sort {
                user_id: row.get("UserId")?,
                item_id: row.get("ItemId")?,
                client: row.get("Client")?,
                sort_by: row.get("SortBy")?,
                sort_order: row.get("SortOrder")?,
                remember_indexing: row.get("RememberIndexing")?,
                remember_sorting: row.get("RememberSorting")?,
            })
        },
    )?;
    for sort in sorts {
        let key = Key {
            user_id: source_values::guid(&sort.user_id)?,
            item_id: source_values::guid(&sort.item_id)?,
            client: sort.client,
        };
        merged.entry(key).or_default().sort = Some(SortPart {
            sort_by: sort.sort_by,
            sort_order: source_values::enum_name("SortOrder", SORT_ORDERS, sort.sort_order)?,
            remember_indexing: sort.remember_indexing,
            remember_sorting: sort.remember_sorting,
        });
    }
    Ok(())
}

fn read_custom(
    source: &JellyfinSource,
    merged: &mut BTreeMap<Key, Merged>,
) -> Result<(), ImportError> {
    struct Custom {
        user_id: String,
        item_id: String,
        client: String,
        key: String,
        value: Option<String>,
    }
    let entries = source_values::rows(
        source.connection(),
        "reading custom display preferences",
        "SELECT UserId, ItemId, Client, Key, Value FROM CustomItemDisplayPreferences ORDER BY Id",
        |row| {
            Ok(Custom {
                user_id: row.get("UserId")?,
                item_id: row.get("ItemId")?,
                client: row.get("Client")?,
                key: row.get("Key")?,
                value: row.get("Value")?,
            })
        },
    )?;
    for entry in entries {
        let key = Key {
            user_id: source_values::guid(&entry.user_id)?,
            item_id: source_values::guid(&entry.item_id)?,
            client: entry.client,
        };
        let parts = merged.entry(key).or_default();
        parts.custom_keys.push(entry.key);
        parts.custom_values.push(entry.value);
    }
    Ok(())
}
