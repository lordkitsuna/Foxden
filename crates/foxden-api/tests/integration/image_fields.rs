//! Image tags in item DTOs: own images, series and album tags, images
//! inherited from display parents.

use crate::common;

use chrono::TimeZone;
use chrono::Utc;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemImage;
use foxden_core::ItemKind;
use foxden_core::LibraryType;
use serde_json::Value;
use serde_json::json;
use sqlx::PgPool;

use common::Fixture;

fn id(item: &Item) -> String {
    item.id.as_uuid().simple().to_string()
}

fn image(kind: ImageType, path: &str, second: u32) -> ItemImage {
    let time = Utc.with_ymd_and_hms(2024, 1, 1, 0, 0, second).single();
    ItemImage::new(kind, path.to_owned(), time)
}

/// The tag Jellyfin gives `image` of `owner`.
fn tag(owner: &Item, image: &ItemImage) -> String {
    let ticks = image
        .date_modified
        .map_or(0, foxden_core::dotnet_date::ticks);
    let path = owner.path.as_deref().unwrap_or_default();
    foxden_core::md5_guid(&format!("{path}{ticks}"))
        .simple()
        .to_string()
}

async fn with_images(f: &Fixture, item: &Item, images: Vec<ItemImage>) -> Item {
    let mut item = item.clone();
    item.images = images;
    f.database.items().save(&item).await.expect("saves");
    item
}

async fn dto(f: &Fixture, item: &Item, query: &str) -> Value {
    let admin = f.users[0].simple();
    let uri = format!("/Items?userId={admin}&ids={}&{query}", id(item));
    let (status, body) = common::get(f, "admin-token", &uri).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    let result: Value = serde_json::from_str(&body).expect("JSON");
    result["Items"][0].clone()
}

#[foxden_test_database::test]
async fn own_images(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut poster = image(ImageType::Primary, "/movies/poster.jpg", 1);
    poster.blurhash = Some("LKO2?U%2Tw=w".to_owned());
    let images = vec![
        poster,
        image(ImageType::Logo, "/movies/logo.png", 2),
        image(ImageType::Backdrop, "/movies/fanart.jpg", 3),
        image(ImageType::Backdrop, "/movies/fanart1.jpg", 4),
    ];
    let heat = with_images(&f, &f.heat, images).await;
    let primary = tag(&heat, &heat.images[0]);
    let found = dto(&f, &heat, "").await;
    assert_eq!(
        found["ImageTags"],
        json!({"Primary": primary, "Logo": tag(&heat, &heat.images[1])})
    );
    assert_eq!(
        found["BackdropImageTags"],
        json!([tag(&heat, &heat.images[2]), tag(&heat, &heat.images[3])])
    );
    assert_eq!(
        found["ImageBlurHashes"],
        json!({"Primary": {primary: "LKO2?U%2Tw=w"}})
    );
    let one = dto(&f, &heat, "imageTypeLimit=1&enableImageTypes=Backdrop").await;
    assert_eq!(one["BackdropImageTags"].as_array().map(Vec::len), Some(1));
    assert_eq!(one["ImageTags"], json!({}), "only the types asked for");
    let logos = dto(&f, &heat, "imageTypes=Logo").await;
    assert_eq!(logos["Name"], heat.names.name, "it has a logo");
    let thumbs = dto(&f, &heat, "imageTypes=Thumb,Art").await;
    assert!(thumbs.is_null(), "no thumb or art: {thumbs}");
    let none = dto(&f, &heat, "enableImages=false").await;
    assert!(
        none.get("ImageTags").is_none() && none.get("BackdropImageTags").is_none(),
        "{none}"
    );
}

/// `AllowsMultipleImages` is backdrops and chapters only: a screenshot
/// is a singular image, sent in `ImageTags` and listed without an index.
#[foxden_test_database::test]
async fn a_screenshot_is_a_singular_image(pool: PgPool) {
    let f = common::fixture(pool).await;
    let images = vec![image(ImageType::Screenshot, "/movies/screenshot.jpg", 1)];
    let heat = with_images(&f, &f.heat, images).await;
    let found = dto(&f, &heat, "").await;
    assert_eq!(
        found["ImageTags"],
        json!({"Screenshot": tag(&heat, &heat.images[0])})
    );
    let (status, body) =
        common::get(&f, "admin-token", &format!("/Items/{}/Images", id(&heat))).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{body}");
    let infos: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(infos[0]["ImageType"], "Screenshot", "{infos}");
    assert_eq!(infos[0]["ImageIndex"], Value::Null, "no index: {infos}");
}

#[foxden_test_database::test]
async fn episodes_inherit_from_season_and_series(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (series, episodes) = common::add_show(&f).await;
    let series = with_images(
        &f,
        &series,
        vec![
            image(ImageType::Primary, "/kids/show/poster.jpg", 1),
            image(ImageType::Thumb, "/kids/show/landscape.jpg", 2),
            image(ImageType::Backdrop, "/kids/show/fanart.jpg", 3),
        ],
    )
    .await;
    let mut season = common::item(
        ItemKind::Season,
        "/kids/Bluey Show/Season 1",
        "Season 1",
        Some(&series),
    );
    season.links.series_id = Some(series.id);
    season.images = vec![
        image(ImageType::Logo, "/kids/show/season-logo.png", 4),
        image(ImageType::Thumb, "/kids/show/season-thumb.jpg", 5),
    ];
    common::save_under(&f, &season, &series).await;
    let mut episode = episodes[0].clone();
    episode.links.season_id = Some(season.id);
    f.database.items().save(&episode).await.expect("saves");
    let found = dto(&f, &episode, "").await;
    assert_eq!(
        found["SeriesPrimaryImageTag"],
        json!(tag(&series, &series.images[0]))
    );
    assert_eq!(
        found["ParentLogoItemId"],
        json!(id(&season)),
        "the season's logo"
    );
    assert_eq!(
        found["ParentLogoImageTag"],
        json!(tag(&season, &season.images[0]))
    );
    assert_eq!(
        found["ParentThumbItemId"],
        json!(id(&series)),
        "a series' thumb wins"
    );
    assert_eq!(found["ParentBackdropItemId"], json!(id(&series)));
    assert_eq!(
        found["ParentBackdropImageTags"],
        json!([tag(&series, &series.images[2])])
    );
    let complete = with_images(
        &f,
        &episodes[1],
        vec![
            image(ImageType::Logo, "/kids/show/e2-logo.png", 6),
            image(ImageType::Thumb, "/kids/show/e2-thumb.jpg", 7),
        ],
    )
    .await;
    let own = dto(&f, &complete, "").await;
    assert!(
        own.get("ParentBackdropItemId").is_none(),
        "with its own logo and thumb, nothing is inherited, backdrops neither"
    );
    let without_images = dto(&f, &episode, "enableImages=false").await;
    assert!(
        without_images["SeriesPrimaryImageTag"].is_string(),
        "not gated by images"
    );
    assert!(without_images.get("ParentLogoItemId").is_none());
}

#[foxden_test_database::test]
async fn songs_use_album_and_artist(pool: PgPool) {
    let f = common::fixture(pool).await;
    let music = common::add_library(&f, "Music", LibraryType::Music).await;
    let mut artist = common::item(ItemKind::MusicArtist, "/music/Band", "Band", Some(&music));
    artist.images = vec![image(ImageType::Backdrop, "/music/Band/fanart.jpg", 1)];
    common::save_under(&f, &artist, &music).await;
    let mut album = common::item(
        ItemKind::MusicAlbum,
        "/music/Band/Album",
        "Album",
        Some(&artist),
    );
    album.images = vec![image(ImageType::Primary, "/music/Band/Album/cover.jpg", 2)];
    common::save_under(&f, &album, &artist).await;
    let mut song = common::item(
        ItemKind::Audio,
        "/music/Band/Album/1.flac",
        "Song",
        Some(&album),
    );
    song.is_folder = false;
    common::save_under(&f, &song, &album).await;
    let found = dto(&f, &song, "").await;
    assert_eq!(
        found["AlbumPrimaryImageTag"],
        json!(tag(&album, &album.images[0]))
    );
    assert_eq!(
        found["ParentBackdropItemId"],
        json!(id(&artist)),
        "up through the album"
    );
    let artist_dto = dto(&f, &artist, "").await;
    assert!(
        artist_dto.get("ParentBackdropItemId").is_none(),
        "artists inherit nothing"
    );
}

#[foxden_test_database::test]
async fn libraries_owners_and_where_inheriting_stops(pool: PgPool) {
    let f = common::fixture(pool).await;
    let kids = with_images(
        &f,
        &f.kids,
        vec![
            image(ImageType::Logo, "/data/root/default/Kids/logo.png", 1),
            image(ImageType::Thumb, "/data/root/default/Kids/thumb.jpg", 2),
        ],
    )
    .await;
    let bluey = dto(&f, &f.bluey, "").await;
    assert_eq!(
        bluey["ParentLogoItemId"],
        json!(id(&kids)),
        "a library's logo"
    );
    assert!(
        bluey.get("ParentThumbItemId").is_none(),
        "never a library's thumb"
    );
    let (_, episodes) = common::add_show(&f).await;
    let episode = dto(&f, &episodes[1], "").await;
    assert!(
        episode.get("ParentLogoItemId").is_none(),
        "series inherit nothing, so the walk stops there: {episode}"
    );
    let heat = with_images(
        &f,
        &f.heat,
        vec![image(ImageType::Backdrop, "/movies/fanart.jpg", 3)],
    )
    .await;
    let mut trailer = common::item(
        ItemKind::Trailer,
        "/movies/Heat-trailer.mkv",
        "Trailer",
        None,
    );
    trailer.is_folder = false;
    trailer.extra_type = Some(foxden_core::ExtraType::Trailer);
    trailer.links.owner_id = Some(heat.id);
    f.database.items().save(&trailer).await.expect("saves");
    let extra = dto(&f, &trailer, "").await;
    assert_eq!(
        extra["ParentBackdropItemId"],
        json!(id(&heat)),
        "an extra's owner"
    );
}

#[foxden_test_database::test]
async fn primary_image_aspect_ratio(pool: PgPool) {
    let f = common::fixture(pool).await;
    let ratio = |dto: &Value| dto["PrimaryImageAspectRatio"].as_f64();
    let mut poster = image(ImageType::Primary, "/movies/poster.jpg", 1);
    (poster.width, poster.height) = (400, 600);
    let heat = with_images(&f, &f.heat, vec![poster.clone()]).await;
    assert_eq!(ratio(&dto(&f, &heat, "").await), None, "not asked for");
    let field = "fields=PrimaryImageAspectRatio";
    assert_eq!(ratio(&dto(&f, &heat, field).await), Some(400.0 / 600.0));
    poster.width = 0;
    let heat = with_images(&f, &heat, vec![poster]).await;
    assert_eq!(
        ratio(&dto(&f, &heat, field).await),
        Some(2.0 / 3.0),
        "unknown size: a movie's shape"
    );
    let mut remote = image(ImageType::Primary, "https://images.example/a.jpg", 1);
    (remote.width, remote.height) = (1000, 1000);
    let alien = with_images(&f, &f.alien, vec![remote]).await;
    assert_eq!(
        ratio(&dto(&f, &alien, field).await),
        Some(2.0 / 3.0),
        "a URL"
    );
    let bare = dto(&f, &f.bluey, field).await;
    assert_eq!(ratio(&bare), None, "no primary image");

    let (series, episodes) = common::add_show(&f).await;
    let mut series_poster = image(ImageType::Primary, "/kids/show/poster.jpg", 2);
    (series_poster.width, series_poster.height) = (680, 1000);
    with_images(&f, &series, vec![series_poster]).await;
    let episode = dto(&f, &episodes[0], "").await;
    assert_eq!(
        ratio(&episode),
        Some(0.68),
        "an episode without a primary shows the series' shape, asked or not"
    );
    let mut still = image(ImageType::Primary, "/kids/show/still.jpg", 3);
    (still.width, still.height) = (1920, 1080);
    let episode = with_images(&f, &episodes[0], vec![still]).await;
    assert_eq!(ratio(&dto(&f, &episode, "").await), None);
    assert_eq!(
        ratio(&dto(&f, &episode, field).await),
        Some(1920.0 / 1080.0)
    );
    let no_tags = dto(&f, &episode, "enableImages=false").await;
    assert_eq!(
        ratio(&no_tags),
        Some(0.68),
        "without image tags the series' shape is used"
    );
}

#[foxden_test_database::test]
async fn people_photos(pool: PgPool) {
    let f = common::fixture(pool).await;
    let credit = |name: &str| foxden_core::ItemPerson {
        id: foxden_core::person_id(
            name,
            std::path::Path::new("/data"),
            foxden_core::PathCase::Sensitive,
        ),
        name: name.to_owned(),
        kind: foxden_core::PersonKind::Actor,
        role: None,
        sort_order: None,
        image_url: None,
    };
    let mut heat = f.heat.clone();
    heat.people = vec![
        credit("Val Kilmer"),
        credit("Al Pacino"),
        credit("Val Kilmer"),
    ];
    f.database.items().save(&heat).await.expect("saves");
    let mut pacino = Item::new(heat.people[1].id, ItemKind::Person, "Al Pacino");
    pacino.path = Some("/data/metadata/People/A/Al Pacino".to_owned());
    let mut photo = image(ImageType::Primary, "/data/pacino.jpg", 5);
    photo.blurhash = Some("LEHV6n".to_owned());
    pacino.images = vec![photo];
    f.database.items().save(&pacino).await.expect("saves");
    let kilmer = Item::new(heat.people[0].id, ItemKind::Person, "Val Kilmer");
    f.database.items().save(&kilmer).await.expect("saves");
    let tag = tag(&pacino, &pacino.images[0]);
    let found = dto(&f, &heat, "fields=People").await;
    let people = &found["People"];
    assert!(
        people[0].get("ImageBlurHashes").is_none(),
        "no blurhash yet: {people}"
    );
    assert_eq!(people[1]["PrimaryImageTag"], tag.as_str());
    assert_eq!(
        people[1]["ImageBlurHashes"],
        json!({"Primary": {tag.clone(): "LEHV6n"}})
    );
    assert!(people[2].get("PrimaryImageTag").is_none(), "{people}");
    assert_eq!(
        people[2]["ImageBlurHashes"],
        json!({"Primary": {}}),
        "Jellyfin's copy"
    );
    assert_eq!(
        found["ImageBlurHashes"],
        json!({"Primary": {tag: "LEHV6n"}}),
        "the person's hash joins the item's"
    );
    let without = dto(&f, &heat, "").await;
    assert!(without.get("People").is_none());
}
