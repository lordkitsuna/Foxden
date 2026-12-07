//! The host's cores: logical (what the scheduler runs, for `-threads`) and
//! physical (what encoders really scale with, for sizing worker groups).

use std::collections::HashSet;

/// Logical cores (hardware threads).
#[must_use]
pub fn logical() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

/// Physical cores: distinct (package, core) pairs in `/proc/cpuinfo`, so
/// that hyperthreads count once; the logical count where that is not
/// readable (other systems, containers that hide it).
#[must_use]
pub fn physical() -> usize {
    std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| physical_in(&info))
        .unwrap_or_else(logical)
        .min(logical())
}

/// The physical cores listed in a `/proc/cpuinfo` text, if it names them.
fn physical_in(info: &str) -> Option<usize> {
    let mut cores = HashSet::new();
    for processor in info.split("\n\n") {
        let field = |name: &str| {
            processor.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                (key.trim() == name).then(|| value.trim().to_owned())
            })
        };
        if let Some(core) = field("core id") {
            cores.insert((field("physical id").unwrap_or_default(), core));
        }
    }
    (!cores.is_empty()).then_some(cores.len())
}

#[cfg(test)]
mod tests {
    use super::physical_in;

    #[test]
    fn hyperthreads_count_once() {
        let mut info = String::new();
        for (processor, package, core) in [
            (0, 0, 0),
            (1, 0, 1),
            (2, 0, 0),
            (3, 0, 1),
            (4, 1, 0),
            (5, 1, 0),
        ] {
            info.push_str(&format!(
                "processor\t: {processor}\nphysical id\t: {package}\ncore id\t\t: {core}\n\n"
            ));
        }
        assert_eq!(
            physical_in(&info),
            Some(3),
            "two cores of package 0, one of package 1"
        );
        assert_eq!(
            physical_in("processor\t: 0\nmodel name\t: x\n"),
            None,
            "not named"
        );
    }

    #[test]
    fn never_more_than_logical() {
        assert!(super::physical() >= 1 && super::physical() <= super::logical());
    }
}
