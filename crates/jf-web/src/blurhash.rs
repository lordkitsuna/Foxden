//! `average_colour`: a blurhash's average colour (its DC component, stored
//! as sRGB in characters 2 to 5), painted behind a card until its image
//! loads. Decoding the whole hash would cost a script or an image per
//! card; the colour costs a few bytes of CSS.

/// The blurhash alphabet (base 83).
const ALPHABET: &[u8] =
    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";

/// `#rrggbb` for a valid hash.
pub fn average_colour(hash: &str) -> Option<String> {
    let digits = hash.as_bytes().get(2..6)?;
    let mut value: u32 = 0;
    for digit in digits {
        let position = ALPHABET.iter().position(|known| known == digit)?;
        value = value * 83 + u32::try_from(position).ok()?;
    }
    (value <= 0x00ff_ffff).then(|| format!("#{value:06x}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dc_component_is_the_average() {
        // The blurhash README's example: characters 2..6 ("HV6n") are
        // 0x979695 in base 83.
        assert_eq!(
            average_colour("LEHV6nWB2yk8pyo0adR*.7kCMdnj").as_deref(),
            Some("#979695")
        );
        assert_eq!(average_colour("00000000").as_deref(), Some("#000000"));
        assert_eq!(average_colour("L"), None, "too short");
        assert_eq!(average_colour("LE\"V6nWB"), None, "not base 83");
    }
}
