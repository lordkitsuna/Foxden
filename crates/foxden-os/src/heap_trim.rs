//! Handing freed heap memory back to the system (ADR 0084). glibc's
//! malloc keeps what threads free in their arenas for reuse and returns
//! pages unasked only from the top of a heap: after the scan of a large
//! library the server stayed at 640 MiB while idle, most of it free.
//! `malloc_trim` returns the free pages of every arena, from their middle
//! too, and `mallinfo2` tells how much is free. With another C library
//! (musl) or system both do nothing.

/// Free heap that grew by this much over its low point is trimmed.
pub const TRIM_GROWTH: usize = 64 * 1024 * 1024;

/// Decides when to trim, from samples of the free heap bytes: memory
/// used and freed again is resident, so free bytes rising above their
/// lowest since the last trim are memory the system could have back.
#[derive(Debug, Default)]
pub struct HeapTrimmer {
    /// The fewest free bytes seen since the last trim (or the start).
    low: Option<usize>,
}

impl HeapTrimmer {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether to trim now, with `free` heap bytes.
    pub fn should_trim(&mut self, free: usize) -> bool {
        let low = self.low.map_or(free, |low| low.min(free));
        self.low = Some(low);
        free.saturating_sub(low) >= TRIM_GROWTH
    }

    /// After a trim leaving `free` bytes: they are no longer resident.
    pub fn trimmed(&mut self, free: usize) {
        self.low = Some(free);
    }
}

/// The resident memory before and after a trim, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrimReport {
    pub resident_before: Option<u64>,
    pub resident_after: Option<u64>,
}

/// The bytes glibc's malloc holds free in all arenas (`fordblks`);
/// `None` without glibc.
#[must_use]
pub fn free_heap_bytes() -> Option<usize> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        Some(glibc_free_bytes())
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        None
    }
}

/// Returns the free heap pages to the system, blocking for the walk over
/// the arenas (milliseconds); run it off the async threads.
#[must_use]
pub fn trim_free_heap() -> TrimReport {
    let resident_before = resident_bytes();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    glibc_trim();
    TrimReport {
        resident_before,
        resident_after: resident_bytes(),
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[expect(unsafe_code, reason = "libc has no safe wrapper for mallinfo2")]
fn glibc_free_bytes() -> usize {
    // SAFETY: mallinfo2 takes no arguments and returns a struct by value;
    // it reads only malloc's own state, under malloc's locks.
    let info = unsafe { libc::mallinfo2() };
    info.fordblks
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[expect(unsafe_code, reason = "libc has no safe wrapper for malloc_trim")]
fn glibc_trim() {
    // SAFETY: malloc_trim takes an integer (the bytes to keep at the top
    // of the main heap) and touches only malloc's own free chunks, under
    // malloc's locks; any thread may call it at any time.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// `VmRSS` of this process, from `/proc/self/status`.
fn resident_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
    let kibibytes: u64 = line
        .trim_start_matches("VmRSS:")
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()?;
    Some(kibibytes * 1024)
}

#[cfg(test)]
mod tests {
    use super::HeapTrimmer;
    use super::TRIM_GROWTH;

    const MIB: usize = 1024 * 1024;

    #[test]
    fn trims_once_free_memory_grew_over_its_low_point() {
        let mut trimmer = HeapTrimmer::new();
        assert!(
            !trimmer.should_trim(500 * MIB),
            "the first sample is the low point"
        );
        assert!(!trimmer.should_trim(100 * MIB), "used again: a lower point");
        assert!(!trimmer.should_trim(100 * MIB + TRIM_GROWTH - 1));
        assert!(trimmer.should_trim(100 * MIB + TRIM_GROWTH), "freed again");
        trimmer.trimmed(170 * MIB);
        assert!(
            !trimmer.should_trim(170 * MIB),
            "trimmed memory stays free but is not resident"
        );
        assert!(!trimmer.should_trim(20 * MIB));
        assert!(trimmer.should_trim(20 * MIB + TRIM_GROWTH));
    }

    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    #[test]
    fn freed_memory_goes_back_to_the_system() {
        // Many small blocks (below the mmap threshold) freed but the last,
        // which pins the top of the heap: only malloc_trim returns the
        // pages under it.
        let mut blocks: Vec<Vec<u8>> = (0..4096).map(|_| vec![1_u8; 32 * 1024]).collect();
        let pin = blocks.pop();
        drop(blocks);
        let free = super::free_heap_bytes().expect("glibc");
        assert!(free >= 100 * MIB, "{free} bytes free after the drop");
        let report = super::trim_free_heap();
        let before = report.resident_before.expect("resident before");
        let after = report.resident_after.expect("resident after");
        assert!(
            after + 64 * 1024 * 1024 <= before,
            "resident {before} before, {after} after"
        );
        drop(pin);
    }
}
