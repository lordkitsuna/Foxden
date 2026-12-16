//! MP4/QuickTime track languages (`mdhd`), as ffmpeg's
//! `ff_mov_lang_to_iso639` reads them.

/// QuickTime's old Macintosh language codes 0..138, as ISO 639-2
/// (ffmpeg's `mov_mdhd_language_map`, `libavformat/isom.c`, n6.1.1); empty:
/// no mapping.
const MACINTOSH_LANGUAGES: [&str; 139] = [
    "eng", "fra", "ger", "ita", "dut", "sve", "spa", "dan", "por", "nor", "heb", "jpn", "ara",
    "fin", "gre", "ice", "mlt", "tur", "hr ", "chi", "urd", "hin", "tha", "kor", "lit", "pol",
    "hun", "est", "lav", "smi", "fo ", "per", "rus", "chi", "", "iri", "alb", "ron", "ces", "slk",
    "slv", "yid", "sr ", "mac", "bul", "ukr", "bel", "uzb", "kaz", "aze", "aze", "arm", "geo",
    "mol", "kir", "tgk", "tuk", "mon", "", "pus", "kur", "kas", "snd", "tib", "nep", "san", "mar",
    "ben", "asm", "guj", "pa ", "ori", "mal", "kan", "tam", "tel", "sin", "bur", "khm", "lao",
    "vie", "ind", "tgl", "may", "may", "amh", "tir", "orm", "som", "swa", "kin", "run", "nya",
    "mlg", "epo", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "",
    "", "", "", "", "", "", "", "", "", "", "", "", "", "wel", "baq", "cat", "lat", "que", "grn",
    "aym", "tat", "uig", "dzo", "jav",
];

/// The language of an `mdhd` code: three packed 5-bit letters (codes from
/// 0x400, except 0x7FFF "unspecified"), or a Macintosh language code.
#[must_use]
pub fn mdhd_language(code: u16) -> Option<String> {
    if code >= 0x400 && code != 0x7FFF {
        let letter = |shift: u16| char::from(0x60 + ((code >> shift) & 0x1F) as u8);
        return Some([letter(10), letter(5), letter(0)].iter().collect());
    }
    MACINTOSH_LANGUAGES
        .get(usize::from(code))
        .filter(|language| !language.is_empty())
        .map(|language| (*language).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_and_macintosh_codes() {
        assert_eq!(mdhd_language(0x55C4).as_deref(), Some("und"));
        assert_eq!(mdhd_language(0x15C7).as_deref(), Some("eng"));
        assert_eq!(
            mdhd_language(0).as_deref(),
            Some("eng"),
            "Macintosh English"
        );
        assert_eq!(mdhd_language(2).as_deref(), Some("ger"));
        assert_eq!(mdhd_language(0x7FFF), None);
        assert_eq!(mdhd_language(34), None, "Flemish has no code");
    }
}
