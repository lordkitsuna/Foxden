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

#[cfg(test)]
mod tests {
    use super::to_utf8;

    fn text(bytes: Vec<u8>) -> String {
        String::from_utf8(to_utf8(bytes)).expect("UTF-8")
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
        assert_eq!(to_utf8(utf8.clone()), utf8);
        let latin = b"1\n00:00:01,000 --> 00:00:02,000\nC'\xE9tait l'\xE9t\xE9, tr\xE8s chaud \xE0 la for\xEAt.\n".to_vec();
        assert!(
            text(latin).contains("C'était l'été, très chaud à la forêt."),
            "windows-1252"
        );
        let cyrillic = "Привет, как дела? Всё хорошо, спасибо.";
        let (encoded, _, _) = encoding_rs::WINDOWS_1251.encode(cyrillic);
        assert_eq!(text(encoded.into_owned()), cyrillic, "windows-1251");
    }
}
