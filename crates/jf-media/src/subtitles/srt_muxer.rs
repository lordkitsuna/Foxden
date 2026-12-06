//! `SrtMuxer`: ffmpeg's `srt` muxer (libavformat `srtenc.c`) for copied
//! SubRip packets: a counter, `HH:MM:SS,mmm --> HH:MM:SS,mmm`, the packet
//! as it is and a blank line; times in milliseconds.

use std::fmt::Write;

/// The muxer's output so far.
#[derive(Debug, Default)]
pub struct SrtMuxer {
    index: i32,
    out: Vec<u8>,
    /// The last start written (`last_mux_dts`; subtitle packets have
    /// `dts == pts`).
    last_start: Option<i64>,
}

impl SrtMuxer {
    #[must_use]
    pub fn new() -> Self {
        Self {
            index: 1,
            out: Vec::new(),
            last_start: None,
        }
    }

    /// One packet at `start_ms` lasting `duration_ms`. A start before the
    /// previous one is moved up to it (ffmpeg's "Non-monotonic DTS" fix);
    /// packets without a start or with a negative duration are skipped
    /// ("Insufficient timestamps").
    pub fn write_packet(&mut self, start_ms: Option<i64>, duration_ms: i64, data: &[u8]) {
        let start_ms = match (start_ms, self.last_start) {
            (Some(start), Some(last)) => Some(start.max(last)),
            (start, _) => start,
        };
        self.last_start = start_ms;
        let Some(start) = start_ms.filter(|_| duration_ms >= 0) else {
            return;
        };
        let end = start + duration_ms;
        let mut line = format!("{}\n", self.index);
        let _ = writeln!(line, "{} --> {}", clock(start), clock(end));
        self.out.extend_from_slice(line.as_bytes());
        self.out.extend_from_slice(data);
        self.out.extend_from_slice(b"\n\n");
        self.index += 1;
    }

    /// The file.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.out
    }
}

/// `%02d:%02d:%02d,%03d` of C's truncating division (signs as C prints
/// them).
fn clock(ms: i64) -> String {
    #[expect(clippy::cast_possible_truncation, reason = "C's (int) casts")]
    let (hours, minutes, seconds, millis) = (
        (ms / 3_600_000) as i32,
        ((ms / 60_000) as i32) % 60,
        ((ms / 1000) as i32) % 60,
        (ms % 1000) as i32,
    );
    format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
}

#[cfg(test)]
mod tests {
    use super::SrtMuxer;

    #[test]
    fn packets() {
        let mut muxer = SrtMuxer::new();
        muxer.write_packet(Some(521), 1000, b"Hello");
        muxer.write_packet(None, 1000, b"lost");
        muxer.write_packet(Some(3_725_004), 0, b"A\r\nB");
        muxer.write_packet(Some(5), 10, b"early");
        assert_eq!(
            muxer.into_bytes(),
            b"1\n00:00:00,521 --> 00:00:01,521\nHello\n\n2\n01:02:05,004 --> 01:02:05,004\nA\r\nB\n\n\
              3\n01:02:05,004 --> 01:02:05,014\nearly\n\n"
        );
    }
}
