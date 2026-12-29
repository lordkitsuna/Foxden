//! `ItemsController` through the API router: `GET /Items`, the resume
//! list and item user data, with their `/Users/{userId}/...` forms.

use crate::common;

use std::path::Path;

use axum::http::Method;
use axum::http::StatusCode;
use common::Fixture;
use common::SERVER_ID;
use foxden_core::FileData;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::ItemPerson;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::PathCase;
use foxden_core::PersonKind;
use foxden_db::ItemMedia;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

#[foxden_test_database::test]
async fn recursive_movies_for_an_administrator(pool: PgPool) {
    let f = common::fixture(pool).await;
    let result = common::list(
        &f,
        "admin-token",
        "/Items?Recursive=true&IncludeItemTypes=Movie",
    )
    .await;
    assert_eq!(common::names(&result), ["Alien", "Bluey", "Heat"]);
    assert_eq!(result["TotalRecordCount"], 3);
    assert_eq!(result["StartIndex"], 0);
    let heat = &result["Items"][2];
    assert_eq!(heat["Id"], f.heat.id.to_string().replace('-', ""));
    assert_eq!(heat["ServerId"], SERVER_ID);
    assert_eq!(heat["Type"], "Movie");
    assert_eq!(heat["IsFolder"], false);
    assert_eq!(heat["MediaType"], "Video");
    assert_eq!(heat["LocationType"], "FileSystem");
    assert_eq!(heat["ProductionYear"], 1995);
    assert_eq!(heat["ImageTags"], json!({}));
    assert_eq!(heat["BackdropImageTags"], json!([]));
    let paged = common::list(
        &f,
        "admin-token",
        "/Items?recursive=true&includeItemTypes=Movie&sortBy=ProductionYear&sortOrder=Descending&startIndex=1&limit=1&enableTotalRecordCount=false",
    )
    .await;
    assert_eq!(common::names(&paged), ["Alien"]);
    assert_eq!(paged["StartIndex"], 1);
    assert_eq!(
        paged["TotalRecordCount"], 1,
        "the page's count without a total"
    );
}

#[foxden_test_database::test]
async fn libraries_and_children_follow_the_users_access(pool: PgPool) {
    let f = common::fixture(pool).await;
    let all = common::list(&f, "admin-token", "/Items").await;
    assert_eq!(common::names(&all), ["Kids", "Movies"]);
    assert_eq!(all["Items"][1]["CollectionType"], "movies");
    assert!(all["Items"][0].get("CollectionType").is_none(), "mixed");
    assert_eq!(all["Items"][1]["IsFolder"], true);
    assert_eq!(
        common::names(&common::list(&f, "erin-token", "/Items").await),
        ["Kids"]
    );
    let everything = common::list(&f, "erin-token", "/Items?recursive=true").await;
    assert_eq!(
        common::names(&everything),
        ["Bluey"],
        "only her library, no folders above"
    );
    let uri = format!("/Items?parentId={}", f.movies.id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &uri).await),
        ["Alien", "Heat"]
    );
    let (status, body) = common::get(&f, "erin-token", &uri).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    // A string result, negotiated as JSON.
    assert_eq!(body, "\"erin is not permitted to access Library Movies.\"");
    let kids = format!("/Items?parentId={}", f.kids.id);
    assert_eq!(
        common::names(&common::list(&f, "erin-token", &kids).await),
        ["Bluey"]
    );
}

#[foxden_test_database::test]
async fn ids_keep_their_order_and_other_libraries_drop_out(pool: PgPool) {
    let f = common::fixture(pool).await;
    let uri = format!("/Items?ids={},{}", f.heat.id, f.alien.id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &uri).await),
        ["Heat", "Alien"]
    );
    assert!(
        common::names(&common::list(&f, "erin-token", &uri).await).is_empty(),
        "not hers"
    );
    // With a parent, only its children among them.
    let in_kids = format!(
        "/Items?parentId={}&ids={},{}",
        f.kids.id, f.heat.id, f.bluey.id
    );
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &in_kids).await),
        ["Bluey"]
    );
}

#[foxden_test_database::test]
async fn users_parents_and_errors(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [admin, erin] = f.users;
    let by_route = format!("/Users/{erin}/Items?recursive=true");
    assert_eq!(
        common::names(&common::list(&f, "erin-token", &by_route).await),
        ["Bluey"]
    );
    // An administrator may list for another user, with that user's access.
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &by_route).await),
        ["Bluey"]
    );
    let (status, _) = common::get(&f, "erin-token", &format!("/Items?userId={admin}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "another user");
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/Items?userId={}", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "unknown user");
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/Items?parentId={}", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "unknown parent");
    let (status, _) = common::get(&f, "admin-token", "/Items?limit=many").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "bad number");
    let (status, _) = common::get(&f, "nobody", "/Items").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "anonymous");
    // A non-folder parent lists the user's libraries.
    let movie = format!("/Items?parentId={}", f.heat.id);
    assert_eq!(
        common::names(&common::list(&f, "admin-token", &movie).await),
        ["Kids", "Movies"]
    );
}

#[foxden_test_database::test]
async fn an_api_key_sees_everything(pool: PgPool) {
    let f = common::fixture(pool).await;
    let root = common::list(&f, "key-token", "/Items").await;
    assert_eq!(common::names(&root), ["Media Folders"], "the root's child");
    let movies = common::list(
        &f,
        "key-token",
        "/Items?recursive=true&includeItemTypes=Movie",
    )
    .await;
    assert_eq!(common::names(&movies), ["Alien", "Bluey", "Heat"]);
    let erin = f.users[1];
    let as_erin = format!("/Items?userId={erin}&recursive=true&includeItemTypes=Movie");
    assert_eq!(
        common::names(&common::list(&f, "key-token", &as_erin).await),
        ["Bluey"]
    );
    assert_ne!(f.kids.id, f.movies.id, "two libraries");
}

#[foxden_test_database::test]
async fn user_data_reads_updates_and_resumes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let admin = f.users[0];
    let uri = format!("/UserItems/{}/UserData", f.heat.id);
    let blank = common::user_data(&f, "admin-token", &uri, None).await;
    assert_eq!(blank["Key"], f.heat.user_data_key.as_str());
    assert_eq!(blank["ItemId"], f.heat.id.to_string().replace('-', ""));
    assert_eq!(blank["Played"], false);
    assert_eq!(blank["PlayCount"], 0);
    assert!(blank.get("Rating").is_none(), "not rated");
    let resume = common::list(&f, "admin-token", "/UserItems/Resume").await;
    assert!(common::names(&resume).is_empty(), "nothing started");

    let update = json!({"PlaybackPositionTicks": 250, "Likes": true, "IsFavorite": true,
                        "LastPlayedDate": "2024-05-06T07:08:09.0000000Z"});
    let updated = common::user_data(&f, "admin-token", &uri, Some(&update)).await;
    assert_eq!(updated["PlaybackPositionTicks"], 250);
    assert_eq!(updated["PlayedPercentage"], 25.0);
    assert_eq!(updated["Rating"], 10.0);
    assert_eq!(updated["Likes"], true);
    assert_eq!(updated["IsFavorite"], true);
    assert_eq!(updated["LastPlayedDate"], "2024-05-06T07:08:09.0000000Z");
    let legacy = format!("/Users/{admin}/Items/{}/UserData", f.heat.id);
    assert_eq!(
        common::user_data(&f, "admin-token", &legacy, None).await,
        updated
    );
    let as_key = format!("{uri}?userId={admin}");
    assert_eq!(
        common::user_data(&f, "key-token", &as_key, None).await,
        updated
    );

    let rated = common::user_data(&f, "admin-token", &legacy, Some(&json!({"Rating": 3}))).await;
    assert_eq!(rated["Likes"], false, "derived from the new rating");
    assert_eq!(rated["IsFavorite"], true, "not sent, kept");

    let resume = common::list(&f, "admin-token", "/UserItems/Resume").await;
    assert_eq!(common::names(&resume), ["Heat"]);
    assert_eq!(resume["TotalRecordCount"], 1);
    let by_user = common::list(&f, "admin-token", &format!("/Users/{admin}/Items/Resume")).await;
    assert_eq!(common::names(&by_user), ["Heat"]);
    let kids = common::list(
        &f,
        "admin-token",
        &format!("/UserItems/Resume?parentId={}", f.kids.id),
    )
    .await;
    assert!(common::names(&kids).is_empty(), "under another parent");
    let erin = common::list(&f, "erin-token", "/UserItems/Resume").await;
    assert!(common::names(&erin).is_empty(), "her own data");
}

#[foxden_test_database::test]
async fn resume_order_and_excluded_libraries(pool: PgPool) {
    let f = common::fixture(pool).await;
    let admin = f.users[0];
    for (movie, played) in [
        (&f.heat, "2024-01-01T00:00:00Z"),
        (&f.alien, "2024-02-01T00:00:00Z"),
        (&f.bluey, "2024-03-01T00:00:00Z"),
    ] {
        let uri = format!("/UserItems/{}/UserData", movie.id);
        let update = json!({"PlaybackPositionTicks": 10, "LastPlayedDate": played});
        common::user_data(&f, "admin-token", &uri, Some(&update)).await;
    }
    let resume = common::list(&f, "admin-token", "/UserItems/Resume").await;
    assert_eq!(
        common::names(&resume),
        ["Bluey", "Alien", "Heat"],
        "latest first"
    );
    let paged = common::list(&f, "admin-token", "/UserItems/Resume?startIndex=1&limit=1").await;
    assert_eq!(common::names(&paged), ["Alien"]);
    assert_eq!(
        (
            paged["StartIndex"].clone(),
            paged["TotalRecordCount"].clone()
        ),
        (json!(1), json!(3))
    );
    sqlx::query("INSERT INTO user_preferences (user_id, kind, values) VALUES ($1, 'LatestItemExcludes', $2)")
        .bind(admin)
        .bind(vec![f.movies.id.to_string()])
        .execute(f.database.pool())
        .await
        .expect("preference");
    let resume = common::list(&f, "admin-token", "/UserItems/Resume").await;
    assert_eq!(
        common::names(&resume),
        ["Bluey"],
        "Movies is excluded from latest"
    );
    let in_movies = common::list(
        &f,
        "admin-token",
        &format!("/UserItems/Resume?parentId={}", f.movies.id),
    )
    .await;
    assert_eq!(
        common::names(&in_movies),
        ["Alien", "Heat"],
        "a parent overrides it"
    );
}

#[foxden_test_database::test]
async fn user_data_errors(pool: PgPool) {
    let f = common::fixture(pool).await;
    let [admin, erin] = f.users;
    let heat = format!("/UserItems/{}/UserData", f.heat.id);
    let (status, _) = common::get(&f, "erin-token", &heat).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "not in her libraries");
    let (status, body) = common::get(&f, "erin-token", &format!("{heat}?userId={admin}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _) = common::get(&f, "key-token", &heat).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an API key names no user");
    let (status, _) = common::get(&f, "key-token", "/UserItems/Resume").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no user for the resume list");
    let (status, _) = common::get(
        &f,
        "admin-token",
        &format!("/UserItems/{}/UserData", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "unknown item");
    let (status, _) = common::post(&f, "admin-token", &heat, &json!({"Rating": 11})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "rating out of range");
    let (status, _) = common::send(&f, Method::POST, "admin-token", &heat, None).await;
    assert_eq!(
        status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "no JSON body, as in ASP.NET"
    );
    sqlx::query("UPDATE users SET enable_user_preference_access = false WHERE id = $1")
        .bind(erin)
        .execute(f.database.pool())
        .await
        .expect("policy");
    let bluey = format!("/UserItems/{}/UserData", f.bluey.id);
    let (status, body) = common::post(&f, "erin-token", &bluey, &json!({"Played": true})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        "\"User is not allowed to update this item user data.\""
    );
}

#[foxden_test_database::test]
async fn a_series_counts_its_unplayed_episodes(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (series, episodes) = common::add_show(&f).await;
    let uri = format!("/UserItems/{}/UserData", series.id);
    let data = common::user_data(&f, "erin-token", &uri, None).await;
    assert_eq!(
        (data["UnplayedItemCount"].clone(), data["Played"].clone()),
        (json!(2), json!(false))
    );
    assert!(
        data.get("PlayedPercentage").is_none(),
        "folders have no share"
    );
    let first = format!("/UserItems/{}/UserData", episodes[0].id);
    common::user_data(&f, "erin-token", &first, Some(&json!({"Played": true}))).await;
    let data = common::user_data(&f, "erin-token", &uri, None).await;
    assert_eq!(data["UnplayedItemCount"], 1);
    let second = format!("/UserItems/{}/UserData", episodes[1].id);
    common::user_data(&f, "erin-token", &second, Some(&json!({"Played": true}))).await;
    let data = common::user_data(&f, "erin-token", &uri, None).await;
    assert_eq!(
        (data["UnplayedItemCount"].clone(), data["Played"].clone()),
        (json!(0), json!(true))
    );
    let marked = common::user_data(&f, "erin-token", &uri, Some(&json!({"Played": false}))).await;
    assert_eq!(
        marked["Played"], true,
        "a series' played state comes from its episodes"
    );
    let library = format!("/UserItems/{}/UserData", f.kids.id);
    let data = common::user_data(&f, "erin-token", &library, None).await;
    assert!(
        data.get("UnplayedItemCount").is_none(),
        "libraries are not counted"
    );
}

#[foxden_test_database::test]
async fn requested_fields_come_through(pool: PgPool) {
    let f = common::fixture(pool).await;
    let uri = format!(
        "/Items?ids={}&fields=Overview,Genres,ParentId,Path,People,DateCreated",
        f.heat.id
    );
    let result = common::list(&f, "admin-token", &uri).await;
    let heat = &result["Items"][0];
    assert_eq!(heat["Overview"], "A heist goes wrong.");
    assert_eq!(heat["Genres"], json!(["Crime"]));
    assert_eq!(heat["GenreItems"][0]["Name"], "Crime");
    assert_eq!(heat["ParentId"], f.movies.id.to_string().replace('-', ""));
    assert_eq!(heat["Path"], "/movies/Heat.mkv");
    assert_eq!(heat["People"], json!([]));
    assert_eq!(heat["VideoType"], "VideoFile");
    assert!(heat["DateCreated"].is_string(), "a date");
    let plain = common::list(&f, "admin-token", &format!("/Items?ids={}", f.heat.id)).await;
    assert!(plain["Items"][0].get("Overview").is_none(), "not asked for");
}

/// The cast, provider ids, genres, studios and tags come only with their
/// fields, and a page that shows no cast does not read it.
#[foxden_test_database::test]
async fn lists_are_read_only_for_their_fields(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut heat = f.heat.clone();
    heat.people = vec![ItemPerson {
        id: foxden_core::person_id("Al Pacino", Path::new("/data"), PathCase::Insensitive),
        name: "Al Pacino".to_owned(),
        kind: PersonKind::Actor,
        role: Some("Vincent Hanna".to_owned()),
        sort_order: None,
        image_url: None,
    }];
    heat.provider_ids.set("Imdb", "tt0113277");
    heat.values.studios = vec!["Warner Bros.".to_owned()];
    heat.values.tags = vec!["heist".to_owned()];
    f.database.items().save(&heat).await.expect("saves");
    let plain = format!("/Items?ids={}", heat.id);
    let listed = common::list(&f, "admin-token", &plain).await;
    let item = &listed["Items"][0];
    for field in [
        "People",
        "ProviderIds",
        "Genres",
        "GenreItems",
        "Studios",
        "Tags",
    ] {
        assert!(item.get(field).is_none(), "{field} not asked for: {item}");
    }
    let fields = format!("{plain}&fields=People,ProviderIds,Genres,Studios,Tags");
    let listed = common::list(&f, "admin-token", &fields).await;
    let item = &listed["Items"][0];
    assert_eq!(item["People"][0]["Name"], "Al Pacino");
    assert_eq!(item["People"][0]["Role"], "Vincent Hanna");
    assert_eq!(item["ProviderIds"], json!({"Imdb": "tt0113277"}));
    assert_eq!(item["Genres"], json!(["Crime"]));
    assert_eq!(item["Studios"][0]["Name"], "Warner Bros.");
    assert_eq!(item["Tags"], json!(["heist"]));
    let statements = async |uri: &str| {
        let ((status, _), count) = common::query_counter::count_queries(common::send(
            &f,
            Method::GET,
            "admin-token",
            uri,
            None,
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        count
    };
    let without = statements(&plain).await;
    let with_people = statements(&format!("{plain}&fields=People")).await;
    assert_eq!(
        with_people,
        without + 1,
        "the credits are read only for People: {without} and {with_people} statements"
    );
}

#[foxden_test_database::test]
async fn related_items_fill_names_and_counts(pool: PgPool) {
    let f = common::fixture(pool).await;
    let mut series = common::item(ItemKind::Series, "/kids/Show", "Show", Some(&f.kids));
    series.values.studios = vec!["Ludo".to_owned()];
    let mut season = common::item(
        ItemKind::Season,
        "/kids/Show/Season 1",
        "Season 1",
        Some(&series),
    );
    season.links.series_id = Some(series.id);
    let mut episode = common::item(
        ItemKind::Episode,
        "/kids/Show/Season 1/E1.mkv",
        "E1",
        Some(&season),
    );
    episode.is_folder = false;
    episode.links.series_id = Some(series.id);
    episode.links.season_id = Some(season.id);
    let mut loose = common::item(ItemKind::Episode, "/kids/Show/E9.mkv", "E9", Some(&series));
    loose.is_folder = false;
    loose.links.series_id = Some(series.id);
    loose.parent_index_number = Some(3);
    let mut trailer = common::item(
        ItemKind::Video,
        "/movies/trailers/Heat.mkv",
        "Heat trailer",
        None,
    );
    trailer.is_folder = false;
    trailer.extra_type = Some(foxden_core::ExtraType::Trailer);
    trailer.links.owner_id = Some(f.heat.id);
    let mut featurette = trailer.clone();
    featurette.id = ItemId::from_key(
        ItemKind::Video,
        "/movies/featurettes/Making.mkv",
        "/data",
        PathCase::Sensitive,
    )
    .expect("video");
    featurette.extra_type = Some(foxden_core::ExtraType::Featurette);
    let mut teaser = trailer.clone();
    teaser.id = ItemId::from_key(
        ItemKind::Video,
        "/movies/trailers/Teaser.mkv",
        "/data",
        PathCase::Sensitive,
    )
    .expect("video");
    for saved in [
        &series,
        &season,
        &episode,
        &loose,
        &trailer,
        &teaser,
        &featurette,
    ] {
        f.database.items().save(saved).await.expect("saves");
    }
    let uri = format!(
        "/Items?ids={},{},{},{}&fields=SeriesStudio,SpecialFeatureCount,LocalTrailerCount",
        episode.id, loose.id, season.id, f.heat.id
    );
    let result = common::list(&f, "admin-token", &uri).await;
    let items = &result["Items"];
    assert_eq!(items[0]["SeriesName"], "Show");
    assert_eq!(items[0]["SeasonName"], "Season 1");
    assert_eq!(items[0]["SeriesStudio"], "Ludo");
    assert_eq!(items[1]["SeasonName"], "Season 3", "no season item");
    assert_eq!(items[2]["SeriesName"], "Show");
    assert!(items[2].get("SeasonName").is_none(), "seasons have none");
    assert_eq!(items[3]["LocalTrailerCount"], 2);
    assert_eq!(items[3]["SpecialFeatureCount"], 1, "the featurette");
    assert_eq!(items[0]["LocalTrailerCount"], 0);
}

#[foxden_test_database::test]
async fn list_dtos_carry_the_users_data_and_counts(pool: PgPool) {
    let f = common::fixture(pool).await;
    let (series, episodes) = common::add_show(&f).await;
    // A season folder with a third episode; the first and third played.
    let mut season = common::item(
        ItemKind::Season,
        "/kids/Bluey Show/Season 2",
        "Season 2",
        Some(&series),
    );
    season.links.series_id = Some(series.id);
    let mut third = common::item(
        ItemKind::Episode,
        "/kids/Bluey Show/Season 2/E3.mkv",
        "E3",
        Some(&season),
    );
    third.is_folder = false;
    third.links.series_id = Some(series.id);
    third.links.season_id = Some(season.id);
    let items = f.database.items();
    let mut ancestors = items.ancestors(series.id).await.expect("ancestors");
    ancestors.insert(0, series.id);
    items.save(&season).await.expect("season");
    items
        .set_ancestors(season.id, &ancestors)
        .await
        .expect("ancestors");
    ancestors.insert(0, season.id);
    items.save(&third).await.expect("episode");
    items
        .set_ancestors(third.id, &ancestors)
        .await
        .expect("ancestors");
    for played in [&episodes[0], &third] {
        let uri = format!("/UserItems/{}/UserData", played.id);
        common::user_data(&f, "erin-token", &uri, Some(&json!({"Played": true}))).await;
    }
    let second = format!("/UserItems/{}/UserData", episodes[1].id);
    let update = json!({"PlaybackPositionTicks": 50, "IsFavorite": true});
    common::user_data(&f, "erin-token", &second, Some(&update)).await;
    let root = common::list(&f, "key-token", "/Items").await["Items"][0]["Id"]
        .as_str()
        .expect("the user root's id")
        .to_owned();
    let uri = format!(
        "/Items?ids={},{},{},{},{},{root}&fields=RecursiveItemCount,ChildCount,PlayAccess,CanDelete,CanDownload,CumulativeRunTimeTicks",
        series.id, episodes[1].id, f.kids.id, f.bluey.id, season.id
    );
    let result = common::list(&f, "erin-token", &uri).await;
    let [show, episode, library, movie, season_dto, user_root] =
        [0, 1, 2, 3, 4, 5].map(|index| &result["Items"][index]);
    assert_eq!(show["RecursiveItemCount"], 3, "episodes, not the season");
    assert_eq!(show["ChildCount"], 1, "a series counts seasons");
    assert_eq!(show["UserData"]["UnplayedItemCount"], 1);
    let percentage = show["UserData"]["PlayedPercentage"]
        .as_f64()
        .expect("a share");
    assert!(
        (percentage - 200.0 / 3.0).abs() < 1e-9,
        "two of three played: {percentage}"
    );
    assert_eq!(show["UserData"]["Played"], false);
    assert_eq!(show["CanDownload"], false, "a folder");
    assert_eq!(show["CumulativeRunTimeTicks"], 200);
    assert_eq!(season_dto["ChildCount"], 1, "a season counts its episodes");
    assert_eq!(season_dto["UserData"]["Played"], true);
    assert_eq!(user_root["ChildCount"], 1, "only her library");
    assert_eq!(episode["UserData"]["PlaybackPositionTicks"], 50);
    assert_eq!(episode["UserData"]["PlayedPercentage"], 50.0);
    assert_eq!(episode["UserData"]["IsFavorite"], true);
    assert!(episode.get("RecursiveItemCount").is_none(), "not a folder");
    assert_eq!(library["ChildCount"], 2, "Bluey and the show");
    assert!(
        library["UserData"].get("UnplayedItemCount").is_none(),
        "libraries are not counted"
    );
    assert_eq!(movie["PlayAccess"], "Full");
    assert_eq!(movie["CanDelete"], false, "erin may not delete");
    assert_eq!(movie["CanDownload"], true);
    assert_eq!(movie["UserData"]["Played"], false, "nothing stored");
    sqlx::query(
        "INSERT INTO user_preferences (user_id, kind, values)
         VALUES ($1, 'EnableContentDeletionFromFolders', $2)",
    )
    .bind(f.users[1])
    .bind(vec![f.kids.id.to_string()])
    .execute(f.database.pool())
    .await
    .expect("preference");
    let allowed = common::list(&f, "erin-token", &uri).await;
    assert_eq!(
        allowed["Items"][3]["CanDelete"], false,
        "media never, even in a library she may delete from (ADR 0070)"
    );
    let without = common::list(&f, "erin-token", &format!("{uri}&enableUserData=false")).await;
    let show = &without["Items"][0];
    assert!(show.get("UserData").is_none(), "user data off");
    assert!(
        show.get("RecursiveItemCount").is_none(),
        "only computed with user data"
    );
    assert_eq!(
        without["Items"][2]["ChildCount"], 2,
        "child counts without user data"
    );
    let key = common::list(&f, "key-token", &uri).await;
    assert!(
        key["Items"][1].get("UserData").is_none(),
        "an API key has no user"
    );
    assert_eq!(key["Items"][3]["CanDelete"], false, "media never");
}

/// Gives `item` a file of `width` x `height`, and a subtitle stream when
/// `subtitled`.
async fn with_file(f: &Fixture, item: &Item, size: [i32; 2], subtitled: bool) {
    let mut item = item.clone();
    item.file = Some(FileData {
        width: Some(size[0]),
        height: Some(size[1]),
        ..FileData::default()
    });
    f.database.items().save(&item).await.expect("item");
    let mut streams = vec![MediaStream::new(0, MediaStreamType::Video)];
    if subtitled {
        streams.push(MediaStream::new(1, MediaStreamType::Subtitle));
    }
    let media = ItemMedia {
        item: item.id,
        streams,
        chapters: Vec::new(),
        attachments: Vec::new(),
    };
    f.database
        .items()
        .save_media(&[&media])
        .await
        .expect("media");
}

#[foxden_test_database::test]
async fn video_filters_use_the_files_size_and_streams(pool: PgPool) {
    let f = common::fixture(pool).await;
    with_file(&f, &f.heat, [1920, 1080], true).await;
    with_file(&f, &f.alien, [3840, 2160], false).await;
    with_file(&f, &f.bluey, [720, 576], false).await;
    let cases: [(&str, &[&str]); 14] = [
        ("isHd=true", &["Heat"]),
        ("isHd=false", &["Bluey"]),
        ("is4K=true", &["Alien"]),
        ("isHd=true&is4K=true", &["Alien", "Heat"]),
        ("is4K=false", &[]),
        ("minWidth=1000", &["Alien", "Heat"]),
        ("maxHeight=1080", &["Bluey", "Heat"]),
        ("minHeight=600&maxWidth=2000", &["Heat"]),
        ("hasSubtitles=true", &["Heat"]),
        ("hasSubtitles=false", &["Alien", "Bluey"]),
        ("videoTypes=VideoFile,Dvd", &["Alien", "Bluey", "Heat"]),
        ("videoTypes=Dvd", &[]),
        ("is3D=true", &[]),
        (
            "is3D=false&isPlaceHolder=false",
            &["Alien", "Bluey", "Heat"],
        ),
    ];
    for (filter, expected) in cases {
        let uri = format!("/Items?recursive=true&includeItemTypes=Movie&sortBy=SortName&{filter}");
        let result = common::list(&f, "admin-token", &uri).await;
        assert_eq!(common::names(&result), expected, "{filter}");
    }
}

#[foxden_test_database::test]
async fn adjacent_to_keeps_an_item_and_its_neighbours(pool: PgPool) {
    let f = common::fixture(pool).await;
    let base = "/Items?recursive=true&includeItemTypes=Movie&sortBy=SortName";
    let heat = f.heat.id.as_uuid().simple();
    let result = common::list(&f, "admin-token", &format!("{base}&adjacentTo={heat}")).await;
    assert_eq!(common::names(&result), ["Bluey", "Heat"]);
    assert_eq!(result["TotalRecordCount"], 2);
    let bluey = f.bluey.id.as_uuid().simple();
    let uri = format!("{base}&adjacentTo={bluey}&startIndex=1&limit=1");
    let result = common::list(&f, "admin-token", &uri).await;
    assert_eq!(common::names(&result), ["Bluey"], "paged after the filter");
    assert_eq!(result["TotalRecordCount"], 3);
}

/// ADR 0068: no books or photos are kept, and their queries answer
/// empty lists (jellyfin-web's book and photo rows ask for them).
#[foxden_test_database::test]
async fn book_and_photo_queries_answer_empty_lists(pool: PgPool) {
    let f = common::fixture(pool).await;
    for uri in [
        "/Items?recursive=true&includeItemTypes=Book,AudioBook",
        "/Items?recursive=true&includeItemTypes=Photo,PhotoAlbum",
        "/Items?recursive=true&mediaTypes=Photo",
        "/Items?recursive=true&mediaTypes=Book",
        "/UserItems/Resume?mediaTypes=Book",
        "/UserItems/Resume?mediaTypes=Audio&includeItemTypes=AudioBook",
    ] {
        let result = common::list(&f, "admin-token", uri).await;
        assert_eq!(result["Items"], json!([]), "{uri}");
        assert_eq!(result["TotalRecordCount"], 0, "{uri}");
    }
}

/// Over every library (the home screen), a user's own libraries (their
/// rustpiped subscriptions) give at most two videos, the most recently
/// played; a library's own list keeps them all, and others' lists are
/// not touched.
#[foxden_test_database::test]
async fn own_libraries_give_the_home_resume_list_two_videos(pool: PgPool) {
    let f = common::fixture(pool).await;
    let admin = f.users[0];
    for (movie, played) in [
        (&f.heat, "2024-01-01T00:00:00Z"),
        (&f.alien, "2024-02-01T00:00:00Z"),
        (&f.bluey, "2024-03-01T00:00:00Z"),
    ] {
        let uri = format!("/UserItems/{}/UserData", movie.id);
        let update = json!({"PlaybackPositionTicks": 10, "LastPlayedDate": played});
        common::user_data(&f, "admin-token", &uri, Some(&update)).await;
    }
    sqlx::query("UPDATE libraries SET owner_id = $1 WHERE id = ANY($2)")
        .bind(admin)
        .bind(vec![f.movies.id.as_uuid(), f.kids.id.as_uuid()])
        .execute(f.database.pool())
        .await
        .expect("owned");
    let resume = common::list(&f, "admin-token", "/UserItems/Resume").await;
    assert_eq!(
        common::names(&resume),
        ["Bluey", "Alien"],
        "the two played last"
    );
    assert_eq!(resume["TotalRecordCount"], 2);
    let in_movies = common::list(
        &f,
        "admin-token",
        &format!("/UserItems/Resume?parentId={}", f.movies.id),
    )
    .await;
    assert_eq!(
        common::names(&in_movies),
        ["Alien", "Heat"],
        "the library's own list keeps them all"
    );
}
