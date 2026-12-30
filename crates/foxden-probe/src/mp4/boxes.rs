//! ISO base media boxes: the top level read by seeking (an `mdat` of any
//! size costs nothing), everything inside `moov` parsed from memory.

use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;

use crate::ByteCursor;
use crate::ProbeError;

/// Container name for errors.
pub const MP4: &str = "MP4";

/// The most top-level boxes [`file_boxes`] lists. A progressive file has a
/// handful before its `moov`; a fragmented one has a `moof` and an `mdat`
/// per fragment, but its `moov` comes first, and nothing reads the boxes
/// after it. An empty box costs a file 8 bytes and the walk a seek and a
/// read, so a crafted file would otherwise list hundreds of millions.
pub const MAX_FILE_BOXES: usize = 65_536;

/// A four-character box type.
pub type FourCc = [u8; 4];

/// A top-level box in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileBox {
    pub kind: FourCc,
    /// Where the payload starts (after the header).
    pub payload_start: u64,
    /// Where the box ends (clamped to the file size).
    pub end: u64,
}

/// The first [`MAX_FILE_BOXES`] top-level boxes, by seeking over their
/// payloads. A last box that runs past the end of the file is cut there (as
/// ffmpeg reads truncated files); an invalid header ends the list.
///
/// # Errors
/// Reading fails.
pub fn file_boxes<R: Read + Seek>(
    reader: &mut R,
    file_size: u64,
) -> Result<Vec<FileBox>, ProbeError> {
    let mut boxes = Vec::new();
    let mut position = 0;
    while boxes.len() < MAX_FILE_BOXES && file_size.saturating_sub(position) >= 8 {
        reader.seek(SeekFrom::Start(position))?;
        let mut header = [0_u8; 16];
        let available = usize::try_from((file_size - position).min(16)).unwrap_or(16);
        reader.read_exact(&mut header[..available])?;
        let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let kind = [header[4], header[5], header[6], header[7]];
        let (size, header_length) = match size32 {
            0 => (file_size - position, 8),
            1 if available >= 16 => {
                let mut large = [0_u8; 8];
                large.copy_from_slice(&header[8..16]);
                (u64::from_be_bytes(large), 16)
            }
            // A header cut by the end of the file, or a size smaller than
            // the header, ends the list (`mov_read_default` breaks there):
            // trailing junk after the `moov` does not fail the file.
            1 => break,
            size => (u64::from(size), 8),
        };
        if size < header_length {
            break;
        }
        let end = position.saturating_add(size).min(file_size);
        boxes.push(FileBox {
            kind,
            payload_start: position + header_length,
            end,
        });
        position = end;
    }
    Ok(boxes)
}

/// Reads a top-level box's payload, refusing more than `limit` bytes.
///
/// # Errors
/// Reading fails or the payload is larger than `limit`.
pub fn read_payload<R: Read + Seek>(
    reader: &mut R,
    file_box: &FileBox,
    limit: u64,
) -> Result<Vec<u8>, ProbeError> {
    let length = file_box.end - file_box.payload_start;
    if length > limit {
        return Err(ProbeError::invalid(
            MP4,
            format!(
                "{} box of {length} bytes is over the {limit}-byte limit",
                fourcc_text(file_box.kind)
            ),
        ));
    }
    let mut payload = vec![0_u8; usize::try_from(length).unwrap_or(usize::MAX)];
    reader.seek(SeekFrom::Start(file_box.payload_start))?;
    reader.read_exact(&mut payload)?;
    Ok(payload)
}

/// A box inside an in-memory payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryBox<'a> {
    pub kind: FourCc,
    pub payload: &'a [u8],
}

/// The boxes in `data`, in order; a box running past the end is cut there.
///
/// # Errors
/// A header is invalid.
pub fn children(data: &[u8]) -> Result<Vec<MemoryBox<'_>>, ProbeError> {
    let mut boxes = Vec::new();
    let mut cursor = ByteCursor::new(data);
    while cursor.remaining() >= 8 {
        let start = cursor.position();
        let truncated = |_| ProbeError::invalid(MP4, "truncated box header");
        let size32 = cursor.u32().map_err(truncated)?;
        let kind = cursor.fourcc().map_err(truncated)?;
        let size = match size32 {
            0 => (data.len() - start) as u64,
            1 => cursor.u64().map_err(truncated)?,
            size => u64::from(size),
        };
        let header_length = cursor.position() - start;
        if size < header_length as u64 {
            return Err(ProbeError::invalid(
                MP4,
                format!("box size {size} at {start}"),
            ));
        }
        let end = usize::try_from(size)
            .ok()
            .and_then(|size| start.checked_add(size))
            .map_or(data.len(), |end| end.min(data.len()));
        boxes.push(MemoryBox {
            kind,
            payload: &data[start + header_length..end],
        });
        cursor = ByteCursor::new(data);
        cursor
            .skip(end)
            .map_err(|_| ProbeError::invalid(MP4, "box past the end"))?;
    }
    Ok(boxes)
}

/// The first child of `data` with this type.
///
/// # Errors
/// A header is invalid.
pub fn child<'a>(data: &'a [u8], kind: &FourCc) -> Result<Option<&'a [u8]>, ProbeError> {
    Ok(children(data)?
        .into_iter()
        .find(|found| &found.kind == kind)
        .map(|found| found.payload))
}

/// The box at the end of a path of types, e.g. `[b"mdia", b"hdlr"]`.
///
/// # Errors
/// A header on the way is invalid.
pub fn descend<'a>(data: &'a [u8], path: &[&FourCc]) -> Result<Option<&'a [u8]>, ProbeError> {
    let mut current = data;
    for kind in path {
        match child(current, kind)? {
            Some(payload) => current = payload,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

/// A truncation inside a box, as an invalid-file error.
pub fn truncated(kind: &str) -> impl Fn(crate::Truncated) -> ProbeError + '_ {
    move |error| ProbeError::invalid(MP4, format!("{kind}: {error}"))
}

/// A four-character code as text (`av_fourcc2str`).
#[must_use]
pub fn fourcc_text(kind: FourCc) -> String {
    crate::codec_tag::fourcc_text(kind)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn nested_boxes_and_paths() {
        // moov { trak { tkhd(4 bytes) } } free
        let data = [
            0, 0, 0, 20, b'm', b'o', b'o', b'v', //
            0, 0, 0, 12, b't', b'k', b'h', b'd', 1, 2, 3, 4, //
            0, 0, 0, 8, b'f', b'r', b'e', b'e',
        ];
        let top = children(&data).unwrap();
        assert_eq!(top.len(), 2);
        assert_eq!(&top[1].kind, b"free");
        assert_eq!(
            descend(&data, &[b"moov", b"tkhd"]).unwrap(),
            Some(&[1_u8, 2, 3, 4][..])
        );
        assert_eq!(descend(&data, &[b"moov", b"mdia"]).unwrap(), None);
    }

    #[test]
    fn invalid_sizes_fail_and_overlong_boxes_are_cut() {
        assert!(children(&[0, 0, 0, 4, b'b', b'a', b'd', b'!']).is_err());
        let cut = children(&[0, 0, 0, 99, b'm', b'd', b'a', b't', 7]).unwrap();
        assert_eq!(cut[0].payload, &[7]);
    }

    #[test]
    fn junk_after_the_boxes_ends_the_list() {
        let mut bytes = vec![0, 0, 0, 8, b'f', b't', b'y', b'p'];
        bytes.extend_from_slice(&[0, 0, 0, 8, b'm', b'o', b'o', b'v']);
        // A size smaller than a header, then a cut 64-bit size.
        let mut small = bytes.clone();
        small.extend_from_slice(&[0, 0, 0, 4, b'j', b'u', b'n', b'k']);
        let size = small.len() as u64;
        let found = file_boxes(&mut Cursor::new(small), size).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(&found[1].kind, b"moov");
        bytes.extend_from_slice(&[0, 0, 0, 1, b'm', b'd', b'a', b't', 0, 0]);
        let size = bytes.len() as u64;
        assert_eq!(file_boxes(&mut Cursor::new(bytes), size).unwrap().len(), 2);
    }

    #[test]
    fn file_boxes_are_listed_to_the_limit() {
        // A million empty `free` boxes, 8 bytes each.
        let count = 1_000_000_usize;
        let mut bytes = Vec::with_capacity(count * 8);
        for _ in 0..count {
            bytes.extend_from_slice(&[0, 0, 0, 8, b'f', b'r', b'e', b'e']);
        }
        let size = bytes.len() as u64;
        let found = file_boxes(&mut Cursor::new(bytes), size).unwrap();
        assert_eq!(found.len(), MAX_FILE_BOXES);
        assert_eq!(found[1].payload_start, 16);
    }
}
