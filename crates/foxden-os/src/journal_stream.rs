//! Whether standard output goes to the systemd journal: systemd sets
//! `JOURNAL_STREAM` to the device and inode of the stream it connects
//! (`device:inode`), and a program whose stdout is still that stream
//! may leave out what the journal adds itself (timestamps, colours).

use std::io;

/// Whether stdout is the journal stream `JOURNAL_STREAM` names.
#[must_use]
pub fn stdout_is_journal() -> bool {
    let Some(stream) = std::env::var("JOURNAL_STREAM").ok() else {
        return false;
    };
    match rustix::fs::fstat(io::stdout()) {
        Ok(stat) => names_stream(&stream, stat.st_dev, stat.st_ino),
        Err(_) => false,
    }
}

/// Whether `JOURNAL_STREAM`'s `value` names this device and inode.
fn names_stream(value: &str, device: u64, inode: u64) -> bool {
    let Some((named_device, named_inode)) = value.split_once(':') else {
        return false;
    };
    named_device.parse::<u64>().ok() == Some(device)
        && named_inode.parse::<u64>().ok() == Some(inode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stream_is_matched_by_device_and_inode() {
        assert!(names_stream("8:1234", 8, 1234), "the same stream");
        assert!(!names_stream("8:1234", 8, 1235), "another inode");
        assert!(!names_stream("9:1234", 8, 1234), "another device");
        assert!(!names_stream("8", 8, 1234), "malformed");
    }
}
