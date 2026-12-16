//! `GetMpegTimestamp`: whether an MPEG-TS file's packets carry a 4-byte
//! timestamp prefix (192-byte M2TS packets), from its first 197 bytes.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use foxden_core::TransportStreamTimestamp;

/// TS sync byte.
const SYNC: u8 = 0x47;

/// The timestamp kind of the file at `path`; `None` when it can't be read
/// (Jellyfin logs and leaves it unset).
#[must_use]
pub fn file_timestamp(path: &Path) -> Option<TransportStreamTimestamp> {
    let mut head = [0_u8; 197];
    File::open(path).ok()?.read_exact(&mut head).ok()?;
    Some(timestamp(&head))
}

/// The kind from the first 197 bytes: a sync byte first means plain
/// 188-byte packets; sync bytes at 4 and 196 mean prefixed packets, whose
/// first prefix is zero or not.
#[must_use]
pub fn timestamp(head: &[u8; 197]) -> TransportStreamTimestamp {
    if head[0] == SYNC || head[4] != SYNC || head[196] != SYNC {
        TransportStreamTimestamp::None
    } else if head[..4] == [0; 4] {
        TransportStreamTimestamp::Zero
    } else {
        TransportStreamTimestamp::Valid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        let mut head = [0_u8; 197];
        head[0] = SYNC;
        assert_eq!(timestamp(&head), TransportStreamTimestamp::None);
        head[0] = 0;
        head[4] = SYNC;
        head[196] = SYNC;
        assert_eq!(timestamp(&head), TransportStreamTimestamp::Zero);
        head[1] = 9;
        assert_eq!(timestamp(&head), TransportStreamTimestamp::Valid);
    }
}
