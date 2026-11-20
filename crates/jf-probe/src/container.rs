//! `Container`: which container a file is, from its first bytes.

/// A container format, as far as the first bytes tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    /// ISO base media (MP4, MOV, M4A, 3GP): a known top-level box first.
    Mp4,
    /// EBML: Matroska or WebM (the DocType tells which).
    Matroska,
    /// MPEG transport stream, 188-byte packets.
    MpegTs,
    /// Blu-ray transport stream: 192-byte packets with a 4-byte prefix.
    M2Ts,
    Avi,
    Wav,
    Flac,
    Ogg,
    Asf,
    /// MP3 with an ID3v2 tag or an MPEG audio frame header.
    Mp3,
    Unknown,
}

/// How many bytes `sniff` wants (it copes with fewer).
pub const SNIFF_LENGTH: usize = 1024;

/// The container of a file starting with `head`.
#[must_use]
pub fn sniff(head: &[u8]) -> Container {
    let starts = |prefix: &[u8]| head.starts_with(prefix);
    if head.len() >= 8 && is_mp4_box(&head[4..8]) {
        return Container::Mp4;
    }
    if starts(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Container::Matroska;
    }
    if head.len() >= 12 && (starts(b"RF64") || starts(b"BW64")) && &head[8..12] == b"WAVE" {
        return Container::Wav;
    }
    if head.len() >= 12 && starts(b"RIFF") {
        match &head[8..12] {
            b"AVI " => return Container::Avi,
            b"WAVE" => return Container::Wav,
            _ => {}
        }
    }
    if starts(b"fLaC") {
        return Container::Flac;
    }
    if starts(b"OggS") {
        return Container::Ogg;
    }
    if starts(&[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11]) {
        return Container::Asf;
    }
    if packets_at(head, 0, 188) {
        return Container::MpegTs;
    }
    if packets_at(head, 4, 192) {
        return Container::M2Ts;
    }
    if starts(b"ID3") || (head.len() >= 2 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0) {
        return Container::Mp3;
    }
    Container::Unknown
}

/// Box types that start ISO base media files.
fn is_mp4_box(kind: &[u8]) -> bool {
    matches!(
        kind,
        b"ftyp" | b"moov" | b"mdat" | b"free" | b"skip" | b"wide" | b"pnot" | b"styp"
    )
}

/// Sync bytes (0x47) at `offset` in at least three consecutive packets.
fn packets_at(head: &[u8], offset: usize, size: usize) -> bool {
    (0..3).all(|packet| head.get(offset + packet * size) == Some(&0x47))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_signatures() {
        let mut mp4 = vec![0, 0, 0, 32];
        mp4.extend_from_slice(b"ftypisom");
        assert_eq!(sniff(&mp4), Container::Mp4);
        assert_eq!(sniff(&[0x1A, 0x45, 0xDF, 0xA3, 0x01]), Container::Matroska);
        assert_eq!(sniff(b"RIFF\0\0\0\0AVI LIST"), Container::Avi);
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVEfmt "), Container::Wav);
        assert_eq!(sniff(b"RF64\xFF\xFF\xFF\xFFWAVEds64"), Container::Wav);
        assert_eq!(sniff(b"fLaC\0\0\0\x22"), Container::Flac);
        assert_eq!(sniff(b"ID3\x04\0"), Container::Mp3);
        let mut ts = vec![0_u8; 188 * 3];
        for packet in 0..3 {
            ts[packet * 188] = 0x47;
        }
        assert_eq!(sniff(&ts), Container::MpegTs);
        let mut m2ts = vec![0_u8; 192 * 3];
        for packet in 0..3 {
            m2ts[4 + packet * 192] = 0x47;
        }
        assert_eq!(sniff(&m2ts), Container::M2Ts);
        assert_eq!(sniff(b"hello world"), Container::Unknown);
        assert_eq!(sniff(&[]), Container::Unknown);
    }
}
