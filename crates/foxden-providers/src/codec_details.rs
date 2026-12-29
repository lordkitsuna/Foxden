//! `CodecDetails`: the profile, level and bit depth an RFC 6381 codec
//! string (`avc1.64002A`, `hvc1.2.4.L153.B0`, `av01.0.08M.10`,
//! `vp09.00.40.08`) names, described the way probing a file would
//! (`High`, level 42). A remote video is not probed: without them the
//! server cannot copy it (a client's playlist names a copy's codec by its
//! level) nor judge its profile.

/// What a codec string says beyond the codec.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CodecDetails {
    /// As ffprobe names it (`High`, `Main 10`).
    pub profile: Option<String>,
    /// As ffprobe gives it: H.264 ten times the level (42), HEVC thirty
    /// times (153), AV1 the level index (8).
    pub level: Option<f64>,
    pub bit_depth: Option<i32>,
}

impl CodecDetails {
    /// The details of `codecs`' first entry; nothing for codecs it does
    /// not know.
    #[must_use]
    pub fn from_codecs(codecs: &str) -> Self {
        let first = codecs.split(',').next().unwrap_or_default().trim();
        let mut parts = first.split('.');
        let kind = parts.next().unwrap_or_default().to_ascii_lowercase();
        let rest: Vec<&str> = parts.collect();
        match kind.as_str() {
            "avc1" | "avc3" => h264(&rest),
            "hvc1" | "hev1" => hevc(&rest),
            "av01" => av1(&rest),
            "vp09" => vp9(&rest),
            _ => Self::default(),
        }
    }
}

/// `avc1.PPCCLL`: profile_idc, constraint flags and level_idc in hex.
fn h264(parts: &[&str]) -> CodecDetails {
    let Some(code) = parts.first().filter(|code| code.len() == 6) else {
        return CodecDetails::default();
    };
    let byte = |at: usize| u8::from_str_radix(code.get(at..at + 2)?, 16).ok();
    let (Some(profile), Some(constraints), Some(level)) = (byte(0), byte(2), byte(4)) else {
        return CodecDetails::default();
    };
    let (name, bit_depth) = match profile {
        66 if constraints & 0x40 != 0 => ("Constrained Baseline", 8),
        66 => ("Baseline", 8),
        77 => ("Main", 8),
        88 => ("Extended", 8),
        100 => ("High", 8),
        110 => ("High 10", 10),
        122 => ("High 4:2:2", 10),
        244 => ("High 4:4:4 Predictive", 10),
        _ => {
            return CodecDetails {
                level: Some(f64::from(level)),
                ..CodecDetails::default()
            };
        }
    };
    CodecDetails {
        profile: Some(name.to_owned()),
        level: Some(f64::from(level)),
        bit_depth: Some(bit_depth),
    }
}

/// `hvc1.P.C.TLLL...`: the profile (a space letter before it), its
/// compatibility flags, then the tier and level.
fn hevc(parts: &[&str]) -> CodecDetails {
    let profile = parts
        .first()
        .map(|profile| {
            profile.trim_start_matches(|character: char| character.is_ascii_alphabetic())
        })
        .and_then(|profile| profile.parse::<u8>().ok());
    let (name, bit_depth) = match profile {
        Some(1) => (Some("Main"), Some(8)),
        Some(2) => (Some("Main 10"), Some(10)),
        _ => (None, None),
    };
    let level = parts
        .get(2)
        .and_then(|tier| tier.strip_prefix(['L', 'H']))
        .and_then(|level| level.parse::<u16>().ok())
        .map(f64::from);
    CodecDetails {
        profile: name.map(str::to_owned),
        level,
        bit_depth,
    }
}

/// `av01.P.LLT.DD`: profile, level index and tier, bit depth.
fn av1(parts: &[&str]) -> CodecDetails {
    let profile = match parts.first().and_then(|profile| profile.parse::<u8>().ok()) {
        Some(0) => Some("Main"),
        Some(1) => Some("High"),
        Some(2) => Some("Professional"),
        _ => None,
    };
    let level = parts
        .get(1)
        .and_then(|level| level.get(..2))
        .and_then(|level| level.parse::<u8>().ok())
        .map(f64::from);
    let bit_depth = parts.get(2).and_then(|depth| depth.parse::<i32>().ok());
    CodecDetails {
        profile: profile.map(str::to_owned),
        level,
        bit_depth,
    }
}

/// `vp09.PP.LL.DD`: profile, level, bit depth.
fn vp9(parts: &[&str]) -> CodecDetails {
    let profile = parts
        .first()
        .and_then(|profile| profile.parse::<u8>().ok())
        .map(|profile| format!("Profile {profile}"));
    let bit_depth = parts.get(2).and_then(|depth| depth.parse::<i32>().ok());
    CodecDetails {
        profile,
        level: None,
        bit_depth,
    }
}

#[cfg(test)]
mod tests {
    use super::CodecDetails;

    fn details(profile: Option<&str>, level: Option<f64>, bit_depth: Option<i32>) -> CodecDetails {
        CodecDetails {
            profile: profile.map(str::to_owned),
            level,
            bit_depth,
        }
    }

    #[test]
    fn codec_strings_give_profile_level_and_depth_as_probing_names_them() {
        let cases = [
            ("avc1.64002A", details(Some("High"), Some(42.0), Some(8))),
            ("avc1.4d401f", details(Some("Main"), Some(31.0), Some(8))),
            (
                "avc1.42E01E, mp4a.40.2",
                details(Some("Constrained Baseline"), Some(30.0), Some(8)),
            ),
            (
                "avc1.42001E",
                details(Some("Baseline"), Some(30.0), Some(8)),
            ),
            (
                "hvc1.2.4.L153.B0",
                details(Some("Main 10"), Some(153.0), Some(10)),
            ),
            (
                "hev1.1.6.H120.90",
                details(Some("Main"), Some(120.0), Some(8)),
            ),
            ("av01.0.08M.08", details(Some("Main"), Some(8.0), Some(8))),
            (
                "av01.0.12M.10.0.110.09.16.09.0",
                details(Some("Main"), Some(12.0), Some(10)),
            ),
            ("vp09.02.40.10", details(Some("Profile 2"), None, Some(10))),
        ];
        for (codecs, expected) in cases {
            assert_eq!(CodecDetails::from_codecs(codecs), expected, "{codecs}");
        }
    }

    #[test]
    fn strings_it_does_not_know_give_nothing() {
        for codecs in ["mp4a.40.2", "opus", "avc1", "avc1.6400", "avc1.zz002A", ""] {
            assert_eq!(
                CodecDetails::from_codecs(codecs),
                CodecDetails::default(),
                "{codecs}"
            );
        }
    }
}
