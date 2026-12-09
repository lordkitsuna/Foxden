//! `P010Frame`: a decoded 10-bit picture read back to the host.

use crate::nv12_frame::VisibleRect;

/// A 10-bit 4:2:0 picture at its coded size: a luma plane and an
/// interleaved chroma plane (Cb, Cr), both without row padding, each
/// sample in the high 10 bits of 16.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P010Frame {
    /// The coded width in luma samples.
    pub width: u32,
    /// The coded height in luma samples.
    pub height: u32,
    /// `width * height` samples.
    pub luma: Vec<u16>,
    /// `width * height / 2` samples: Cb and Cr alternate.
    pub chroma: Vec<u16>,
}

impl P010Frame {
    /// The frame from little-endian plane bytes.
    #[cfg(feature = "vulkan")]
    pub(crate) fn from_bytes(width: u32, height: u32, luma: &[u8], chroma: &[u8]) -> Self {
        let samples = |bytes: &[u8]| -> Vec<u16> {
            let (pairs, _) = bytes.as_chunks::<2>();
            pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect()
        };
        Self {
            width,
            height,
            luma: samples(luma),
            chroma: samples(chroma),
        }
    }

    /// The visible part as planar 4:2:0 with 10-bit values in 16-bit
    /// little-endian samples, the layout ffmpeg calls `yuv420p10le`.
    /// `visible` must lie inside the frame, on even coordinates.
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
        let mut planar = Vec::with_capacity(
            2 * (visible_width * visible_height + 2 * chroma_width * chroma_height),
        );
        for row in top..top + visible_height {
            let start = row * width + left;
            for sample in &self.luma[start..start + visible_width] {
                planar.extend_from_slice(&(sample >> 6).to_le_bytes());
            }
        }
        for component in 0..2 {
            for row in top / 2..top / 2 + chroma_height {
                let start = row * width + left;
                for column in 0..chroma_width {
                    let sample = self.chroma[start + 2 * column + component];
                    planar.extend_from_slice(&(sample >> 6).to_le_bytes());
                }
            }
        }
        planar
    }
}

#[cfg(test)]
mod tests {
    use super::P010Frame;
    use super::VisibleRect;

    #[test]
    fn planar_output_shifts_samples_down() {
        // 2x2: luma 1, 2, 3, 4 and one chroma pair (5, 6), all << 6.
        let frame = P010Frame {
            width: 2,
            height: 2,
            luma: vec![1 << 6, 2 << 6, 3 << 6, 4 << 6],
            chroma: vec![5 << 6, 6 << 6],
        };
        let visible = VisibleRect {
            left: 0,
            top: 0,
            width: 2,
            height: 2,
        };
        assert_eq!(
            frame.to_planar(visible),
            vec![1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0],
            "Y, then Cb, then Cr, little-endian"
        );
    }
}
