//! .NET `WebUtility.UrlDecode`.

/// `+` becomes a space and `%XX` a byte; consecutive bytes are decoded as
/// UTF-8 (invalid sequences become U+FFFD); a `%` without two hex digits
/// stays as it is.
#[must_use]
pub fn url_decode(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut bytes = Vec::new();
    let mut rest = text;
    while let Some(character) = rest.chars().next() {
        let escaped = rest
            .strip_prefix('%')
            .and_then(|tail| tail.get(..2))
            .and_then(|hex| {
                u8::from_str_radix(hex, 16)
                    .ok()
                    .filter(|_| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            });
        if let Some(byte) = escaped {
            bytes.push(byte);
            rest = &rest[3..];
            continue;
        }
        flush(&mut bytes, &mut decoded);
        decoded.push(if character == '+' { ' ' } else { character });
        rest = &rest[character.len_utf8()..];
    }
    flush(&mut bytes, &mut decoded);
    decoded
}

fn flush(bytes: &mut Vec<u8>, decoded: &mut String) {
    if !bytes.is_empty() {
        decoded.push_str(&String::from_utf8_lossy(bytes));
        bytes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_like_webutility() {
        assert_eq!(url_decode("a+b%20c"), "a b c");
        assert_eq!(url_decode("H%C3%B6r"), "Hör");
        assert_eq!(url_decode("%22%Hörbücher"), "\"%Hörbücher");
        assert_eq!(url_decode("100%"), "100%");
        assert_eq!(url_decode("%C3"), "\u{fffd}");
        assert_eq!(url_decode("%+1"), "% 1");
    }
}
