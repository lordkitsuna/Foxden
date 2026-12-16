//! `to_utf8`: a sidecar subtitle file as UTF-8, for
//! `SubtitleEncoder.GetSubtitleStream`, which runs a character set
//! detector on every external text subtitle and re-encodes it to UTF-8.
//! Jellyfin uses UTF.Unknown (a port of Mozilla's universalchardet); we
//! use chardetng, Mozilla's current detector, with encoding_rs (ADR 0022):
//! a byte order mark decides first, valid UTF-8 stays as it is, anything
//! else is decoded from the guessed legacy encoding.

use chardetng::EncodingDetector;
use chardetng::Iso2022JpDetection;
use chardetng::Utf8Detection;
use encoding_rs::Encoding;

/// `bytes` as UTF-8 without a byte order mark (unchanged when they are
/// valid UTF-8 already without one).
#[must_use]
pub fn to_utf8(bytes: Vec<u8>) -> Vec<u8> {
    if let Some((encoding, mark)) = Encoding::for_bom(&bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[mark..]);
        return text.into_owned().into_bytes();
    }
    if std::str::from_utf8(&bytes).is_ok() {
        return bytes;
    }
    let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
    detector.feed(&bytes, true);
    let encoding = detector.guess(None, Utf8Detection::Allow);
    let (text, _) = encoding.decode_without_bom_handling(&bytes);
    text.into_owned().into_bytes()
}

/// `GetSubtitleFileCharacterSet`: the character set of a text subtitle
/// file, named for ffmpeg's `charenc` (iconv): a byte order mark decides,
/// valid UTF-8 is `UTF-8`, else chardetng's guess. UTF-16 gives none for
/// `.ass`, `.ssa` and `.srt` files (ffmpeg converts those itself), as in
/// Jellyfin.
#[must_use]
pub fn character_set(bytes: &[u8], extension: &str) -> Option<&'static str> {
    let encoding = match Encoding::for_bom(bytes) {
        Some((encoding, _)) => encoding,
        None if std::str::from_utf8(bytes).is_ok() => encoding_rs::UTF_8,
        None => {
            let mut detector = EncodingDetector::new(Iso2022JpDetection::Deny);
            detector.feed(bytes, true);
            detector.guess(None, Utf8Detection::Allow)
        }
    };
    let utf16 = encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE;
    let converted_by_ffmpeg = ["ass", "ssa", "srt"].contains(&extension);
    if utf16 && converted_by_ffmpeg {
        return None;
    }
    // WHATWG names iconv spells differently.
    Some(match encoding.name() {
        "ISO-8859-8-I" => "ISO-8859-8",
        "x-mac-cyrillic" => "MAC-CYRILLIC",
        "x-user-defined" => return None,
        name => name,
    })
}

#[cfg(test)]
mod tests {

    fn text(bytes: Vec<u8>) -> String {
        String::from_utf8(super::to_utf8(bytes)).expect("UTF-8")
    }

    #[test]
    fn byte_order_marks_decide() {
        let mut utf16 = vec![0xFF, 0xFE];
        for unit in "1\r\nHallo Grüße".encode_utf16() {
            utf16.extend(unit.to_le_bytes());
        }
        assert_eq!(text(utf16), "1\r\nHallo Grüße");
        assert_eq!(
            text(b"\xEF\xBB\xBFplain".to_vec()),
            "plain",
            "the mark is dropped"
        );
    }

    #[test]
    fn utf8_stays_and_legacy_text_is_decoded() {
        let utf8 = "Ça va très bien".as_bytes().to_vec();
        assert_eq!(super::to_utf8(utf8.clone()), utf8);
        let latin = b"1\n00:00:01,000 --> 00:00:02,000\nC'\xE9tait l'\xE9t\xE9, tr\xE8s chaud \xE0 la for\xEAt.\n".to_vec();
        assert!(
            text(latin).contains("C'était l'été, très chaud à la forêt."),
            "windows-1252"
        );
        let cyrillic = "Привет, как дела? Всё хорошо, спасибо.";
        let (encoded, _, _) = encoding_rs::WINDOWS_1251.encode(cyrillic);
        assert_eq!(text(encoded.into_owned()), cyrillic, "windows-1251");
    }

    #[test]
    fn character_sets_for_charenc() {
        assert_eq!(
            super::character_set("Ça va".as_bytes(), "srt"),
            Some("UTF-8")
        );
        let latin = b"1\n00:00:01,000 --> 00:00:02,000\nC'\xE9tait l'\xE9t\xE9, tr\xE8s chaud \xE0 la for\xEAt.\n";
        assert_eq!(super::character_set(latin, "srt"), Some("windows-1252"));
        let utf16 = [0xFF, 0xFE, b'1', 0];
        assert_eq!(
            super::character_set(&utf16, "srt"),
            None,
            "ffmpeg converts UTF-16 itself"
        );
        assert_eq!(super::character_set(&utf16, "sub"), Some("UTF-16LE"));
    }
}
