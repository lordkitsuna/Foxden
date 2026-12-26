//! `sparse_font::names`: what a font file says about itself
//! (`ass_fonts::read`), copying only its table directories and the four
//! tables that reads out of the browser. A video's fonts are megabytes
//! (CJK ones tens), and a whole file copied into the WASM memory, which
//! never shrinks, for a few kilobytes of names stayed there for the tab's
//! life.

use foxden_ass::FontNames;
use foxden_ass::ass_fonts;

/// The tables `ass_fonts::read` looks at.
const TABLES: [&[u8; 4]; 4] = [b"head", b"hhea", b"name", b"OS/2"];
/// The most fonts read from a collection (as `ass_fonts::read`).
const MAX_COLLECTION_FONTS: u32 = 64;

/// The fonts of a file whose bytes `read` gives: `read(offset, length)`
/// is that stretch of the file, `None` where it runs past the end.
pub fn names(read: impl Fn(usize, usize) -> Option<Vec<u8>>) -> Vec<FontNames> {
    let Some(header) = read(0, 12) else {
        return Vec::new();
    };
    match header.get(..4) {
        Some(b"ttcf") => {
            let count = be_u32(&header, 8).unwrap_or(0).min(MAX_COLLECTION_FONTS) as usize;
            let Some(offsets) = read(12, count * 4) else {
                return Vec::new();
            };
            let mut fonts = Vec::new();
            for index in 0..count {
                let Some(offset) = be_u32(&offsets, index * 4) else {
                    continue;
                };
                if let Some(file) = compact(&read, offset as usize, Container::Sfnt) {
                    fonts.extend(ass_fonts::read(&file));
                }
            }
            fonts
        }
        Some(b"wOFF") => compact(&read, 0, Container::Woff)
            .map(|file| ass_fonts::read(&file))
            .unwrap_or_default(),
        Some([0, 1, 0, 0] | b"OTTO" | b"true") => compact(&read, 0, Container::Sfnt)
            .map(|file| ass_fonts::read(&file))
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// How a font's table directory is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Container {
    /// TrueType or OpenType (also each font of a collection).
    Sfnt,
    /// WOFF 1: only its uncompressed tables can be read.
    Woff,
}

/// The font whose table directory starts at `offset`, as a small
/// TrueType file holding only the tables in `TABLES`.
fn compact(
    read: &impl Fn(usize, usize) -> Option<Vec<u8>>,
    offset: usize,
    container: Container,
) -> Option<Vec<u8>> {
    let (count_at, records_at, record_size) = match container {
        Container::Woff => (offset.checked_add(12)?, offset.checked_add(44)?, 20),
        Container::Sfnt => (offset.checked_add(4)?, offset.checked_add(12)?, 16),
    };
    let count = usize::from(be_u16(&read(count_at, 2)?, 0)?);
    let records = read(records_at, count.checked_mul(record_size)?)?;
    let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    for record in records.chunks_exact(record_size) {
        let Some(tag) = TABLES.iter().find(|tag| tag.as_slice() == &record[..4]) else {
            continue;
        };
        let (table_offset, length) = match container {
            Container::Woff => {
                let compressed = be_u32(record, 8)?;
                let original = be_u32(record, 12)?;
                if compressed != original {
                    continue;
                }
                (be_u32(record, 4)?, original)
            }
            Container::Sfnt => (be_u32(record, 8)?, be_u32(record, 12)?),
        };
        if let Some(table) = read(table_offset as usize, length as usize) {
            tables.push((**tag, table));
        }
    }
    let mut file = vec![0, 1, 0, 0];
    file.extend(u16::try_from(tables.len()).ok()?.to_be_bytes());
    // searchRange, entrySelector, rangeShift: not read.
    file.extend([0; 6]);
    let mut table_at = 12 + 16 * tables.len();
    for (tag, table) in &tables {
        file.extend(tag);
        // The checksum: not read.
        file.extend([0; 4]);
        file.extend(u32::try_from(table_at).ok()?.to_be_bytes());
        file.extend(u32::try_from(table.len()).ok()?.to_be_bytes());
        table_at += table.len();
    }
    for (_, table) in tables {
        file.extend(table);
    }
    Some(file)
}

fn be_u16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn be_u32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    /// A TrueType file with a `name` table naming `family` (Windows
    /// platform, UTF-16), an `OS/2` table of weight 700 and a large table
    /// nothing reads.
    fn font(family: &str) -> Vec<u8> {
        let text: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut name = Vec::new();
        // format, count, string offset
        name.extend(0u16.to_be_bytes());
        name.extend(1u16.to_be_bytes());
        name.extend(18u16.to_be_bytes());
        // platform 3, encoding 1, language 0x409, name 1 (family)
        for value in [3u16, 1, 0x409, 1] {
            name.extend(value.to_be_bytes());
        }
        name.extend(u16::try_from(text.len()).expect("short").to_be_bytes());
        name.extend(0u16.to_be_bytes());
        name.extend(&text);
        let mut os2 = vec![0; 78];
        os2[4..6].copy_from_slice(&700u16.to_be_bytes());
        let glyphs = vec![7; 100_000];
        let tables: [(&[u8; 4], &[u8]); 3] =
            [(b"OS/2", &os2), (b"glyf", &glyphs), (b"name", &name)];
        let mut file = vec![0, 1, 0, 0];
        file.extend(3u16.to_be_bytes());
        file.extend([0; 6]);
        let mut at = 12 + 16 * tables.len();
        for (tag, table) in tables {
            file.extend(tag);
            file.extend([0; 4]);
            file.extend(u32::try_from(at).expect("small").to_be_bytes());
            file.extend(u32::try_from(table.len()).expect("small").to_be_bytes());
            at += table.len();
        }
        for (_, table) in tables {
            file.extend(table);
        }
        file
    }

    #[test]
    fn reads_what_the_whole_file_says_copying_little() {
        let file = font("Kite Sans");
        let copied = RefCell::new(0usize);
        let read = |offset: usize, length: usize| {
            let bytes = file.get(offset..offset.checked_add(length)?)?.to_vec();
            *copied.borrow_mut() += bytes.len();
            Some(bytes)
        };
        let fonts = names(read);
        assert_eq!(
            fonts,
            ass_fonts::read(&file),
            "the same as reading it whole"
        );
        assert_eq!(fonts.len(), 1, "one font: {fonts:?}");
        assert!(
            fonts[0].families.iter().any(|family| family == "Kite Sans"),
            "its family: {fonts:?}"
        );
        assert_eq!(fonts[0].weight, 700, "its weight");
        let copied = *copied.borrow();
        assert!(
            copied < 1000,
            "the glyphs stay in the browser: {copied} bytes copied"
        );
    }

    #[test]
    fn collections_and_other_files() {
        let font = font("Kite Sans");
        let mut collection = b"ttcf".to_vec();
        collection.extend([0, 1, 0, 0]);
        collection.extend(2u32.to_be_bytes());
        collection.extend(20u32.to_be_bytes());
        collection.extend(20u32.to_be_bytes());
        // Each font's offsets are the file's: shift the copy's tables.
        let mut shifted = font;
        for index in 0..3 {
            let at = 12 + 16 * index + 8;
            let offset = be_u32(&shifted, at).expect("an offset") + 20;
            shifted[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        }
        collection.extend(shifted);
        let read = |offset: usize, length: usize| {
            Some(
                collection
                    .get(offset..offset.checked_add(length)?)?
                    .to_vec(),
            )
        };
        assert_eq!(names(read), ass_fonts::read(&collection), "as read whole");
        assert_eq!(names(read).len(), 2, "both fonts");
        let nothing = |_: usize, _: usize| None;
        assert!(names(nothing).is_empty(), "an empty file");
        let text = b"not a font at all".to_vec();
        let read = |offset: usize, length: usize| {
            Some(text.get(offset..offset.checked_add(length)?)?.to_vec())
        };
        assert!(names(read).is_empty(), "not a font");
    }
}
