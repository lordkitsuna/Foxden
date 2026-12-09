//! `SubtitlePicture`: what a picture subtitle (PGS, VobSub) shows from
//! its time until the next one, as RGBA bitmaps on its canvas.

/// One bitmap of a picture subtitle, placed on the canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleBitmap {
    /// The left edge on the canvas.
    pub x: u32,
    /// The top edge on the canvas.
    pub y: u32,
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// `width * height` pixels, row by row, as R, G, B and straight
    /// (not premultiplied) alpha.
    pub rgba: Vec<u8>,
    /// Shown even when only forced subtitles are wanted.
    pub forced: bool,
}

/// A decoded subtitle as ffmpeg's `AVSubtitle`: the bitmaps shown from
/// `pts` plus `start_ms` until `pts` plus `end_ms` or the next picture,
/// whichever comes first (no bitmaps: the screen is cleared).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitlePicture {
    /// The packet's time, in the packets' time base.
    pub pts: Option<i64>,
    /// Milliseconds after `pts` it shows (`start_display_time`).
    pub start_ms: u32,
    /// Milliseconds after `pts` it goes (`end_display_time`): `u32::MAX`
    /// when only the next picture ends it (PGS). A 0 the decoder leaves
    /// is replaced by the packet's duration by the caller, as ffmpeg's
    /// `avcodec_decode_subtitle2` does; a 0 that stays ends it at once.
    pub end_ms: u32,
    /// The canvas the bitmaps are placed on (the video size the stream
    /// was authored for).
    pub canvas_width: u32,
    /// See `canvas_width`.
    pub canvas_height: u32,
    /// In drawing order.
    pub bitmaps: Vec<SubtitleBitmap>,
}
