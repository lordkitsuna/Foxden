//! `Nv12Frame`: a decoded picture read back to the host.

/// An 8-bit 4:2:0 picture at its coded size: a luma plane and an
/// interleaved chroma plane (Cb, Cr), both without row padding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nv12Frame {
    pub width: u32,
    pub height: u32,
    /// `width * height` bytes.
    pub luma: Vec<u8>,
    /// `width * height / 2` bytes: Cb and Cr alternate.
    pub chroma: Vec<u8>,
}

/// A rectangle of a picture, in luma samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibleRect {
    pub left: u32,
    pub top: u32,
    pub width: u32,
    pub height: u32,
}

impl Nv12Frame {
    /// The visible part as planar 4:2:0 (Y, then Cb, then Cr), the layout
    /// ffmpeg calls `yuv420p`. `visible` must lie inside the frame, on
    /// even coordinates.
    ///
    /// # Panics
    /// `visible` reaches outside the frame.
    #[must_use]
    pub fn to_planar(&self, visible: VisibleRect) -> Vec<u8> {
        let width = self.width as usize;
        let (left, top) = (visible.left as usize, visible.top as usize);
        let (visible_width, visible_height) = (visible.width as usize, visible.height as usize);
        let chroma_width = visible_width.div_ceil(2);
        let chroma_height = visible_height.div_ceil(2);
        let mut planar =
            Vec::with_capacity(visible_width * visible_height + 2 * chroma_width * chroma_height);
        for row in top..top + visible_height {
            let start = row * width + left;
            planar.extend_from_slice(&self.luma[start..start + visible_width]);
        }
        for component in 0..2 {
            for row in top / 2..top / 2 + chroma_height {
                let start = row * width + left;
                for column in 0..chroma_width {
                    planar.push(self.chroma[start + 2 * column + component]);
                }
            }
        }
        planar
    }
}

#[cfg(test)]
mod tests {
    use super::Nv12Frame;
    use super::VisibleRect;

    #[test]
    fn planar_output_crops_and_splits_chroma() {
        // 4x4 coded, luma 0..16, chroma rows [Cb Cr Cb Cr] = 100.., 200..
        let frame = Nv12Frame {
            width: 4,
            height: 4,
            luma: (0..16).collect(),
            chroma: vec![100, 200, 101, 201, 102, 202, 103, 203],
        };
        let visible = VisibleRect {
            left: 2,
            top: 2,
            width: 2,
            height: 2,
        };
        assert_eq!(frame.to_planar(visible), vec![10, 11, 14, 15, 103, 203]);
    }
}
