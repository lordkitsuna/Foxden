//! `Laces`: the frames packed into one block (`matroska_parse_laces`).

use crate::matroska::element;

/// Where a block's frames are in the data after its header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Laces {
    /// Bytes of lacing header before the first frame.
    pub header_length: usize,
    /// Each frame's size, in order; they fill the rest of the data.
    pub sizes: Vec<usize>,
}

impl Laces {
    /// The frames of a block with the flags byte `flags` whose data after
    /// the header is `data`; `None` when the lacing does not fit.
    #[must_use]
    pub fn parse(flags: u8, data: &[u8]) -> Option<Self> {
        let lacing = (flags >> 1) & 3;
        if lacing == 0 {
            return Some(Self {
                header_length: 0,
                sizes: vec![data.len()],
            });
        }
        let count = usize::from(*data.first()?) + 1;
        let mut position = 1;
        let mut sizes = Vec::with_capacity(count);
        match lacing {
            1 => {
                for _ in 1..count {
                    let mut size = 0;
                    loop {
                        let byte = *data.get(position)?;
                        position += 1;
                        size += usize::from(byte);
                        if byte != 255 {
                            break;
                        }
                    }
                    sizes.push(size);
                }
            }
            3 => {
                let (first, length) = element::vint(data.get(position..)?)?;
                position += length;
                let mut size = i64::try_from(first).ok()?;
                sizes.push(usize::try_from(size).ok()?);
                for _ in 2..count {
                    let (raw, length) = element::vint(data.get(position..)?)?;
                    position += length;
                    // A signed vint: the value less half its range.
                    let bias = (1_i64 << (7 * length - 1)) - 1;
                    size = size.checked_add(i64::try_from(raw).ok()? - bias)?;
                    sizes.push(usize::try_from(size).ok()?);
                }
            }
            _ => {
                let rest = data.len().checked_sub(position)?;
                if rest % count != 0 {
                    return None;
                }
                return Some(Self {
                    header_length: position,
                    sizes: vec![rest / count; count],
                });
            }
        }
        let used = sizes
            .iter()
            .try_fold(0_usize, |sum, size| sum.checked_add(*size))?;
        let last = data.len().checked_sub(position)?.checked_sub(used)?;
        sizes.push(last);
        Some(Self {
            header_length: position,
            sizes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Laces;

    fn laces(header_length: usize, sizes: &[usize]) -> Option<Laces> {
        Some(Laces {
            header_length,
            sizes: sizes.to_vec(),
        })
    }

    #[test]
    fn xiph_ebml_and_fixed_lacing() {
        let mut xiph = vec![2, 255, 45, 4];
        xiph.extend(vec![0; 300 + 4 + 6]);
        assert_eq!(Laces::parse(0x02, &xiph), laces(4, &[300, 4, 6]));
        // EBML: first size 8, then a difference of -4 (63 - 4 = 59).
        let mut ebml = vec![2, 0x88, 0x80 | 59];
        ebml.extend(vec![0; 8 + 4 + 12]);
        assert_eq!(Laces::parse(0x06, &ebml), laces(3, &[8, 4, 12]));
        let mut fixed = vec![1];
        fixed.extend(vec![0; 16]);
        assert_eq!(Laces::parse(0x04, &fixed), laces(1, &[8, 8]));
        assert_eq!(Laces::parse(0x00, &[1, 2, 3]), laces(0, &[3]));
    }

    #[test]
    fn lacing_that_does_not_fit() {
        assert_eq!(
            Laces::parse(0x02, &[2, 10, 10, 0]),
            None,
            "frames past the end"
        );
        assert_eq!(
            Laces::parse(0x04, &[1, 0, 0, 0]),
            None,
            "uneven fixed lacing"
        );
        assert_eq!(Laces::parse(0x02, &[]), None, "no count");
    }
}
