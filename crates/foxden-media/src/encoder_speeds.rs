//! `EncoderSpeeds`: how fast this host encodes, learned from its software
//! x264/x265 encodes (ADR 0025): per output height class, source codec,
//! encoder, preset, number of other encodes running and number of
//! segment-parallel workers (ADR 0024), the speed in times real time (an
//! average weighted towards recent runs; for a group, each worker's). Kept
//! in a small text file in the data folder whose first line names the
//! host (CPU, cores, ffmpeg version); a different host starts empty.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use crate::encoder_preset::EncoderPreset;

/// How much a new run counts against what is known.
const NEW_WEIGHT: f32 = 0.3;
/// Output heights are grouped up to these.
const HEIGHT_CLASSES: [i32; 6] = [480, 720, 1080, 1440, 2160, 4320];
const HEADER: &str = "# Foxden encoder speeds\t";

/// What a speed is about.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SpeedKey {
    /// The output height rounded up to 480, 720, 1080, 1440, 2160 or 4320.
    pub height_class: i32,
    pub source_codec: String,
    pub encoder: String,
    pub preset: EncoderPreset,
    /// Other encodes running when it started, 3 meaning three or more.
    pub others: u8,
    /// The segment-parallel workers encoding it (1: one ffmpeg).
    pub workers: u8,
}

impl SpeedKey {
    /// The class of an output `height`.
    #[must_use]
    pub fn height_class(height: i32) -> i32 {
        HEIGHT_CLASSES
            .iter()
            .copied()
            .find(|class| height <= *class)
            .unwrap_or(i32::MAX)
    }

    /// The bucket of `count` other encodes.
    #[must_use]
    pub fn others(count: usize) -> u8 {
        u8::try_from(count.min(3)).unwrap_or(3)
    }

    /// The bucket of `count` workers (1 for a single ffmpeg).
    #[must_use]
    pub fn workers(count: usize) -> u8 {
        u8::try_from(count.max(1)).unwrap_or(u8::MAX)
    }

    /// The same key for another preset.
    #[must_use]
    pub fn with_preset(&self, preset: EncoderPreset) -> Self {
        Self {
            preset,
            ..self.clone()
        }
    }

    fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            self.height_class,
            self.source_codec,
            self.encoder,
            self.preset.x26x_name(),
            self.others,
            self.workers
        )
    }

    /// The key fields of a line: six, or five from before workers were
    /// kept (one ffmpeg).
    fn from_fields(fields: &[&str]) -> Option<Self> {
        let (height, source, encoder, preset, others, workers) = match fields {
            [height, source, encoder, preset, others] => {
                (height, source, encoder, preset, others, &"1")
            }
            [height, source, encoder, preset, others, workers] => {
                (height, source, encoder, preset, others, workers)
            }
            _ => return None,
        };
        Some(Self {
            height_class: height.parse().ok()?,
            source_codec: (*source).to_owned(),
            encoder: (*encoder).to_owned(),
            preset: EncoderPreset::from_x26x_name(preset)?,
            others: others.parse().ok()?,
            workers: workers.parse().ok()?,
        })
    }
}

/// Where a job's speed is learned.
#[derive(Debug, Clone)]
pub struct SpeedLearning {
    pub store: Arc<EncoderSpeeds>,
    pub key: SpeedKey,
}

/// The same store (by identity) and key.
impl PartialEq for SpeedLearning {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.store, &other.store) && self.key == other.key
    }
}

impl Eq for SpeedLearning {}

/// A learned speed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Speed {
    /// Times real time.
    pub speed: f32,
    pub runs: u32,
}

/// The host's speeds.
#[derive(Debug, Default)]
pub struct EncoderSpeeds {
    /// Where they are kept (none: in memory only).
    path: Option<PathBuf>,
    host: String,
    speeds: Mutex<BTreeMap<SpeedKey, Speed>>,
    /// The file's turn: one write at a time, in the order the runs were
    /// learned (two at once shared the `.partial` file, and the older
    /// text could be renamed last).
    writing: Mutex<()>,
}

impl EncoderSpeeds {
    /// The speeds kept at `path` for `host` (empty when the file is
    /// missing, unreadable or about another host).
    #[must_use]
    pub fn open(path: &Path, host: &str) -> Self {
        let mut speeds = BTreeMap::new();
        if let Ok(text) = fs::read_to_string(path)
            && let Some((first, rest)) = text.split_once('\n')
            && first.strip_prefix(HEADER) == Some(host)
        {
            for line in rest.lines() {
                let fields: Vec<&str> = line.split('\t').collect();
                // The key, then the speed and the runs.
                let Some((key_fields, [speed, runs])) = fields.split_last_chunk::<2>() else {
                    continue;
                };
                let (Some(key), Ok(speed), Ok(runs)) = (
                    SpeedKey::from_fields(key_fields),
                    speed.parse::<f32>(),
                    runs.parse::<u32>(),
                ) else {
                    continue;
                };
                speeds.insert(key, Speed { speed, runs });
            }
        }
        Self {
            path: Some(path.to_path_buf()),
            host: host.to_owned(),
            speeds: Mutex::new(speeds),
            writing: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<SpeedKey, Speed>> {
        self.speeds
            .lock()
            .expect("no code panics while holding the encoder speeds")
    }

    fn writing_turn(&self) -> MutexGuard<'_, ()> {
        self.writing
            .lock()
            .expect("no code panics while writing the encoder speeds")
    }

    /// The speed learned for `key`.
    #[must_use]
    pub fn speed(&self, key: &SpeedKey) -> Option<Speed> {
        self.lock().get(key).copied()
    }

    /// Learns a run of `key` at `speed` and keeps the file up to date.
    pub fn record(&self, key: SpeedKey, speed: f32) {
        let _writing = self.writing_turn();
        let text = {
            let mut speeds = self.lock();
            let entry = speeds.entry(key).or_insert(Speed { speed, runs: 0 });
            if entry.runs > 0 {
                entry.speed += NEW_WEIGHT * (speed - entry.speed);
            }
            entry.runs = entry.runs.saturating_add(1);
            self.text(&speeds)
        };
        if let Some(path) = &self.path
            && let Err(error) = write_atomically(path, &text)
        {
            tracing::warn!(%error, path = %path.display(), "cannot keep the encoder speeds");
        }
    }

    fn text(&self, speeds: &BTreeMap<SpeedKey, Speed>) -> String {
        let mut text = format!("{HEADER}{}\n", self.host);
        for (key, speed) in speeds {
            let _ = writeln!(text, "{}\t{}\t{}", key.line(), speed.speed, speed.runs);
        }
        text
    }
}

fn write_atomically(path: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let partial = path.with_extension("partial");
    fs::write(&partial, text)?;
    fs::rename(&partial, path)
}

/// What names this host: CPU model, cores and the ffmpeg version.
#[must_use]
pub fn host_fingerprint(ffmpeg_version: &[u32]) -> String {
    let model = fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|info| {
            info.lines()
                .find(|line| line.starts_with("model name"))
                .and_then(|line| line.split_once(':'))
                .map(|(_, model)| model.trim().to_owned())
        })
        .unwrap_or_default();
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let version: Vec<String> = ffmpeg_version.iter().map(ToString::to_string).collect();
    format!("{model}; {cores} cores; ffmpeg {}", version.join("."))
}

#[cfg(test)]
mod tests {
    use super::EncoderSpeeds;
    use super::SpeedKey;
    use crate::encoder_preset::EncoderPreset;

    fn key(preset: EncoderPreset) -> SpeedKey {
        SpeedKey {
            height_class: SpeedKey::height_class(700),
            source_codec: "hevc".to_owned(),
            encoder: "libx264".to_owned(),
            preset,
            others: SpeedKey::others(5),
            workers: 1,
        }
    }

    #[test]
    fn learned_and_kept() {
        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("encoder-speeds.txt");
        let speeds = EncoderSpeeds::open(&path, "host A");
        assert_eq!(key(EncoderPreset::Medium).height_class, 720);
        assert_eq!(key(EncoderPreset::Medium).others, 3);
        speeds.record(key(EncoderPreset::Medium), 3.0);
        speeds.record(key(EncoderPreset::Medium), 2.0);
        let learned = speeds.speed(&key(EncoderPreset::Medium)).expect("learned");
        assert!(
            (learned.speed - 2.7).abs() < 1e-4,
            "weighted towards the past: {learned:?}"
        );
        assert_eq!(learned.runs, 2);
        let again = EncoderSpeeds::open(&path, "host A");
        assert_eq!(
            again.speed(&key(EncoderPreset::Medium)),
            Some(learned),
            "kept in the file"
        );
        let other = EncoderSpeeds::open(&path, "host B");
        assert_eq!(
            other.speed(&key(EncoderPreset::Medium)),
            None,
            "another host starts empty"
        );
    }

    #[test]
    fn lines_from_before_workers_mean_one_ffmpeg() {
        let temp = tempfile::tempdir().expect("temp dir");
        let path = temp.path().join("encoder-speeds.txt");
        std::fs::write(
            &path,
            "# Foxden encoder speeds\thost A\n720\thevc\tlibx264\tmedium\t3\t2.5\t4\n",
        )
        .expect("old file");
        let speeds = EncoderSpeeds::open(&path, "host A");
        let learned = speeds.speed(&key(EncoderPreset::Medium)).expect("read");
        assert!((learned.speed - 2.5).abs() < 1e-6);
        assert_eq!(learned.runs, 4);

        let group = SpeedKey {
            workers: SpeedKey::workers(3),
            ..key(EncoderPreset::Medium)
        };
        assert_eq!(speeds.speed(&group), None, "a group is not one ffmpeg");
        speeds.record(group.clone(), 1.5);
        let again = EncoderSpeeds::open(&path, "host A");
        assert_eq!(again.speed(&group).map(|speed| speed.runs), Some(1));
        assert_eq!(again.speed(&key(EncoderPreset::Medium)), Some(learned));
    }
}
