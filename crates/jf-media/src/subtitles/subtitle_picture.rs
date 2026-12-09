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

/// A decoded subtitle: the bitmaps shown from `pts` until the next
/// picture (none: the screen is cleared).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitlePicture {
    /// When it shows, in the packets' time base.
    pub pts: Option<i64>,
    /// The canvas the bitmaps are placed on (the video size the stream
    /// was authored for).
    pub canvas_width: u32,
    /// See `canvas_width`.
    pub canvas_height: u32,
    /// In drawing order.
    pub bitmaps: Vec<SubtitleBitmap>,
}
