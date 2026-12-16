//! `TrickplaySheets`: one width's thumbnails tiled onto sheets as they
//! arrive, each sheet encoded as soon as it is full (Jellyfin's
//! `CreateTiles`: row-major cells, full-size sheets, the last one's empty
//! cells black, bandwidth the largest sheet's).

use foxden_core::ItemId;
use foxden_core::TrickplayInfo;
use foxden_images::ImageSize;
use foxden_images::ProcessError;
use foxden_images::TileSheet;

use crate::sample_point::ThumbnailSize;

/// The layout of a set's sheets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SheetLayout {
    /// Milliseconds between thumbnails.
    pub interval: i32,
    /// Thumbnails across a sheet.
    pub tile_width: u32,
    /// Thumbnails down a sheet.
    pub tile_height: u32,
    /// JPEG quality, 1 to 100.
    pub jpeg_quality: u8,
}

/// A finished set: what its `TrickplayInfo` says, and its sheets'
/// JPEG bytes (`0.jpg`, `1.jpg`, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetSet {
    /// Thumbnails on all sheets.
    pub thumbnail_count: i32,
    /// The largest sheet's bits per second (`sheet_bandwidth`).
    pub bandwidth: i32,
    /// Each sheet's JPEG bytes, in order.
    pub sheets: Vec<Vec<u8>>,
}

/// One width's sheets being filled.
#[derive(Debug)]
pub struct TrickplaySheets {
    tile: ImageSize,
    layout: SheetLayout,
    current: Option<TileSheet>,
    /// Thumbnails placed so far.
    count: u32,
    /// The last thumbnail placed, for a point without a picture.
    last: Option<Vec<u8>>,
    encoded: Vec<Vec<u8>>,
}

impl TrickplaySheets {
    /// Empty sheets of `size` thumbnails laid out as `layout` says.
    #[must_use]
    pub fn new(size: ThumbnailSize, layout: SheetLayout) -> Self {
        Self {
            tile: ImageSize {
                width: size.width,
                height: size.height,
            },
            layout,
            current: None,
            count: 0,
            last: None,
            encoded: Vec::new(),
        }
    }

    /// Places the thumbnail of point `position` (RGB rows of the set's
    /// size; anything else counts as no picture). Points before it that
    /// had no picture repeat the thumbnail before them (or this one), so
    /// each keeps its time.
    ///
    /// # Errors
    /// A full sheet cannot be encoded.
    pub fn push(&mut self, position: usize, pixels: Vec<u8>) -> Result<(), ProcessError> {
        let length = self.tile.width as usize * self.tile.height as usize * 3;
        if pixels.len() != length {
            return Ok(());
        }
        let position = u32::try_from(position).unwrap_or(u32::MAX);
        while self.count < position {
            let filler = self.last.clone().unwrap_or_else(|| pixels.clone());
            self.place(filler)?;
        }
        if self.count == position {
            self.place(pixels)?;
        }
        Ok(())
    }

    /// The finished set; `None` without thumbnails.
    ///
    /// # Errors
    /// The last sheet cannot be encoded.
    pub fn finish(mut self) -> Result<Option<SheetSet>, ProcessError> {
        if let Some(sheet) = self.current.take() {
            self.encoded.push(sheet.to_jpeg(self.layout.jpeg_quality)?);
        }
        if self.count == 0 {
            return Ok(None);
        }
        let layout = self.layout;
        let tile_width = i32::try_from(layout.tile_width).unwrap_or(i32::MAX);
        let tile_height = i32::try_from(layout.tile_height).unwrap_or(i32::MAX);
        let mut bandwidth = 0;
        for sheet in &self.encoded {
            let bytes = u64::try_from(sheet.len()).unwrap_or(u64::MAX);
            let sheet_bandwidth =
                foxden_core::sheet_bandwidth(bytes, tile_width, tile_height, layout.interval);
            bandwidth = bandwidth.max(sheet_bandwidth);
        }
        Ok(Some(SheetSet {
            thumbnail_count: i32::try_from(self.count).unwrap_or(i32::MAX),
            bandwidth,
            sheets: self.encoded,
        }))
    }

    fn place(&mut self, pixels: Vec<u8>) -> Result<(), ProcessError> {
        let layout = self.layout;
        let per_sheet = layout.tile_width * layout.tile_height;
        let tile = self.tile;
        let sheet = self
            .current
            .get_or_insert_with(|| TileSheet::new(tile, layout.tile_width, layout.tile_height));
        sheet.place(self.count % per_sheet, &pixels);
        self.count += 1;
        self.last = Some(pixels);
        if self.count.is_multiple_of(per_sheet)
            && let Some(full) = self.current.take()
        {
            self.encoded.push(full.to_jpeg(layout.jpeg_quality)?);
        }
        Ok(())
    }
}

impl SheetSet {
    /// The set's `TrickplayInfo` for `item_id`, its thumbnails `size`.
    #[must_use]
    pub fn info(
        &self,
        item_id: ItemId,
        width: i32,
        size: ThumbnailSize,
        layout: SheetLayout,
    ) -> TrickplayInfo {
        TrickplayInfo {
            item_id,
            width,
            height: i32::try_from(size.height).unwrap_or(i32::MAX),
            tile_width: i32::try_from(layout.tile_width).unwrap_or(i32::MAX),
            tile_height: i32::try_from(layout.tile_height).unwrap_or(i32::MAX),
            thumbnail_count: self.thumbnail_count,
            interval: layout.interval,
            bandwidth: self.bandwidth,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: ThumbnailSize = ThumbnailSize {
        width: 2,
        height: 2,
    };
    const LAYOUT: SheetLayout = SheetLayout {
        interval: 1000,
        tile_width: 2,
        tile_height: 1,
        jpeg_quality: 90,
    };

    fn thumbnail(value: u8) -> Vec<u8> {
        vec![value; 12]
    }

    #[test]
    fn sheets_are_encoded_as_they_fill() {
        let mut sheets = TrickplaySheets::new(SIZE, LAYOUT);
        for position in 0..3 {
            sheets.push(position, thumbnail(100)).expect("places");
        }
        assert_eq!(sheets.encoded.len(), 1);
        let set = sheets.finish().expect("encodes").expect("a set");
        assert_eq!(set.thumbnail_count, 3);
        assert_eq!(set.sheets.len(), 2);
        let largest = set.sheets.iter().map(Vec::len).max().unwrap_or(0);
        // Two thumbnails a second.
        let expected = (largest * 8).div_ceil(2);
        assert_eq!(set.bandwidth, i32::try_from(expected).expect("fits"));
    }

    #[test]
    fn missing_points_repeat_the_thumbnail_before() {
        let mut sheets = TrickplaySheets::new(SIZE, LAYOUT);
        // Points 0 and 2 missing: 0 takes point 1's picture, 2 point 1's.
        sheets.push(1, thumbnail(10)).expect("places");
        sheets.push(3, thumbnail(30)).expect("places");
        assert_eq!(sheets.count, 4);
        assert_eq!(sheets.last, Some(thumbnail(30)));
        let set = sheets.finish().expect("encodes").expect("a set");
        assert_eq!(set.thumbnail_count, 4);
        assert!(
            TrickplaySheets::new(SIZE, LAYOUT)
                .finish()
                .expect("nothing")
                .is_none()
        );
    }
}
