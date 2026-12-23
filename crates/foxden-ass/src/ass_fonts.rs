//! `FontNames`: the names a font file answers to (its `name` table's
//! family, full and PostScript names) and its weight and slant (`OS/2`),
//! read from TrueType, OpenType and collection files, so that the fonts
//! a video carries can be registered under the names its ASS styles use
//! (`FontFace`, ADR 0036), and its vertical extent, which the ASS size
//! is scaled to. WOFF files with a compressed `name` table and WOFF2
//! files yield no names; the caller falls back to the file name.

use std::collections::BTreeSet;

/// What one font in a file answers to.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FontNames {
    /// Family names (IDs 1 and 16).
    pub families: BTreeSet<String>,
    /// Full and PostScript names (IDs 4 and 6).
    pub full_names: BTreeSet<String>,
    pub weight: u16,
    pub italic: bool,
    /// None when the `head` table or both `OS/2` and `hhea` are missing.
    pub extent: Option<LineExtent>,
}

/// A font's height in font units as libass reads it: the `OS/2` Windows
/// ascent and descent, `hhea`'s when the Windows ascent is zero. An ASS
/// font size is this height, not the em (ADR 0036).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineExtent {
    pub units_per_em: u16,
    pub ascent: u16,
    pub descent: u16,
}

impl LineExtent {
    /// Ems per unit of ASS font size; none for an empty extent.
    #[must_use]
    pub fn ems_per_size(self) -> Option<f64> {
        let height = f64::from(self.ascent) + f64::from(self.descent);
        (height > 0.0 && self.units_per_em > 0).then(|| f64::from(self.units_per_em) / height)
    }

    /// The share of the height above the baseline.
    #[must_use]
    pub fn ascent_ratio(self) -> f64 {
        let height = f64::from(self.ascent) + f64::from(self.descent);
        if height > 0.0 {
            f64::from(self.ascent) / height
        } else {
            0.8
        }
    }
}

/// The extent of the font in `fonts` that a style asking for `name`
/// gets: one answering to the name (any case), the same slant first,
/// then the nearest weight.
#[must_use]
pub fn extent_for(
    fonts: &[FontNames],
    name: &str,
    weight: u16,
    italic: bool,
) -> Option<LineExtent> {
    let name = name.to_lowercase();
    let answers = |font: &&FontNames| {
        font.families
            .iter()
            .chain(&font.full_names)
            .any(|known| known.to_lowercase() == name)
    };
    fonts
        .iter()
        .filter(answers)
        .filter(|font| font.extent.is_some())
        .min_by_key(|font| (font.italic != italic, font.weight.abs_diff(weight)))
        .and_then(|font| font.extent)
}

/// The fonts in `data` (several for a collection).
pub fn read(data: &[u8]) -> Vec<FontNames> {
    match data.get(..4) {
        Some(b"ttcf") => {
            let count = be_u32(data, 8).unwrap_or(0).min(64);
            (0..count)
                .filter_map(|index| be_u32(data, 12 + 4 * index as usize))
                .filter_map(|offset| font_at(data, offset as usize, false))
                .collect()
        }
        Some(b"wOFF") => font_at(data, 0, true).into_iter().collect(),
        Some([0, 1, 0, 0] | b"OTTO" | b"true") => font_at(data, 0, false).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The font whose table directory starts at `offset`.
fn font_at(data: &[u8], offset: usize, is_woff: bool) -> Option<FontNames> {
    // Checked: `offset` is the file's, and usize is 32 bits on wasm32.
    let (count_at, records_at, record_size) = if is_woff {
        (offset.checked_add(12)?, offset.checked_add(44)?, 20)
    } else {
        (offset.checked_add(4)?, offset.checked_add(12)?, 16)
    };
    let count = usize::from(be_u16(data, count_at)?);
    let mut name_table = None;
    let mut os2_table = None;
    let mut head_table = None;
    let mut hhea_table = None;
    for index in 0..count {
        let record = records_at.checked_add(index * record_size)?;
        let tag = data.get(record..record.checked_add(4)?)?;
        let (table_offset, length) = if is_woff {
            let compressed = be_u32(data, record + 8)?;
            let original = be_u32(data, record + 12)?;
            if compressed != original {
                continue;
            }
            (be_u32(data, record + 4)?, original)
        } else {
            (be_u32(data, record + 8)?, be_u32(data, record + 12)?)
        };
        let table =
            data.get(table_offset as usize..(table_offset as usize).checked_add(length as usize)?);
        match tag {
            b"name" => name_table = table,
            b"OS/2" => os2_table = table,
            b"head" => head_table = table,
            b"hhea" => hhea_table = table,
            _ => {}
        }
    }
    let mut names = FontNames {
        weight: 400,
        ..FontNames::default()
    };
    if let Some(os2) = os2_table {
        names.weight = be_u16(os2, 4)
            .filter(|weight| (1..=1000).contains(weight))
            .unwrap_or(400);
        names.italic = be_u16(os2, 62).is_some_and(|selection| selection & 1 != 0);
    }
    names.extent = extent(head_table, os2_table, hhea_table);
    read_names(name_table?, &mut names);
    (!names.families.is_empty() || !names.full_names.is_empty()).then_some(names)
}

/// The font's extent from its `head`, `OS/2` and `hhea` tables.
fn extent(head: Option<&[u8]>, os2: Option<&[u8]>, hhea: Option<&[u8]>) -> Option<LineExtent> {
    let units_per_em = be_u16(head?, 18)?;
    let windows = os2.and_then(|os2| Some((be_u16(os2, 74)?, be_u16(os2, 76)?)));
    let (ascent, descent) = match windows {
        Some((ascent, descent)) if ascent > 0 => (ascent, descent),
        _ => {
            let hhea = hhea?;
            let ascent = be_u16(hhea, 4)?.cast_signed();
            let descent = be_u16(hhea, 6)?.cast_signed();
            (ascent.unsigned_abs(), descent.unsigned_abs())
        }
    };
    Some(LineExtent {
        units_per_em,
        ascent,
        descent,
    })
}

/// The `name` table's family, full and PostScript names.
fn read_names(table: &[u8], names: &mut FontNames) {
    let count = usize::from(be_u16(table, 2).unwrap_or(0));
    let strings = usize::from(be_u16(table, 4).unwrap_or(0));
    for index in 0..count {
        let record = 6 + index * 12;
        let (Some(platform), Some(name_id), Some(length), Some(offset)) = (
            be_u16(table, record),
            be_u16(table, record + 6),
            be_u16(table, record + 8),
            be_u16(table, record + 10),
        ) else {
            break;
        };
        let start = strings + usize::from(offset);
        let Some(bytes) = table.get(start..start + usize::from(length)) else {
            continue;
        };
        let text = match platform {
            // Unicode and Windows: UTF-16 big-endian.
            0 | 3 => {
                let units: Vec<u16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_be_bytes(*pair))
                    .collect();
                String::from_utf16_lossy(&units)
            }
            // Macintosh: Roman, read as Latin-1.
            1 => bytes.iter().map(|byte| char::from(*byte)).collect(),
            _ => continue,
        };
        let text = text.trim().to_owned();
        if text.is_empty() {
            continue;
        }
        match name_id {
            1 | 16 => {
                names.families.insert(text);
            }
            4 | 6 => {
                names.full_names.insert(text);
            }
            _ => {}
        }
    }
}

fn be_u16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at + 2)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at + 4)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal TrueType file: a `name` table with a Windows family and
    /// a Mac full name, an `OS/2` table (weight 700, italic, Windows
    /// ascent and descent `windows`), `head` (2048 units per em) and
    /// `hhea` (ascent 1900, descent -500).
    fn font_with(windows: (u16, u16)) -> Vec<u8> {
        let family: Vec<u8> = "Harbour Sans"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        let full = b"Harbour Sans Bold Italic".to_vec();
        let mut name = Vec::new();
        name.extend(0_u16.to_be_bytes()); // format
        name.extend(2_u16.to_be_bytes()); // count
        name.extend(30_u16.to_be_bytes()); // strings at 6 + 2 * 12
        for (platform, id, length, offset) in [
            (3_u16, 1_u16, family.len(), 0),
            (1, 4, full.len(), family.len()),
        ] {
            for value in [platform, 1, 0x409, id] {
                name.extend(value.to_be_bytes());
            }
            name.extend(u16::try_from(length).expect("short").to_be_bytes());
            name.extend(u16::try_from(offset).expect("short").to_be_bytes());
        }
        name.extend(&family);
        name.extend(&full);
        let mut os2 = vec![0_u8; 78];
        os2[4..6].copy_from_slice(&700_u16.to_be_bytes());
        os2[62..64].copy_from_slice(&1_u16.to_be_bytes());
        os2[74..76].copy_from_slice(&windows.0.to_be_bytes());
        os2[76..78].copy_from_slice(&windows.1.to_be_bytes());
        let mut head = vec![0_u8; 54];
        head[18..20].copy_from_slice(&2048_u16.to_be_bytes());
        let mut hhea = vec![0_u8; 36];
        hhea[4..6].copy_from_slice(&1900_i16.to_be_bytes());
        hhea[6..8].copy_from_slice(&(-500_i16).to_be_bytes());
        let tables: [(&[u8; 4], &[u8]); 4] = [
            (b"OS/2", &os2),
            (b"head", &head),
            (b"hhea", &hhea),
            (b"name", &name),
        ];
        let mut file = vec![0, 1, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0];
        let mut at = 12 + tables.len() * 16;
        for (tag, table) in tables {
            file.extend(tag);
            file.extend(0_u32.to_be_bytes());
            file.extend(u32::try_from(at).expect("small").to_be_bytes());
            file.extend(u32::try_from(table.len()).expect("small").to_be_bytes());
            at += table.len();
        }
        for (_, table) in tables {
            file.extend(table);
        }
        file
    }

    fn font() -> Vec<u8> {
        font_with((2146, 555))
    }

    #[test]
    fn names_weight_and_slant() {
        let fonts = read(&font());
        assert_eq!(fonts.len(), 1);
        let names = &fonts[0];
        assert_eq!(names.families.iter().collect::<Vec<_>>(), ["Harbour Sans"]);
        assert_eq!(
            names.full_names.iter().collect::<Vec<_>>(),
            ["Harbour Sans Bold Italic"]
        );
        assert_eq!((names.weight, names.italic), (700, true));
    }

    #[test]
    fn collections_and_other_files() {
        let single = font();
        let mut collection = b"ttcf".to_vec();
        collection.extend(0x0001_0000_u32.to_be_bytes());
        collection.extend(1_u32.to_be_bytes());
        collection.extend(16_u32.to_be_bytes());
        // Offsets in a collection count from the file's start.
        let mut shifted = single.clone();
        for record in 0..4 {
            let at = 12 + record * 16 + 8;
            let offset = u32::from_be_bytes(shifted[at..at + 4].try_into().expect("4 bytes")) + 16;
            shifted[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        }
        collection.extend(shifted);
        assert_eq!(read(&collection), read(&single));
        assert!(read(b"wOF2 brotli").is_empty());
        assert!(read(b"not a font").is_empty());
        assert!(read(&single[..20]).is_empty(), "truncated");
    }

    #[test]
    fn the_extent_is_the_windows_one_else_hhea() {
        let windows = read(&font())[0].extent.expect("an extent");
        assert_eq!(
            (windows.units_per_em, windows.ascent, windows.descent),
            (2048, 2146, 555)
        );
        let ems = windows.ems_per_size().expect("a height");
        assert!((ems - 2048.0 / 2701.0).abs() < 1e-9, "{ems}");
        let hhea = read(&font_with((0, 0)))[0].extent.expect("an extent");
        assert_eq!((hhea.ascent, hhea.descent), (1900, 500));
        assert!((hhea.ascent_ratio() - 0.791_666).abs() < 1e-5);
    }

    #[test]
    fn a_style_gets_the_named_font_nearest_its_weight_and_slant() {
        let mut regular = read(&font_with((1000, 0)))[0].clone();
        regular.weight = 400;
        regular.italic = false;
        let bold_italic = read(&font_with((2000, 0)))[0].clone();
        let fonts = [regular, bold_italic];
        let ascent = |name: &str, weight: u16, italic: bool| {
            extent_for(&fonts, name, weight, italic).map(|extent| extent.ascent)
        };
        assert_eq!(ascent("harbour sans", 400, false), Some(1000));
        assert_eq!(
            ascent("Harbour Sans", 700, false),
            Some(1000),
            "slant first"
        );
        assert_eq!(
            ascent("HARBOUR SANS BOLD ITALIC", 400, true),
            Some(2000),
            "full name"
        );
        assert_eq!(ascent("Georgia", 400, false), None);
    }
}
