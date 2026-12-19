//! `FlacPictureFix`: a FLAC file served as it is on disk, except that a
//! cover picture block with an empty MIME type is marked as padding.
//! Chrome's demuxer (desktop browsers and the Android app's WebView)
//! refuses to open such a file ("FFmpegDemuxer: open context failed"),
//! where ffmpeg only warns; some taggers write them. Only the block's type
//! byte changes, so the length and every byte range stay as on disk, and
//! the file itself is never written (ADR 0070). Clients get the cover from
//! the image routes anyway.

use std::io;
use std::io::SeekFrom;
use std::pin::Pin;
use std::task::Context;
use std::task::Poll;

use tokio::io::AsyncRead;
use tokio::io::AsyncReadExt;
use tokio::io::AsyncSeek;
use tokio::io::AsyncSeekExt;
use tokio::io::ReadBuf;

/// The metadata block types read here.
const PICTURE: u8 = 6;
const PADDING: u8 = 1;
/// The flag of a block header's first byte marking the last block.
const LAST_BLOCK: u8 = 0x80;
/// Blocks read at most (real files have a handful).
const MAX_BLOCKS: usize = 256;

/// The bytes to change while serving a FLAC file.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FlacPictureFix {
    patches: Vec<BytePatch>,
}

/// One byte of the file, served as `value`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BytePatch {
    offset: u64,
    value: u8,
}

impl FlacPictureFix {
    /// Reads the metadata block headers of the FLAC file `file` (from its
    /// start, after an ID3v2 tag if there is one). Anything unexpected,
    /// or a read error, leaves the file as it is.
    pub async fn read<F>(file: &mut F) -> Self
    where
        F: AsyncRead + AsyncSeek + Unpin,
    {
        Self {
            patches: empty_mime_pictures(file).await.unwrap_or_default(),
        }
    }

    /// `inner`, which reads the file from byte `start`, with the fix
    /// applied.
    pub fn reader<R>(self, inner: R, start: u64) -> FixedReader<R> {
        FixedReader {
            inner,
            position: start,
            patches: self.patches,
        }
    }
}

async fn empty_mime_pictures<F>(file: &mut F) -> io::Result<Vec<BytePatch>>
where
    F: AsyncRead + AsyncSeek + Unpin,
{
    let mut patches = Vec::new();
    let mut start = 0_u64;
    let mut marker = [0_u8; 4];
    file.seek(SeekFrom::Start(0)).await?;
    file.read_exact(&mut marker).await?;
    if marker[..3] == *b"ID3" {
        let mut header = [0_u8; 6];
        file.read_exact(&mut header).await?;
        let size = header[2..]
            .iter()
            .fold(0_u64, |size, byte| (size << 7) | u64::from(byte & 0x7f));
        start = 10 + size;
        file.seek(SeekFrom::Start(start)).await?;
        file.read_exact(&mut marker).await?;
    }
    if marker != *b"fLaC" {
        return Ok(patches);
    }
    let mut offset = start + 4;
    for _ in 0..MAX_BLOCKS {
        let mut header = [0_u8; 4];
        file.seek(SeekFrom::Start(offset)).await?;
        file.read_exact(&mut header).await?;
        let length = u64::from(u32::from_be_bytes([0, header[1], header[2], header[3]]));
        if header[0] & !LAST_BLOCK == PICTURE {
            let mut start_of_picture = [0_u8; 8];
            file.read_exact(&mut start_of_picture).await?;
            let mime_length = u32::from_be_bytes([
                start_of_picture[4],
                start_of_picture[5],
                start_of_picture[6],
                start_of_picture[7],
            ]);
            if mime_length == 0 {
                patches.push(BytePatch {
                    offset,
                    value: (header[0] & LAST_BLOCK) | PADDING,
                });
            }
        }
        if header[0] & LAST_BLOCK != 0 {
            break;
        }
        offset += 4 + length;
    }
    Ok(patches)
}

/// A reader of the file from some byte on, with the fix's bytes changed.
pub struct FixedReader<R> {
    inner: R,
    /// The file offset of the next byte read.
    position: u64,
    patches: Vec<BytePatch>,
}

impl<R: AsyncRead + Unpin> AsyncRead for FixedReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let polled = Pin::new(&mut self.inner).poll_read(context, buffer);
        if let Poll::Ready(Ok(())) = polled {
            let read = buffer.filled().len() - before;
            let first = self.position;
            let end = first + read as u64;
            for patch in &self.patches {
                if (first..end).contains(&patch.offset) {
                    let index = before + usize::try_from(patch.offset - first).unwrap_or(0);
                    buffer.filled_mut()[index] = patch.value;
                }
            }
            self.position = end;
        }
        polled
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use tokio::io::AsyncReadExt;

    use super::FlacPictureFix;

    /// A FLAC header: STREAMINFO, then a picture with `mime`, then
    /// padding (the last block), then `audio`.
    fn flac(id3: bool, mime: &str, audio: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        if id3 {
            bytes.extend_from_slice(b"ID3\x04\x00\x00\x00\x00\x00\x05abcde");
        }
        bytes.extend_from_slice(b"fLaC");
        bytes.extend_from_slice(&[0, 0, 0, 34]);
        bytes.extend_from_slice(&[0; 34]);
        let mut picture = Vec::new();
        picture.extend_from_slice(&3_u32.to_be_bytes());
        picture.extend_from_slice(&u32::try_from(mime.len()).expect("short").to_be_bytes());
        picture.extend_from_slice(mime.as_bytes());
        picture.extend_from_slice(&[0; 24]);
        let length = u32::try_from(picture.len()).expect("short").to_be_bytes();
        bytes.extend_from_slice(&[6, length[1], length[2], length[3]]);
        bytes.extend_from_slice(&picture);
        bytes.extend_from_slice(&[0x81, 0, 0, 4, 0, 0, 0, 0]);
        bytes.extend_from_slice(audio);
        bytes
    }

    async fn served(bytes: &[u8], start: usize) -> Vec<u8> {
        let fix = FlacPictureFix::read(&mut Cursor::new(bytes.to_vec())).await;
        let mut reader = fix.reader(Cursor::new(bytes[start..].to_vec()), start as u64);
        let mut out = Vec::new();
        let mut chunk = [0_u8; 7];
        loop {
            let read = reader.read(&mut chunk).await.expect("read");
            if read == 0 {
                return out;
            }
            out.extend_from_slice(&chunk[..read]);
        }
    }

    #[tokio::test]
    async fn a_picture_without_a_mime_type_is_served_as_padding() {
        for id3 in [false, true] {
            let original = flac(id3, "", b"frames");
            let header = original
                .windows(4)
                .position(|window| window == b"fLaC")
                .expect("marker")
                + 4
                + 38;
            let mut expected = original.clone();
            expected[header] = 1;
            assert_eq!(served(&original, 0).await, expected, "id3 {id3}");
            assert_eq!(
                served(&original, header - 3).await,
                expected[header - 3..],
                "a range across the block's header"
            );
            assert_eq!(
                served(&original, header + 1).await,
                original[header + 1..],
                "a range after it"
            );
        }
    }

    #[tokio::test]
    async fn other_files_are_served_as_they_are() {
        let with_mime = flac(false, "image/jpeg", b"frames");
        assert_eq!(served(&with_mime, 0).await, with_mime);
        let not_flac = b"OggS and more bytes than a header".to_vec();
        assert_eq!(served(&not_flac, 0).await, not_flac);
        let short = b"fLa".to_vec();
        assert_eq!(served(&short, 0).await, short);
    }
}
