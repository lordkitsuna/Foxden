//! `WebUtility.HtmlDecode`: `&name;` for the HTML 4 entities and
//! `&#123;`/`&#x7B;` character references; anything else stays as it is.

use crate::subtitles::html_entities_table::HTML_ENTITIES;

/// `text` with its character references decoded.
#[must_use]
pub fn html_decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        decoded.push_str(&rest[..at]);
        let candidate = &rest[at..];
        // A name never holds `&`: the search ends at the next one, so text
        // of many `&` and no `;` is read once, not once per `&`.
        let end = candidate[1..]
            .find([';', '&'])
            .map(|end| end + 1)
            .filter(|end| candidate.as_bytes()[*end] == b';');
        match end.and_then(|end| Some((reference(&candidate[1..end])?, end))) {
            Some((decoded_char, end)) => {
                decoded.push(decoded_char);
                rest = &candidate[end + 1..];
            }
            None => {
                decoded.push('&');
                rest = &candidate[1..];
            }
        }
    }
    decoded.push_str(rest);
    decoded
}

/// The character a reference's name (between `&` and `;`) stands for.
fn reference(name: &str) -> Option<char> {
    if let Some(number) = name.strip_prefix('#') {
        let value = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => number.parse::<u32>().ok()?,
        };
        return char::from_u32(value);
    }
    HTML_ENTITIES
        .binary_search_by(|(known, _)| (*known).cmp(name))
        .ok()
        .map(|position| HTML_ENTITIES[position].1)
}

#[cfg(test)]
mod tests {

    #[test]
    fn references() {
        assert_eq!(
            super::html_decode("a &amp; b &lt;i&gt; &eacute;&#233;&#xE9; &apos;"),
            "a & b <i> ééé '"
        );
        assert_eq!(super::html_decode("&nope; & &#xZZ;"), "&nope; & &#xZZ;");
    }

    #[test]
    fn many_ampersands_are_read_once() {
        let text = "&".repeat(200_000);
        assert_eq!(super::html_decode(&text), text);
        assert_eq!(super::html_decode("&&amp;&#65;&x"), "&&A&x");
    }
}
