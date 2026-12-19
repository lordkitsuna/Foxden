//! `read_tail`: an APEv2 tag at the end of a file (before an ID3v1 tag),
//! located and walked the way ATL's `APEtag` does, kept as raw items.

use std::io::Read;
use std::io::Seek;

use crate::ProbeError;
use crate::byte_cursor;
use crate::raw_tags::ApeItem;

/// The footer's preamble and size.
const PREAMBLE: &[u8; 8] = b"APETAGEX";
const FOOTER_SIZE: u64 = 32;
const ID3V1_SIZE: u64 = 128;
/// Items larger than this end the walk (a broken tag).
const ITEM_LIMIT: u64 = 16 << 20;
/// Tags larger than this are not read: the footer's size is read whole,
/// and a broken one could claim 4 GiB.
const TAG_LIMIT: u64 = 4 * ITEM_LIMIT;

/// The items of an APEv2 tag ending the file (or just before an ID3v1
/// tag), in order; an item that runs past the end stops the walk.
///
/// # Errors
/// Reading fails.
pub fn read_tail<R: Read + Seek>(
    reader: &mut R,
    file_size: u64,
) -> Result<Vec<ApeItem>, ProbeError> {
    let mut items = Vec::new();
    if file_size < FOOTER_SIZE {
        return Ok(items);
    }
    let mut shift = 0;
    if file_size >= ID3V1_SIZE && byte_cursor::read_at(reader, file_size - ID3V1_SIZE, 3)? == b"TAG"
    {
        shift = ID3V1_SIZE;
    }
    let Some(footer_at) = file_size.checked_sub(shift + FOOTER_SIZE) else {
        return Ok(items);
    };
    let footer = byte_cursor::read_at(reader, footer_at, FOOTER_SIZE)?;
    if footer.len() != 32 || &footer[..8] != PREAMBLE {
        return Ok(items);
    }
    let word = |at: usize| {
        u32::from_le_bytes([footer[at], footer[at + 1], footer[at + 2], footer[at + 3]])
    };
    let (size, count) = (u64::from(word(12)), word(16));
    if size > TAG_LIMIT {
        return Ok(items);
    }
    let Some(start) = (file_size - shift).checked_sub(size) else {
        return Ok(items);
    };
    let data = byte_cursor::read_at(reader, start, size)?;
    let mut position = 0_usize;
    for _ in 0..count {
        let Some(head) = data.get(position..position + 8) else {
            break;
        };
        let value_size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let flags = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        position += 8;
        let Some(key_length) = data
            .get(position..)
            .and_then(|rest| rest.iter().position(|byte| *byte == 0))
        else {
            break;
        };
        let key: String = data[position..position + key_length]
            .iter()
            .map(|byte| char::from(*byte))
            .collect();
        position += key_length + 1;
        let value_size = usize::try_from(value_size).unwrap_or(usize::MAX);
        if u64::try_from(value_size).unwrap_or(u64::MAX) > ITEM_LIMIT {
            break;
        }
        let Some(value) = data.get(position..position + value_size) else {
            break;
        };
        items.push(ApeItem {
            key,
            flags,
            value: value.to_vec(),
        });
        position += value_size;
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn tag(items: &[(&str, &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (key, value) in items {
            body.extend(u32::try_from(value.len()).expect("small").to_le_bytes());
            body.extend(0_u32.to_le_bytes());
            body.extend(key.as_bytes());
            body.push(0);
            body.extend(*value);
        }
        let size = u32::try_from(body.len() + 32).expect("small");
        body.extend(PREAMBLE);
        body.extend(2000_u32.to_le_bytes());
        body.extend(size.to_le_bytes());
        body.extend(u32::try_from(items.len()).expect("small").to_le_bytes());
        body.extend([0; 12]);
        body
    }

    #[test]
    fn items_before_an_id3v1_tag() {
        let mut file = vec![0xFF; 100];
        file.extend(tag(&[("Artist", b"A\0B"), ("Track", b"3")]));
        let mut id3v1 = b"TAG".to_vec();
        id3v1.resize(128, 0);
        file.extend(id3v1);
        let size = u64::try_from(file.len()).expect("small");
        let items = read_tail(&mut Cursor::new(file), size).expect("read");
        let keys: Vec<(&str, &[u8])> = items
            .iter()
            .map(|item| (item.key.as_str(), item.value.as_slice()))
            .collect();
        assert_eq!(
            keys,
            [("Artist", b"A\0B".as_slice()), ("Track", b"3".as_slice())]
        );
        assert!(
            read_tail(&mut Cursor::new(vec![0; 64]), 64)
                .expect("read")
                .is_empty()
        );
    }

    /// A file of `size` zero bytes ending in `tail`, never in memory.
    struct Sparse {
        size: u64,
        tail: Vec<u8>,
        at: u64,
        read: u64,
    }

    impl Read for Sparse {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let tail_at = self.size - u64::try_from(self.tail.len()).expect("small");
            let mut count = 0;
            for byte in buffer.iter_mut() {
                if self.at >= self.size {
                    break;
                }
                *byte = match self.at.checked_sub(tail_at) {
                    Some(index) => self.tail[usize::try_from(index).expect("small")],
                    None => 0,
                };
                self.at += 1;
                count += 1;
            }
            self.read += u64::try_from(count).expect("small");
            Ok(count)
        }
    }

    impl Seek for Sparse {
        fn seek(&mut self, position: std::io::SeekFrom) -> std::io::Result<u64> {
            if let std::io::SeekFrom::Start(at) = position {
                self.at = at;
            }
            Ok(self.at)
        }
    }

    #[test]
    fn a_tag_claiming_gigabytes_is_not_read() {
        let mut footer = PREAMBLE.to_vec();
        footer.extend(2000_u32.to_le_bytes());
        footer.extend(0xFFFF_FFF0_u32.to_le_bytes());
        footer.extend(1_u32.to_le_bytes());
        footer.extend([0; 12]);
        let size = 5 << 30;
        let mut file = Sparse {
            size,
            tail: footer,
            at: 0,
            read: 0,
        };
        assert!(read_tail(&mut file, size).expect("read").is_empty());
        assert!(file.read < 1024, "{} bytes read", file.read);
    }
}
