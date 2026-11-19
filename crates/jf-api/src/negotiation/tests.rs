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
