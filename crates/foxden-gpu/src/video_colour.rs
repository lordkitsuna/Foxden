//! `VideoColour`: how a video's samples map to colours.

/// ITU-T H.273 `colour_primaries`: 1 BT.709, 5 BT.601 625-line, 6 BT.601
/// 525-line, 9 BT.2020; 2 unspecified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColourPrimaries(pub u8);

/// ITU-T H.273 `transfer_characteristics`: 1, 6, 14 and 15 BT.709
/// (shown with BT.1886), 13 sRGB, 16 PQ, 18 HLG; 2 unspecified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferCharacteristics(pub u8);

/// ITU-T H.273 `matrix_coefficients`: 1 BT.709, 5 and 6 BT.601, 7 SMPTE
/// 240M, 9 BT.2020 non-constant luminance; 2 unspecified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatrixCoefficients(pub u8);

/// The colour description of a video stream, as H.264 and HEVC VUI and
/// AV1's colour config give it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoColour {
    pub primaries: ColourPrimaries,
    pub transfer: TransferCharacteristics,
    pub matrix: MatrixCoefficients,
    /// Full range (0-255) instead of limited (16-235).
    pub full_range: bool,
}

impl VideoColour {
    /// Nothing specified, limited range: libplacebo guesses from the size.
    pub const UNSPECIFIED: Self = Self {
        primaries: ColourPrimaries(2),
        transfer: TransferCharacteristics(2),
        matrix: MatrixCoefficients(2),
        full_range: false,
    };

    /// HD video: BT.709 throughout, limited range.
    pub const BT709: Self = Self {
        primaries: ColourPrimaries(1),
        transfer: TransferCharacteristics(1),
        matrix: MatrixCoefficients(1),
        full_range: false,
    };

    /// SD video (525-line): BT.601, limited range.
    pub const BT601: Self = Self {
        primaries: ColourPrimaries(6),
        transfer: TransferCharacteristics(6),
        matrix: MatrixCoefficients(6),
        full_range: false,
    };
}
