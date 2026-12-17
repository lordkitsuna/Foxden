//! Readahead hints. A streamed file is read once from start to end;
//! `POSIX_FADV_SEQUENTIAL` tells the kernel so, and Linux doubles the
//! file's readahead window: fewer, larger reads, which matters most for
//! several streams from one spinning disk (each switch between them is
//! a seek). Not for probes, which jump between a file's headers and its
//! index.

use std::os::fd::AsFd;

/// Tells the kernel `file` will be read sequentially. A failure only
/// loses the hint.
pub fn advise_sequential(file: impl AsFd) {
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::Advice;

        if let Err(error) = rustix::fs::fadvise(file, 0, None, Advice::Sequential) {
            tracing::debug!(%error, "cannot give a readahead hint");
        }
    }
    #[cfg(not(target_os = "linux"))]
    drop(file);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_take_the_hint() {
        let file = std::fs::File::open("/proc/self/exe").expect("our own executable");
        advise_sequential(&file);
        let path = std::env::temp_dir().join(format!("foxden-readahead-{}", std::process::id()));
        std::fs::write(&path, vec![0_u8; 4096]).expect("a file");
        let regular = std::fs::File::open(&path).expect("the file");
        #[cfg(target_os = "linux")]
        rustix::fs::fadvise(&regular, 0, None, rustix::fs::Advice::Sequential)
            .expect("Linux takes the hint for a regular file");
        advise_sequential(&regular);
        drop(std::fs::remove_file(&path));
    }
}
