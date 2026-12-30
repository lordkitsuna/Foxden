//! `LibraryController`'s read-only routes: theme media, item counts,
//! ancestors, the media folders and their paths, the available options.

use crate::common;

use axum::http::StatusCode;
use foxden_core::ExtraType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::PathCase;
use foxden_model::generated::objects::AllThemeMediaResult;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::ItemCounts;
use foxden_model::generated::objects::LibraryOptionsResultDto;
use foxden_model::generated::objects::ThemeMediaResult;
use foxden_model::generated::objects::VirtualFolderInfo;
use serde_json::Value;
use sqlx::PgPool;

use common::Fixture;

/// A 200 JSON body, checked against `T`.
async fn ok<T: serde::de::DeserializeOwned>(f: &Fixture, token: &str, uri: &str) -> Value {
    let (status, body) = common::get(f, token, uri).await;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    serde_json::from_str::<T>(&body).expect("the wire model");
    serde_json::from_str(&body).expect("JSON")
}

fn names(list: &Value) -> Vec<&str> {
    list.as_array()
        .expect("a list")
        .iter()
        .map(|dto| dto["Name"].as_str().expect("a name"))
        .collect()
}

/// A theme extra of `extra_type` owned by `owner`.
async fn theme(f: &Fixture, owner: &Item, path: &str, name: &str, extra_type: ExtraType) {
    let id = ItemId::from_key(ItemKind::Audio, path, "/data", PathCase::Sensitive).expect("an id");
    let mut extra = Item::new(id, ItemKind::Audio, name);
    extra.path = Some(path.to_owned());
    extra.names.sort_name = name.to_lowercase();
    extra.extra_type = Some(extra_type);
    extra.links.owner_id = Some(owner.id);
    f.database.items().save(&extra).await.expect("an extra");
}

#[foxden_test_database::test]
async fn theme_media_of_an_item_or_its_parents(pool: PgPool) {
    let f = common::fixture(pool).await;
    theme(&f, &f.heat, "/movies/b.mp3", "Second", ExtraType::ThemeSong).await;
    theme(&f, &f.heat, "/movies/a.mp3", "First", ExtraType::ThemeSong).await;
    theme(
        &f,
        &f.movies,
        "/movies/lib.mp3",
        "Library",
        ExtraType::ThemeSong,
    )
    .await;

    let heat = f.heat.id;
    let songs =
        ok::<ThemeMediaResult>(&f, "admin-token", &format!("/Items/{heat}/ThemeSongs")).await;
    assert_eq!(names(&songs["Items"]), ["First", "Second"], "by sort name");
    assert_eq!(songs["TotalRecordCount"], 2);
    assert_eq!(songs["OwnerId"], heat.as_uuid().simple().to_string());
    let descending = format!("/Items/{heat}/ThemeSongs?sortBy=SortName&sortOrder=Descending");
    let songs = ok::<ThemeMediaResult>(&f, "admin-token", &descending).await;
    assert_eq!(names(&songs["Items"]), ["Second", "First"], "as asked");

    let alien = f.alien.id;
    let own =
        ok::<ThemeMediaResult>(&f, "admin-token", &format!("/Items/{alien}/ThemeSongs")).await;
    assert_eq!(own["TotalRecordCount"], 0, "none of its own");
    // Any case, as .NET's `bool.Parse`.
    let inherited = format!("/Items/{alien}/ThemeSongs?inheritFromParent=True");
    let inherited = ok::<ThemeMediaResult>(&f, "admin-token", &inherited).await;
    assert_eq!(names(&inherited["Items"]), ["Library"], "the library's");
    assert_eq!(
        inherited["OwnerId"],
        f.movies.id.as_uuid().simple().to_string()
    );

    let all =
        ok::<AllThemeMediaResult>(&f, "admin-token", &format!("/Items/{heat}/ThemeMedia")).await;
    assert_eq!(all["ThemeSongsResult"]["TotalRecordCount"], 2);
    assert_eq!(all["ThemeVideosResult"]["TotalRecordCount"], 0);
    assert_eq!(all["SoundtrackSongsResult"]["TotalRecordCount"], 0);

    let (status, _) = common::get(&f, "erin-token", &format!("/Items/{heat}/ThemeSongs")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not in erin's libraries");
}

#[foxden_test_database::test]
async fn counts_and_ancestors_follow_the_user(pool: PgPool) {
    let f = common::fixture(pool).await;
    let counts = ok::<ItemCounts>(&f, "admin-token", "/Items/Counts").await;
    assert_eq!(counts["MovieCount"], 3, "{counts}");
    let counts = ok::<ItemCounts>(&f, "erin-token", "/Items/Counts").await;
    assert_eq!(counts["MovieCount"], 1, "Kids only: {counts}");
    let counts = ok::<ItemCounts>(&f, "erin-token", "/Items/Counts?isFavorite=true").await;
    assert_eq!(counts["MovieCount"], 0, "no favourites");

    let heat = f.heat.id;
    let ancestors = ok::<Vec<Value>>(&f, "admin-token", &format!("/Items/{heat}/Ancestors")).await;
    assert_eq!(names(&ancestors), ["Movies"], "up to the user's library");
    let ancestors = ok::<Vec<Value>>(&f, "key-token", &format!("/Items/{heat}/Ancestors")).await;
    assert_eq!(
        names(&ancestors),
        ["Movies", "Media Folders", "root"],
        "without a user, up to the root"
    );
    let (status, _) = common::get(&f, "erin-token", &format!("/Items/{heat}/Ancestors")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let reviews =
        ok::<BaseItemDtoQueryResult>(&f, "erin-token", &format!("/Items/{heat}/CriticReviews"))
            .await;
    assert_eq!(reviews["TotalRecordCount"], 0, "obsolete: none");
}

#[foxden_test_database::test]
async fn media_folders_for_administrators(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut movies = f
        .database
        .libraries()
        .get(f.movies.id)
        .await
        .expect("reads")
        .expect("a library");
    movies
        .options
        .path_infos
        .push(foxden_core::MediaPathInfo::new("/movies"));
    f.database
        .libraries()
        .update_options(movies.id, &movies.options)
        .await
        .expect("saved");

    let paths = ok::<Vec<String>>(&f, "admin-token", "/Library/PhysicalPaths").await;
    assert_eq!(paths, serde_json::json!(["/movies"]));
    let folders = ok::<BaseItemDtoQueryResult>(&f, "admin-token", "/Library/MediaFolders").await;
    assert_eq!(names(&folders["Items"]), ["Kids", "Movies"], "by sort name");
    let hidden =
        ok::<BaseItemDtoQueryResult>(&f, "admin-token", "/Library/MediaFolders?isHidden=true")
            .await;
    assert_eq!(hidden["TotalRecordCount"], 0, "no playlists folder yet");

    movies.options.enabled = false;
    f.database
        .libraries()
        .update_options(movies.id, &movies.options)
        .await
        .expect("saved");
    let folders = ok::<BaseItemDtoQueryResult>(&f, "admin-token", "/Library/MediaFolders").await;
    assert_eq!(names(&folders["Items"]), ["Kids"], "disabled left out");

    for uri in ["/Library/PhysicalPaths", "/Library/MediaFolders"] {
        let (status, _) = common::get(&f, "erin-token", uri).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
    }
}

#[foxden_test_database::test]
async fn available_options_list_our_providers(pool: PgPool) {
    let f = common::fixture(pool).await;
    let uri = "/Libraries/AvailableOptions?libraryContentType=tvshows&isNewLibrary=true";
    let options = ok::<LibraryOptionsResultDto>(&f, "erin-token", uri).await;
    let types: Vec<&str> = options["TypeOptions"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|type_options| type_options["Type"].as_str().expect("a type"))
        .collect();
    assert_eq!(types, ["Series", "Season", "Episode"]);
    assert_eq!(names(&options["MetadataReaders"]), ["Nfo"]);
    assert_eq!(
        names(&options["MediaSegmentProviders"]),
        ["Chapter Names", "Audio Fingerprint"]
    );
    let episode = &options["TypeOptions"][2];
    assert_eq!(
        names(&episode["ImageFetchers"]),
        ["Embedded Image Extractor", "Screen Grabber"]
    );
    assert_eq!(
        episode["ImageFetchers"][0]["DefaultEnabled"], false,
        "Jellyfin's default for a new library"
    );
    assert_eq!(
        episode["ImageFetchers"][1]["DefaultEnabled"], true,
        "the screen grabber is on in a new library"
    );
    assert_eq!(options["MetadataSavers"], serde_json::json!([]));
}

#[foxden_test_database::test]
async fn update_reports_ask_for_a_scan(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut heat = f.heat.clone();
    heat.provider_ids.set("Imdb", "tt0113277");
    f.database.items().save(&heat).await.expect("saved");
    let mut movies = f
        .database
        .libraries()
        .get(f.movies.id)
        .await
        .expect("reads")
        .expect("a library");
    movies
        .options
        .path_infos
        .push(foxden_core::MediaPathInfo::new("/movies"));
    f.database
        .libraries()
        .update_options(movies.id, &movies.options)
        .await
        .expect("saved");

    let post = async |uri: &str, body: &Value| {
        let (status, text) = common::post(&f, "erin-token", uri, body).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{uri}: {text}");
    };
    let null = Value::Null;
    post("/Library/Movies/Updated?imdbId=tt0000001", &null).await;
    post("/Library/Series/Added?tvdbId=1", &null).await;
    let elsewhere =
        serde_json::json!({"Updates": [{"Path": "/downloads/x.mkv", "UpdateType": "Created"}]});
    post("/Library/Media/Updated", &elsewhere).await;
    assert!(!f.scans.is_scan_requested(), "nothing of ours");

    post("/Library/Movies/Added?imdbId=TT0113277", &null).await;
    assert!(f.scans.is_scan_requested(), "Heat, case aside");

    for update in [
        serde_json::json!({"UpdateType": "Created"}),
        serde_json::json!({"Path": "", "UpdateType": "Created"}),
    ] {
        let (status, _) = common::post(
            &f,
            "erin-token",
            "/Library/Media/Updated",
            &serde_json::json!({"Updates": [update]}),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "an update without a path: {update}"
        );
    }
}

/// The server never deletes media (ADR 0070), lock or no lock (tests
/// never run locked): a movie answers as a refused delete, even to an
/// administrator allowed to delete content, and its files stay.
#[foxden_test_database::test]
async fn deleting_media_is_refused_and_leaves_the_files(pool: PgPool) {
    let f = common::fixture(pool).await;
    let media = tempfile::tempdir().expect("a folder");
    let root = media.path().join("movies");
    let own_folder = root.join("Heat (1995)");
    std::fs::create_dir_all(&own_folder).expect("folders");
    std::fs::write(own_folder.join("Heat.mkv"), b"x").expect("a file");
    std::fs::write(own_folder.join("Heat.nfo"), b"x").expect("a file");
    std::fs::write(root.join("Alien.mkv"), b"x").expect("a file");
    std::fs::write(root.join("Alien.en.srt"), b"x").expect("a file");

    let mut movies = f
        .database
        .libraries()
        .get(f.movies.id)
        .await
        .expect("reads")
        .expect("a library");
    movies
        .options
        .path_infos
        .push(foxden_core::MediaPathInfo::new(&root.to_string_lossy()));
    f.database
        .libraries()
        .update_options(movies.id, &movies.options)
        .await
        .expect("saved");
    let mut heat = f.heat.clone();
    heat.path = Some(own_folder.join("Heat.mkv").to_string_lossy().into_owned());
    let mut alien = f.alien.clone();
    alien.path = Some(root.join("Alien.mkv").to_string_lossy().into_owned());
    for movie in [&heat, &alien] {
        f.database.items().save(movie).await.expect("saved");
    }
    sqlx::query("UPDATE users SET enable_content_deletion = true WHERE id = $1")
        .bind(f.users[0])
        .execute(f.database.pool())
        .await
        .expect("granted");

    let delete = |token: &'static str, uri: String| {
        let f = &f;
        async move {
            common::send(f, axum::http::Method::DELETE, token, &uri, None)
                .await
                .0
        }
    };
    assert_eq!(
        delete("erin-token", format!("/Items/{}", f.heat.id)).await,
        StatusCode::NOT_FOUND,
        "not erin's to see"
    );
    assert_eq!(
        delete("admin-token", format!("/Items/{}", f.heat.id)).await,
        StatusCode::UNAUTHORIZED,
        "an administrator allowed to delete content"
    );
    assert_eq!(
        delete("key-token", format!("/Items/{}", f.heat.id)).await,
        StatusCode::UNAUTHORIZED,
        "an API key"
    );
    assert_eq!(
        delete("admin-token", format!("/Items?ids={}", f.alien.id)).await,
        StatusCode::UNAUTHORIZED,
        "several at once"
    );
    assert_eq!(
        delete("admin-token", format!("/Items/{}", f.movies.id)).await,
        StatusCode::UNAUTHORIZED,
        "libraries never"
    );
    for kept in [
        own_folder.join("Heat.mkv"),
        own_folder.join("Heat.nfo"),
        root.join("Alien.mkv"),
        root.join("Alien.en.srt"),
    ] {
        assert!(kept.exists(), "{} stays", kept.display());
    }
    for movie in [f.heat.id, f.alien.id] {
        assert!(
            f.database
                .items()
                .get(movie)
                .await
                .expect("reads")
                .is_some(),
            "still in the library"
        );
    }
    let uri = format!("/Items?ids={}&fields=CanDelete", f.heat.id);
    let list = common::list(&f, "admin-token", &uri).await;
    assert_eq!(list["Items"][0]["CanDelete"], false, "and says so");
}

/// `GetVirtualFolderInfo`: `PrimaryImageItemId` is the library's id when
/// its `CollectionFolder` has a Primary image, absent otherwise.
#[foxden_test_database::test]
async fn virtual_folders_name_their_primary_image(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut movies = f.movies.clone();
    movies.images.push(foxden_core::ItemImage::new(
        foxden_core::ImageType::Primary,
        "/data/metadata/library/movies/poster.jpg".to_owned(),
        None,
    ));
    f.database
        .items()
        .save_images(&movies)
        .await
        .expect("saves");
    let (status, body) = common::get(&f, "admin-token", "/Library/VirtualFolders").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    serde_json::from_str::<Vec<VirtualFolderInfo>>(&body).expect("the wire model");
    let folders: Value = serde_json::from_str(&body).expect("JSON");
    let folder = |name: &str| {
        folders
            .as_array()
            .and_then(|list| list.iter().find(|folder| folder["Name"] == name))
            .cloned()
            .unwrap_or_else(|| panic!("{name} is listed: {folders}"))
    };
    let movies_folder = folder("Movies");
    assert_eq!(
        movies_folder["PrimaryImageItemId"],
        f.movies.id.to_string(),
        "{movies_folder}"
    );
    assert_eq!(movies_folder["ItemId"], movies_folder["PrimaryImageItemId"]);
    let kids_folder = folder("Kids");
    assert!(
        kids_folder.get("PrimaryImageItemId").is_none(),
        "no image: {kids_folder}"
    );
}
