//! `BoxWriter`: ISO base media boxes written into a buffer, each box's
//! size filled in when it closes.

/// A buffer of boxes being written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoxWriter {
    bytes: Vec<u8>,
    /// Where each open box starts.
    open: Vec<usize>,
}

impl BoxWriter {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens a box of `kind`; its size is written by [`Self::close`].
    pub fn open(&mut self, kind: &[u8; 4]) {
        self.open.push(self.bytes.len());
        self.bytes.extend_from_slice(&[0; 4]);
        self.bytes.extend_from_slice(kind);
    }

    /// Opens a full box (version and flags after the type).
    pub fn open_full(&mut self, kind: &[u8; 4], version: u8, flags: u32) {
        self.open(kind);
        self.u32((u32::from(version) << 24) | (flags & 0x00FF_FFFF));
    }

    /// Closes the innermost open box.
    ///
    /// # Panics
    /// No box is open, or the box is 4 GiB or larger (boxes written here
    /// are small).
    pub fn close(&mut self) {
        let start = self.open.pop().expect("close follows open");
        let size = u32::try_from(self.bytes.len() - start).expect("boxes written here are small");
        self.bytes[start..start + 4].copy_from_slice(&size.to_be_bytes());
    }

    /// A whole box with `payload`.
    pub fn leaf(&mut self, kind: &[u8; 4], payload: &[u8]) {
        self.open(kind);
        self.bytes(payload);
        self.close();
    }

    pub fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub fn u16(&mut self, value: u16) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    pub fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    pub fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    pub fn bytes(&mut self, value: &[u8]) {
        self.bytes.extend_from_slice(value);
    }

    /// `count` zero bytes.
    pub fn zeros(&mut self, count: usize) {
        self.bytes.resize(self.bytes.len() + count, 0);
    }

    /// The bytes written.
    ///
    /// # Panics
    /// A box is still open.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        assert!(self.open.is_empty(), "{} boxes left open", self.open.len());
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::BoxWriter;

    #[test]
    fn nested_boxes_get_their_sizes() {
        let mut writer = BoxWriter::new();
        writer.open(b"moov");
        writer.open_full(b"mvhd", 1, 2);
        writer.u16(7);
        writer.close();
        writer.leaf(b"free", &[]);
        writer.close();
        let bytes = writer.into_bytes();
        assert_eq!(
            bytes,
            [
                0, 0, 0, 30, b'm', b'o', b'o', b'v', 0, 0, 0, 14, b'm', b'v', b'h', b'd', 1, 0, 0,
                2, 0, 7, 0, 0, 0, 8, b'f', b'r', b'e', b'e'
            ]
        );
    }
}
