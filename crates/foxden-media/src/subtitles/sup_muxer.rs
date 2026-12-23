//! `SupMuxer`: ffmpeg's `sup` muxer (`supenc.c`) behind the ffmpeg CLI,
//! for PGS copies: every segment of a packet (mkvmerge and ffmpeg's
//! Matroska muxer store a display set's segments in one block) written
//! with a `PG` header carrying the packet's times in 90 kHz units,
//! truncated to 32 bits.

/// PGS times are 90 kHz.
pub const TIME_BASE_DENOMINATOR: i64 = 90_000;

/// The `.sup` file being written.
#[derive(Debug, Default)]
pub struct SupMuxer {
    out: Vec<u8>,
    /// The last time written (`last_mux_dts`; subtitle packets have
    /// `dts == pts`).
    last: Option<i64>,
}

impl SupMuxer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One packet at `pts` (90 kHz). A time before the previous one is
    /// moved up to it (the CLI's "Non-monotonic DTS" fix; equal times are
    /// allowed, `AVFMT_TS_NONSTRICT`); a packet without a time is written
    /// at 0. Segments are written until one runs past the packet's end,
    /// where ffmpeg stops with an error.
    pub fn write_packet(&mut self, pts: Option<i64>, data: &[u8]) {
        let pts = match (pts, self.last) {
            (Some(pts), Some(last)) => Some(pts.max(last)),
            (pts, _) => pts,
        };
        if pts.is_some() {
            self.last = pts;
        }
        // `uint32_t pts = pkt->pts`: the low 32 bits.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "as C converts"
        )]
        let time = pts.unwrap_or(0) as u32;
        let mut rest = data;
        while rest.len() > 2 {
            let length = usize::from(u16::from_be_bytes([rest[1], rest[2]])) + 3;
            let Some(segment) = rest.get(..length) else {
                return;
            };
            self.out.extend_from_slice(b"PG");
            self.out.extend_from_slice(&time.to_be_bytes());
            self.out.extend_from_slice(&time.to_be_bytes());
            self.out.extend_from_slice(segment);
            rest = &rest[length..];
        }
    }

    /// The `.sup` file.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.out
    }

    /// How many bytes are waiting to be taken.
    #[must_use]
    pub fn buffered(&self) -> usize {
        self.out.len()
    }

    /// The bytes written since the last take (the file goes on after
    /// them).
    pub fn take_bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::SupMuxer;

    #[test]
    fn segments_get_headers() {
        let mut muxer = SupMuxer::new();
        // Two segments in one packet: an END (no payload) after a 2-byte one.
        muxer.write_packet(Some(90_000), &[0x16, 0, 2, 0xAA, 0xBB, 0x80, 0, 0]);
        // Earlier than the last: moved up; then a cut-off segment.
        muxer.write_packet(Some(10), &[0x80, 0, 0, 0x15, 0, 9, 1]);
        let ninety = [0, 1, 0x5F, 0x90];
        let mut expected = Vec::new();
        for segment in [&[0x16, 0, 2, 0xAA, 0xBB][..], &[0x80, 0, 0], &[0x80, 0, 0]] {
            expected.extend_from_slice(b"PG");
            expected.extend_from_slice(&ninety);
            expected.extend_from_slice(&ninety);
            expected.extend_from_slice(segment);
        }
        assert_eq!(muxer.into_bytes(), expected);
    }
}
