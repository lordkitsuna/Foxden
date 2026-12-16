//! The web client's metadata editor (`/web/item/{id}/edit`, P23.5a):
//! administrators only, showing the item's fields and saving them
//! through `POST /Items/{id}`.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::web_pages;
use crate::web_pages::Fixture;

/// erin's cookies, made an administrator when `admin`.
pub(crate) async fn signed_in(f: &Fixture, pool: &PgPool, admin: bool) -> String {
    sqlx::query("UPDATE users SET is_administrator = $1 WHERE username = 'erin'")
        .bind(admin)
        .execute(pool)
        .await
        .expect("administrator");
    let response = web_pages::send(
        f,
        "POST",
        "/web/login",
        None,
        Some("username=erin&password=secret"),
    )
    .await;
    web_pages::cookies(&response, "/web").join("; ")
}

#[foxden_test_database::test]
async fn administrators_edit_an_items_metadata(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    // The fixture's credits name person ids of another data folder than
    // the server's, which a save cannot keep (docs/pitfalls.md).
    sqlx::query("DELETE FROM people")
        .execute(&pool)
        .await
        .expect("no credits");
    let cookie = signed_in(&f, &pool, true).await;
    let id = f.heat.as_uuid().simple().to_string();
    let item_page = web_pages::page_text(&f, &cookie, &format!("/web/item/{id}")).await;
    assert!(
        item_page.contains(&format!("web/item/{id}/edit")),
        "a link to the editor"
    );
    let uri = format!("/web/item/{id}/edit");
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("name=\"Name\" value=\"Heat\""), "{page}");
    assert!(page.contains("A heist goes wrong."), "the overview");
    assert!(
        page.contains("name=\"CriticRating\""),
        "movies have critic ratings"
    );
    assert!(
        !page.contains("name=\"IndexNumber\""),
        "movies have no number"
    );
    assert!(
        page.contains("name=\"LockedFields\" value=\"Cast\" checked"),
        "{page}"
    );
    let form = "Name=Heat+%281995%29&OriginalTitle=&ForcedSortName=&DateCreated=2020-01-02\
                &CommunityRating=8.3&CriticRating=&Taglines=&Overview=A+new+story.\
                &PremiereDate=1995-12-15&ProductionYear=1995&OfficialRating=&CustomRating=\
                &AspectRatio=&Genres=Crime%0D%0ADrama&Studios=Warner+Bros.&Tags=\
                &PreferredMetadataLanguage=&PreferredMetadataCountryCode=&LockData=true\
                &LockedFields=Name&LockedFields=Overview&LockedFields=Genres\
                &LockedFields=OfficialRating&LockedFields=ProductionLocations\
                &LockedFields=Studios&LockedFields=Tags&ProviderId.Imdb=tt0113277";
    let saved = web_pages::send(&f, "POST", &uri, Some(&cookie), Some(form)).await;
    assert_eq!(saved.status(), StatusCode::SEE_OTHER);
    assert!(web_pages::location(&saved).ends_with("/edit?saved=1"));
    let item = web_pages::api_json(&f, &cookie, &format!("/Items/{id}")).await;
    assert_eq!(item["Name"], "Heat (1995)");
    assert_eq!(item["Overview"], "A new story.");
    assert_eq!(item["CommunityRating"], 8.3);
    assert_eq!(item["Genres"], serde_json::json!(["Crime", "Drama"]));
    assert_eq!(item["Studios"][0]["Name"], "Warner Bros.");
    assert!(
        item["PremiereDate"]
            .as_str()
            .is_some_and(|date| date.starts_with("1995-12-15"))
    );
    assert!(
        item["DateCreated"]
            .as_str()
            .is_some_and(|date| date.starts_with("2020-01-02"))
    );
    assert_eq!(item["LockData"], true);
    assert_eq!(
        item["LockedFields"],
        serde_json::json!(["Cast"]),
        "People unticked"
    );
    assert_eq!(item["ProviderIds"]["Imdb"], "tt0113277");
}

#[foxden_test_database::test]
async fn other_users_may_not_edit(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    let cookie = signed_in(&f, &pool, false).await;
    let id = f.heat.as_uuid().simple().to_string();
    let item_page = web_pages::page_text(&f, &cookie, &format!("/web/item/{id}")).await;
    assert!(!item_page.contains("/edit\""), "no link");
    let uri = format!("/web/item/{id}/edit");
    let page = web_pages::send(&f, "GET", &uri, Some(&cookie), None).await;
    assert_eq!(page.status(), StatusCode::FORBIDDEN);
    let saved = web_pages::send(&f, "POST", &uri, Some(&cookie), Some("Name=Mine")).await;
    assert_eq!(saved.status(), StatusCode::FORBIDDEN);
}

/// Posts the editor's `form`, which must be saved.
async fn save(f: &Fixture, cookie: &str, uri: &str, form: &str) {
    let saved = web_pages::send(f, "POST", uri, Some(cookie), Some(form)).await;
    assert_eq!(saved.status(), StatusCode::SEE_OTHER, "{form}");
}

/// The item's credits as `(name, kind, role)`.
async fn credits(f: &Fixture, cookie: &str, id: &str) -> Vec<(String, String, String)> {
    let item = web_pages::api_json(f, cookie, &format!("/Items/{id}")).await;
    let mut credits = Vec::new();
    for person in item["People"].as_array().into_iter().flatten() {
        let part = |key: &str| person[key].as_str().unwrap_or_default().to_owned();
        credits.push((part("Name"), part("Type"), part("Role")));
    }
    credits
}

#[foxden_test_database::test]
async fn people_are_added_edited_and_removed(pool: PgPool) {
    let f = web_pages::fixture(pool.clone()).await;
    // The fixture's credits name person ids of another data folder than
    // the server's; these are added through the editor instead.
    sqlx::query("DELETE FROM people")
        .execute(&pool)
        .await
        .expect("no credits");
    let cookie = signed_in(&f, &pool, true).await;
    let id = f.heat.as_uuid().simple().to_string();
    let uri = format!("/web/item/{id}/edit");
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(page.contains("name=\"People.0.Name\""), "an empty row");
    assert!(!page.contains("People.0.Remove"), "nothing to remove");
    save(
        &f,
        &cookie,
        &uri,
        "People.0.Name=Al+Pacino&People.0.Type=Actor&People.0.Role=Vincent+Hanna",
    )
    .await;
    let pacino = (
        "Al Pacino".to_owned(),
        "Actor".to_owned(),
        "Lt. Hanna".to_owned(),
    );
    let mann = (
        "Michael Mann".to_owned(),
        "Director".to_owned(),
        String::new(),
    );
    assert_eq!(
        credits(&f, &cookie, &id).await,
        [(
            "Al Pacino".to_owned(),
            "Actor".to_owned(),
            "Vincent Hanna".to_owned()
        )]
    );
    save(
        &f,
        &cookie,
        &uri,
        "People.0.Name=Al+Pacino&People.0.Type=Actor&People.0.Role=Lt.+Hanna\
         &People.1.Name=Michael+Mann&People.1.Type=Director&People.1.Role=",
    )
    .await;
    assert_eq!(credits(&f, &cookie, &id).await, [pacino, mann.clone()]);
    let page = web_pages::page_text(&f, &cookie, &uri).await;
    assert!(
        page.contains("name=\"People.1.Name\" value=\"Michael Mann\""),
        "{page}"
    );
    assert!(page.contains("People.0.Remove"), "a box removing the first");
    save(
        &f,
        &cookie,
        &uri,
        "People.0.Name=Al+Pacino&People.0.Type=Actor&People.0.Role=&People.0.Remove=true\
         &People.1.Name=Michael+Mann&People.1.Type=Director&People.1.Role=\
         &People.2.Name=&People.2.Type=Actor&People.2.Role=",
    )
    .await;
    assert_eq!(credits(&f, &cookie, &id).await, [mann]);
}
