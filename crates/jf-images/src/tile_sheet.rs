//! `TileSheet`: thumbnails laid out in a grid on one picture, as
//! trickplay serves them (Jellyfin's `tile` filter: row-major cells, the
//! sheet always full size, cells without a thumbnail black).

use image::ExtendedColorType;
use image::ImageEncoder;
use image::codecs::jpeg::JpegEncoder;

use crate::ImageSize;
use crate::ProcessError;

/// A sheet being filled, RGB.
#[derive(Debug, Clone)]
pub struct TileSheet {
    tile: ImageSize,
    columns: u32,
    rows: u32,
    pixels: Vec<u8>,
}

impl TileSheet {
    /// A black sheet of `columns` by `rows` cells of `tile`.
    #[must_use]
    pub fn new(tile: ImageSize, columns: u32, rows: u32) -> Self {
        let length = tile.width as usize * columns as usize * tile.height as usize * rows as usize;
        Self {
            tile,
            columns,
            rows,
            pixels: vec![0; length * 3],
        }
    }

    /// The cells on the sheet.
    #[must_use]
    pub const fn cell_count(&self) -> u32 {
        self.columns * self.rows
    }

    /// Puts `rgb` (one tile's rows) into `cell`, counted row by row.
    ///
    /// # Panics
    /// `cell` is not on the sheet or `rgb` is not one tile.
    pub fn place(&mut self, cell: u32, rgb: &[u8]) {
        assert!(cell < self.cell_count(), "cell {cell} is not on the sheet");
        let row_bytes = self.tile.width as usize * 3;
        assert_eq!(
            rgb.len(),
            row_bytes * self.tile.height as usize,
            "a thumbnail is one tile"
        );
        let stride = row_bytes * self.columns as usize;
        let left = (cell % self.columns) as usize * row_bytes;
        let top = (cell / self.columns) as usize * self.tile.height as usize;
        for (line, source) in rgb.chunks_exact(row_bytes).enumerate() {
            let start = (top + line) * stride + left;
            self.pixels[start..start + row_bytes].copy_from_slice(source);
        }
    }

    /// The sheet as a JPEG of `quality` (1 to 100).
    ///
    /// # Errors
    /// The encoder fails.
    pub fn to_jpeg(&self, quality: u8) -> Result<Vec<u8>, ProcessError> {
        let mut bytes = Vec::new();
        JpegEncoder::new_with_quality(&mut bytes, quality.clamp(1, 100))
            .write_image(
                &self.pixels,
                self.tile.width * self.columns,
                self.tile.height * self.rows,
                ExtendedColorType::Rgb8,
            )
            .map_err(|_| ProcessError::Encode)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_fill_row_by_row() {
        let tile = ImageSize {
            width: 1,
            height: 2,
        };
        let mut sheet = TileSheet::new(tile, 2, 2);
        sheet.place(1, &[1, 1, 1, 2, 2, 2]);
        sheet.place(2, &[3, 3, 3, 4, 4, 4]);
        // Two columns of one pixel, four lines.
        assert_eq!(
            sheet.pixels,
            [
                0, 0, 0, 1, 1, 1, //
                0, 0, 0, 2, 2, 2, //
                3, 3, 3, 0, 0, 0, //
                4, 4, 4, 0, 0, 0,
            ]
        );
    }

    #[test]
    fn sheets_encode_full_size() {
        let tile = ImageSize {
            width: 32,
            height: 18,
        };
        let jpeg = TileSheet::new(tile, 10, 10).to_jpeg(90).expect("encodes");
        let facts = image::load_from_memory(&jpeg).expect("decodes");
        assert_eq!((facts.width(), facts.height()), (320, 180));
    }
}
