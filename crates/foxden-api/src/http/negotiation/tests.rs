use super::*;

fn accept(value: &'static str) -> Negotiation {
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT, HeaderValue::from_static(value));
    Negotiation::from_headers(&headers)
}

fn pick(negotiation: &Negotiation, is_string: bool) -> (Formatter, &'static str) {
    negotiation.select(is_string)
}

#[test]
fn no_accept_is_pascal_json() {
    assert_eq!(
        pick(&Negotiation::default(), false),
        (Formatter::Pascal, "application/json")
    );
    assert_eq!(
        pick(&Negotiation::default(), true),
        (Formatter::Pascal, "application/json")
    );
    assert_eq!(
        pick(&accept("*/*"), true),
        (Formatter::Pascal, "application/json")
    );
}

#[test]
fn profiles() {
    let camel = accept("application/json; profile=\"CamelCase\"");
    assert_eq!(
        pick(&camel, false),
        (Formatter::Camel, "application/json; profile=\"CamelCase\"")
    );
    let pascal = accept("application/json;profile=PascalCase");
    assert_eq!(
        pick(&pascal, false),
        (
            Formatter::Pascal,
            "application/json; profile=\"PascalCase\""
        )
    );
}

#[test]
fn browsers_get_json() {
    let browser = accept("text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8");
    assert_eq!(
        pick(&browser, false),
        (Formatter::Pascal, "application/json")
    );
}

#[test]
fn strings_can_be_plain_text() {
    assert_eq!(
        pick(&accept("text/plain"), true),
        (Formatter::PlainText, "text/plain")
    );
    assert_eq!(
        pick(&accept("text/*"), true),
        (Formatter::PlainText, "text/plain")
    );
    // Objects cannot be plain text: fall back to the first formatter.
    assert_eq!(
        pick(&accept("text/plain"), false),
        (Formatter::Pascal, "application/json")
    );
    assert_eq!(
        pick(&accept("text/json"), false),
        (Formatter::DefaultJson, "text/json")
    );
    assert_eq!(
        pick(&accept("text/css"), true),
        (Formatter::Css, "text/css")
    );
}

#[test]
fn quality_orders_ranges() {
    let prefers_text = accept("application/json;q=0.5, text/plain");
    assert_eq!(
        pick(&prefers_text, true),
        (Formatter::PlainText, "text/plain")
    );
}

#[test]
fn bodies_and_content_types() {
    let response = accept("text/plain").string("Jellyfin Server").unwrap();
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "text/plain; charset=utf-8"
    );
    let response = Negotiation::default().string("Jellyfin Server").unwrap();
    assert_eq!(
        response.headers()[header::CONTENT_TYPE],
        "application/json; charset=utf-8"
    );
}

#[test]
fn camel_case_like_dotnet() {
    for (pascal, camel) in [
        ("Id", "id"),
        ("ServerName", "serverName"),
        ("IsInNetwork", "isInNetwork"),
        ("ID", "id"),
        ("URLValue", "urlValue"),
        ("EnableIPv4", "enableIPv4"),
        ("already", "already"),
        ("A", "a"),
    ] {
        assert_eq!(camel_case(pascal), camel, "{pascal}");
    }
}

#[test]
fn camel_case_keeps_dictionary_keys() {
    let item = serde_json::json!({
        "Name": "A",
        "ImageTags": {"Primary": "t1"},
        "ProviderIds": {"Tmdb": "1", "MusicBrainzAlbum": "x"},
        "ImageBlurHashes": {"Primary": {"T1": "LEHV"}},
        "Trickplay": {"Source": {"320": {"Width": 320}}},
        "People": [{"Name": "B", "ProviderIds": {"Imdb": "nm1"}}],
        "UserData": {"PlayCount": 1},
    });
    let expected = serde_json::json!({
        "name": "A",
        "imageTags": {"Primary": "t1"},
        "providerIds": {"Tmdb": "1", "MusicBrainzAlbum": "x"},
        "imageBlurHashes": {"primary": {"T1": "LEHV"}},
        "trickplay": {"Source": {"320": {"width": 320}}},
        "people": [{"name": "B", "providerIds": {"Imdb": "nm1"}}],
        "userData": {"playCount": 1},
    });
    assert_eq!(camel_case_keys(item), expected);
}

/// `DICTIONARIES` names every dictionary property of the spec's HTTP
/// answers (`Data`, a map only in socket messages, aside).
#[test]
fn dictionaries_follow_the_spec() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../spec/jellyfin-openapi-10.11.11.json"
    );
    let text = std::fs::read_to_string(path).expect("the spec");
    let spec: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let schemas = spec["components"]["schemas"].as_object().expect("schemas");
    let mut found = std::collections::BTreeSet::new();
    for schema in schemas.values() {
        let Some(properties) = schema["properties"].as_object() else {
            continue;
        };
        for (name, property) in properties {
            let map = property.get("additionalProperties").is_some();
            let maps_inside = property["properties"].as_object().is_some_and(|inner| {
                inner
                    .values()
                    .all(|p| p.get("additionalProperties").is_some())
            });
            if (map || maps_inside) && name != "Data" {
                found.insert(name.as_str());
            }
        }
    }
    let listed: std::collections::BTreeSet<&str> =
        DICTIONARIES.iter().map(|(name, _)| *name).collect();
    assert_eq!(listed, found);
}
