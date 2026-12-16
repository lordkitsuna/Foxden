//! `ColourCodes`: a stream's colour description as the numeric codes of
//! ITU-T H.273 that `colr` and `vpcC` carry, from ffprobe's names.

use foxden_probe::StreamInfo;

/// H.273 "unspecified".
pub const UNSPECIFIED: u16 = 2;

/// `color_primaries` names and their codes.
const PRIMARIES: &[(&str, u16)] = &[
    ("bt709", 1),
    ("bt470m", 4),
    ("bt470bg", 5),
    ("smpte170m", 6),
    ("smpte240m", 7),
    ("film", 8),
    ("bt2020", 9),
    ("smpte428", 10),
    ("smpte431", 11),
    ("smpte432", 12),
    ("ebu3213", 22),
];

/// `color_transfer` names and their codes.
const TRANSFERS: &[(&str, u16)] = &[
    ("bt709", 1),
    ("gamma22", 4),
    ("gamma28", 5),
    ("smpte170m", 6),
    ("smpte240m", 7),
    ("linear", 8),
    ("log100", 9),
    ("log316", 10),
    ("iec61966-2-4", 11),
    ("bt1361e", 12),
    ("iec61966-2-1", 13),
    ("bt2020-10", 14),
    ("bt2020-12", 15),
    ("smpte2084", 16),
    ("smpte428", 17),
    ("arib-std-b67", 18),
];

/// `color_space` names and their codes.
const MATRICES: &[(&str, u16)] = &[
    ("gbr", 0),
    ("bt709", 1),
    ("fcc", 4),
    ("bt470bg", 5),
    ("smpte170m", 6),
    ("smpte240m", 7),
    ("ycgco", 8),
    ("bt2020nc", 9),
    ("bt2020c", 10),
    ("smpte2085", 11),
    ("chroma-derived-nc", 12),
    ("chroma-derived-c", 13),
    ("ictcp", 14),
];

/// A stream's colour codes; unknown names are "unspecified".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColourCodes {
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    pub full_range: bool,
}

impl ColourCodes {
    /// The codes for `stream`'s colour names.
    #[must_use]
    pub fn from_stream(stream: &StreamInfo) -> Self {
        Self {
            primaries: code(PRIMARIES, stream.color_primaries.as_deref()),
            transfer: code(TRANSFERS, stream.color_transfer.as_deref()),
            matrix: code(MATRICES, stream.color_space.as_deref()),
            full_range: stream.color_range.as_deref() == Some("pc"),
        }
    }

    /// All three codes are known (ffmpeg writes `colr` only then).
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.primaries != UNSPECIFIED && self.transfer != UNSPECIFIED && self.matrix != UNSPECIFIED
    }
}

fn code(table: &[(&str, u16)], name: Option<&str>) -> u16 {
    let Some(name) = name else {
        return UNSPECIFIED;
    };
    table
        .iter()
        .find(|(known, _)| *known == name)
        .map_or(UNSPECIFIED, |(_, code)| *code)
}

#[cfg(test)]
mod tests {
    use foxden_probe::StreamInfo;

    use super::ColourCodes;

    #[test]
    fn hdr10_names_become_codes() {
        let stream = StreamInfo {
            color_primaries: Some("bt2020".to_owned()),
            color_transfer: Some("smpte2084".to_owned()),
            color_space: Some("bt2020nc".to_owned()),
            color_range: Some("tv".to_owned()),
            ..StreamInfo::default()
        };
        let codes = ColourCodes::from_stream(&stream);
        assert_eq!((codes.primaries, codes.transfer, codes.matrix), (9, 16, 9));
        assert!(codes.is_complete() && !codes.full_range, "{codes:?}");
        assert!(
            !ColourCodes::from_stream(&StreamInfo::default()).is_complete(),
            "nothing known"
        );
    }
}
