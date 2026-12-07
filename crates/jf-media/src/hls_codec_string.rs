//! RFC 6381 codec strings for HLS master playlists
//! (`HlsCodecStringHelpers`). H.264 High 10, High 4:2:2 and High 4:4:4
//! get their own profile codes where Jellyfin falls back to constrained
//! baseline (ADR 0012: a corrected value in the same shape).

/// MP3 (`mp4a.40.34`).
pub const MP3: &str = "mp4a.40.34";
pub const AC3: &str = "ac-3";
pub const EAC3: &str = "ec-3";
pub const FLAC: &str = "fLaC";
pub const ALAC: &str = "alac";
pub const OPUS: &str = "Opus";

/// VP9 levels by picture size alone, up to level 3.1.
const SMALL_LEVELS: [(i64, &str); 6] = [
    (36_864, "10"),
    (73_728, "11"),
    (122_880, "20"),
    (245_760, "21"),
    (552_960, "30"),
    (983_040, "31"),
];

/// `GetAACString`: HE-AAC or (by default) AAC-LC.
#[must_use]
pub fn aac(profile: Option<&str>) -> &'static str {
    if profile.is_some_and(|profile| profile.eq_ignore_ascii_case("HE")) {
        "mp4a.40.5"
    } else {
        "mp4a.40.2"
    }
}

/// `GetH264String`: profile code and level in hex.
#[must_use]
pub fn h264(profile: Option<&str>, level: i32) -> String {
    let normalized = profile
        .unwrap_or_default()
        .replace(' ', "")
        .to_ascii_lowercase();
    let code = match normalized.as_str() {
        "high" => "6400",
        "main" => "4D40",
        "baseline" => "42E0",
        "high10" => "6E00",
        "high4:2:2" | "high422" => "7A00",
        "high4:4:4predictive" | "high444" => "F400",
        _ => "4240",
    };
    format!("avc1.{code}{level:02X}")
}

/// `GetH265String`: Main or Main 10, level as stored (30 times the
/// level number).
#[must_use]
pub fn h265(profile: Option<&str>, level: i32) -> String {
    let main10 = profile.is_some_and(|profile| {
        profile.eq_ignore_ascii_case("main10") || profile.eq_ignore_ascii_case("main 10")
    });
    let code = if main10 { "2.4" } else { "1.4" };
    format!("hvc1.{code}.L{level}.B0")
}

/// `GetVp9String`: profile from the pixel format, level from the
/// picture size and luma sample rate, bit depth.
#[must_use]
pub fn vp9(width: i32, height: i32, pixel_format: &str, framerate: f32, bit_depth: i32) -> String {
    let profile = match pixel_format {
        "yuv422p" | "yuv444p" => "01",
        "yuv420p10le" | "yuv420p12le" => "02",
        "yuv422p10le" | "yuv422p12le" | "yuv444p10le" | "yuv444p12le" => "03",
        _ => "00",
    };
    let picture = i64::from(width) * i64::from(height);
    #[expect(
        clippy::cast_precision_loss,
        reason = "C# multiplies an int by a float the same way"
    )]
    let sample_rate = f64::from(picture as f32 * framerate);
    let level = if picture <= 0 {
        "00"
    } else if let Some((_, level)) = SMALL_LEVELS.iter().find(|(limit, _)| picture <= *limit) {
        level
    } else if picture <= 2_228_224 {
        if sample_rate <= 83_558_400.0 {
            "40"
        } else {
            "41"
        }
    } else if picture <= 8_912_896 {
        if sample_rate <= 311_951_360.0 {
            "50"
        } else if sample_rate <= 588_251_136.0 {
            "51"
        } else {
            "52"
        }
    } else if picture <= 35_651_584 {
        if sample_rate <= 1_176_502_272.0 {
            "60"
        } else if sample_rate <= 4_706_009_088.0 {
            "61"
        } else {
            "62"
        }
    } else {
        "00"
    };
    format!("vp09.{profile}.{level}.{:02}", standard_depth(bit_depth))
}

/// `GetAv1String`: profile, level (19, level 6.3, when out of range),
/// tier and bit depth.
#[must_use]
pub fn av1(profile: Option<&str>, level: i32, high_tier: bool, bit_depth: i32) -> String {
    let code = match profile.map(str::to_ascii_lowercase).as_deref() {
        Some("high") => 1,
        Some("professional") => 2,
        _ => 0,
    };
    let level = if level <= 0 || level > 31 { 19 } else { level };
    let tier = if high_tier { 'H' } else { 'M' };
    format!(
        "av01.{code}.{level:02}{tier}.{:02}",
        standard_depth(bit_depth)
    )
}

/// 8, 10 or 12; anything else counts as 8.
fn standard_depth(bit_depth: i32) -> i32 {
    if matches!(bit_depth, 8 | 10 | 12) {
        bit_depth
    } else {
        8
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn video_strings() {
        assert_eq!(super::h264(Some("High"), 41), "avc1.640029");
        assert_eq!(super::h264(Some("Main"), 30), "avc1.4D401E");
        assert_eq!(super::h264(Some("Constrained Baseline"), 30), "avc1.42401E");
        assert_eq!(
            super::h264(Some("High 10"), 51),
            "avc1.6E0033",
            "corrected from 4240"
        );
        assert_eq!(super::h265(Some("Main 10"), 153), "hvc1.2.4.L153.B0");
        assert_eq!(super::h265(Some("Main"), 120), "hvc1.1.4.L120.B0");
        assert_eq!(super::av1(Some("Main"), 8, false, 10), "av01.0.08M.10");
        assert_eq!(super::av1(None, 0, false, 9), "av01.0.19M.08");
        assert_eq!(
            super::vp9(1920, 1080, "yuv420p10le", 23.976, 10),
            "vp09.02.40.10"
        );
        assert_eq!(super::vp9(3840, 2160, "yuv420p", 60.0, 8), "vp09.00.51.08");
    }

    #[test]
    fn audio_strings() {
        assert_eq!(super::aac(Some("he")), "mp4a.40.5");
        assert_eq!(super::aac(None), "mp4a.40.2");
    }
}
