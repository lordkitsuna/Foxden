//! `FfmpegProgress`: what `JobLogger.ParseLogLine` reads from a line of
//! ffmpeg's stderr. The line is split on single spaces, so padded values
//! (`size=     256KiB`, `bitrate=   0.0kbits/s`) give a bare `size=` and
//! are not read, as in Jellyfin.

const TICKS_PER_MILLISECOND: f64 = 10_000.0;

/// The progress one line reports.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FfmpegProgress {
    pub framerate: Option<f32>,
    /// Of the run time, with the request's start time added.
    pub percent: Option<f64>,
    pub position_ticks: Option<i64>,
    pub bytes_transcoded: Option<i64>,
    pub bitrate: Option<i32>,
    /// ffmpeg's `speed=` (times real time). Not read by Jellyfin; it does
    /// not decide whether a line reports progress.
    pub speed: Option<f32>,
}

impl FfmpegProgress {
    /// The progress in `line`, for a job of `runtime_ticks` started at
    /// `start_ticks`; `None` unless it gives a frame rate or a percentage
    /// (`ReportTranscodingProgress` is called only then).
    #[must_use]
    pub fn parse(line: &str, runtime_ticks: Option<i64>, start_ticks: Option<i64>) -> Option<Self> {
        let mut progress = Self::default();
        #[expect(
            clippy::cast_precision_loss,
            reason = "TimeSpan.TotalMilliseconds is a double"
        )]
        let total_ms = runtime_ticks.map_or(0.0, |ticks| ticks as f64 / TICKS_PER_MILLISECOND);
        #[expect(
            clippy::cast_precision_loss,
            reason = "TimeSpan.TotalMilliseconds is a double"
        )]
        let start_ms = start_ticks.map_or(0.0, |ticks| ticks as f64 / TICKS_PER_MILLISECOND);
        let parts: Vec<&str> = line.split(' ').collect();
        // ffmpeg pads values to a width (`speed=  56x`, `fps=  9`): a bare
        // `name=` takes the next word, past the empty ones.
        let value_after = |index: usize| {
            parts[index + 1..]
                .iter()
                .copied()
                .find(|part| !part.is_empty())
        };
        for (index, part) in parts.iter().enumerate() {
            let lower = part.to_ascii_lowercase();
            if lower == "fps=" {
                if let Some(rate) = value_after(index).and_then(|next| next.parse::<f32>().ok()) {
                    progress.framerate = Some(rate);
                }
            } else if lower == "speed=" {
                progress.speed = value_after(index).and_then(speed_value);
            } else if let Some(speed) = lower.strip_prefix("speed=") {
                progress.speed = speed_value(speed);
            } else if let Some(rate) = lower.strip_prefix("fps=") {
                if let Ok(rate) = rate.parse::<f32>() {
                    progress.framerate = Some(rate);
                }
            } else if let Some(time) = lower
                .strip_prefix("time=")
                .filter(|_| runtime_ticks.is_some())
            {
                if let Some(ms) = time_span_ms(time) {
                    let current = start_ms + ms;
                    progress.percent = Some(100.0 * current / total_ms);
                    #[expect(
                        clippy::cast_possible_truncation,
                        reason = "TimeSpan.FromMilliseconds"
                    )]
                    let ticks = (current * TICKS_PER_MILLISECOND).round() as i64;
                    progress.position_ticks = Some(ticks);
                }
            } else if let Some(size) = lower.strip_prefix("size=") {
                if size.contains("kb")
                    && let Ok(value) = size.replace("kb", "").parse::<i64>()
                {
                    progress.bytes_transcoded = Some(value * 1024);
                }
            } else if let Some(rate) = lower.strip_prefix("bitrate=")
                && rate.contains("kbits/s")
                && let Ok(value) = rate.replace("kbits/s", "").parse::<f32>()
            {
                #[expect(clippy::cast_possible_truncation, reason = "(int)Math.Ceiling")]
                let bits = (value * 1024.0).ceil() as i32;
                progress.bitrate = Some(bits);
            }
        }
        (progress.framerate.is_some() || progress.percent.is_some()).then_some(progress)
    }
}

/// `4.2x` as 4.2; `N/A` as nothing.
fn speed_value(text: &str) -> Option<f32> {
    text.trim().strip_suffix('x')?.parse().ok()
}

/// `TimeSpan.TryParse` of ffmpeg's `HH:MM:SS.ff` (negative and day forms
/// included); `None` for `N/A`.
fn time_span_ms(text: &str) -> Option<f64> {
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let fields: Vec<&str> = text.split(':').collect();
    if !(2..=3).contains(&fields.len()) {
        return None;
    }
    let (days, hours) = match fields[0].split_once('.') {
        Some((days, hours)) => (days.parse::<f64>().ok()?, hours.parse::<f64>().ok()?),
        None => (0.0, fields[0].parse::<f64>().ok()?),
    };
    let minutes = fields[1].parse::<f64>().ok()?;
    let seconds = match fields.get(2) {
        Some(seconds)
            if seconds
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.') =>
        {
            seconds.parse::<f64>().ok()?
        }
        Some(_) => return None,
        None => 0.0,
    };
    if hours >= 24.0 || minutes >= 60.0 || seconds >= 60.0 {
        return None;
    }
    let ms = (((days * 24.0 + hours) * 60.0 + minutes) * 60.0 + seconds) * 1000.0;
    Some(if negative { -ms } else { ms })
}

#[cfg(test)]
mod tests {
    use super::FfmpegProgress;

    #[test]
    fn progress_lines() {
        let line = "frame=   12 fps=24.5 q=-1.0 size=       0KiB time=00:00:30.00 bitrate=   0.0kbits/s speed=0.98x";
        let progress = FfmpegProgress::parse(line, Some(600_000_000), None).expect("progress");
        assert_eq!(progress.framerate, Some(24.5));
        assert_eq!(progress.percent, Some(50.0));
        assert_eq!(progress.position_ticks, Some(300_000_000));
        assert_eq!(progress.bytes_transcoded, None, "padded sizes are not read");
        assert_eq!(progress.bitrate, None, "padded bit rates neither");

        let tight = "fps= 30 size=256kB time=00:00:01.50 bitrate=1000.5kbits/s";
        let progress =
            FfmpegProgress::parse(tight, Some(100_000_000), Some(50_000_000)).expect("progress");
        assert_eq!(
            progress.framerate,
            Some(30.0),
            "the value after a bare fps="
        );
        assert_eq!(progress.bytes_transcoded, Some(262_144));
        assert_eq!(
            progress.bitrate,
            Some(1_024_512),
            "1000.5 × 1024 in single precision"
        );
        assert_eq!(
            progress.position_ticks,
            Some(65_000_000),
            "with the start time"
        );

        assert_eq!(
            FfmpegProgress::parse("time=00:00:01.00", None, None),
            None,
            "no run time"
        );
        let padded = "frame=  100 fps= 50 q=-1.0 size=N/A time=00:00:04.00 bitrate=N/A speed= 2.5x";
        let progress = FfmpegProgress::parse(padded, Some(600_000_000), None).expect("progress");
        assert_eq!(progress.speed, Some(2.5), "the value after a bare speed=");
        // Whole speeds and small rates are padded wider.
        let wide = "frame=  200 fps=  9 q=-1.0 Lsize=     241KiB time=00:00:20.00 bitrate=  98.9kbits/s speed=  56x    ";
        let progress = FfmpegProgress::parse(wide, Some(200_000_000), None).expect("progress");
        assert_eq!(progress.speed, Some(56.0));
        assert_eq!(progress.framerate, Some(9.0));
        let tight = FfmpegProgress::parse("fps=30 speed=12.3x", None, None).expect("progress");
        assert_eq!(tight.speed, Some(12.3));
        assert_eq!(
            FfmpegProgress::parse("speed=1.5x", None, None),
            None,
            "speed alone is no report"
        );
        assert_eq!(
            FfmpegProgress::parse("Input #0, lavfi", Some(1), None),
            None
        );
        assert_eq!(
            FfmpegProgress::parse("time=N/A fps=2", Some(1), None)
                .and_then(|progress| progress.percent),
            None
        );
    }
}
