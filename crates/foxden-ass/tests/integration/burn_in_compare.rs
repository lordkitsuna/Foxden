//! The raster backend against libass (ADR 0058): a script drawn by
//! `AssRasterizer` and by jellyfin-ffmpeg's `subtitles=` filter over
//! black, with the host's fonts on both sides, compared by where they
//! put ink and how far their pixels differ. Skipped when jellyfin-ffmpeg
//! is not installed (`JELLYFIN_FFMPEG_DIR`).

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use foxden_ass::AssRasterizer;
use foxden_ass::AssScript;
use foxden_ass::RasterFonts;
use foxden_ass::RasterFrame;

const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;

fn ffmpeg() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    let ffmpeg = dir.join("ffmpeg");
    ffmpeg.exists().then_some(ffmpeg)
}

/// libass's frame at `time` over black, as RGB.
fn libass_frame(ffmpeg: &Path, script: &Path, time: f64) -> Vec<u8> {
    let filter = format!("subtitles=f='{}'", script.display());
    let output = Command::new(ffmpeg)
        .args(["-v", "error", "-f", "lavfi", "-i"])
        .arg(format!("color=black:s={WIDTH}x{HEIGHT}:r=25:d=20"))
        .args(["-ss", &format!("{time:.3}"), "-vf", &filter])
        .args(["-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
        .output()
        .expect("jellyfin-ffmpeg runs");
    assert!(
        output.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

/// Our frame at `time` over black, as RGB.
fn raster_frame(rasterizer: &mut AssRasterizer, time: f64) -> Vec<u8> {
    let mut rgb = vec![0; (WIDTH * HEIGHT * 3) as usize];
    if let RasterFrame::Bitmap(bitmap) = rasterizer.render(time) {
        for row in 0..bitmap.height {
            for column in 0..bitmap.width {
                let from = ((row * bitmap.width + column) * 4) as usize;
                let to = (((bitmap.y + row) * WIDTH + bitmap.x + column) * 3) as usize;
                let alpha = u32::from(bitmap.rgba[from + 3]);
                for channel in 0..3 {
                    let value = u32::from(bitmap.rgba[from + channel]) * alpha / 255;
                    rgb[to + channel] = u8::try_from(value).expect("at most 255");
                }
            }
        }
    }
    rgb
}

/// Lit pixels in each and the mean difference over pixels lit in
/// either.
struct Comparison {
    lit_ours: usize,
    lit_libass: usize,
    mean_difference: f64,
}

fn compare(ours: &[u8], libass: &[u8]) -> Comparison {
    let lit = |pixel: &[u8; 3]| pixel.iter().any(|value| *value > 24);
    let (mut lit_ours, mut lit_libass, mut either, mut total) = (0, 0, 0usize, 0u64);
    for (mine, theirs) in ours
        .as_chunks::<3>()
        .0
        .iter()
        .zip(libass.as_chunks::<3>().0)
    {
        let (ours_lit, libass_lit) = (lit(mine), lit(theirs));
        lit_ours += usize::from(ours_lit);
        lit_libass += usize::from(libass_lit);
        if ours_lit || libass_lit {
            either += 1;
            for (our_value, libass_value) in mine.iter().zip(theirs) {
                total += u64::from(our_value.abs_diff(*libass_value));
            }
        }
    }
    #[expect(clippy::cast_precision_loss, reason = "pixel counts")]
    let mean_difference = total as f64 / (either.max(1) * 3) as f64;
    Comparison {
        lit_ours,
        lit_libass,
        mean_difference,
    }
}

const SCRIPT: &str = "[Script Info]
ScriptType: v4.00+
PlayResX: 640
PlayResY: 360
WrapStyle: 0
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Default,sans-serif,28,&H00FFFFFF,&H000000FF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2,2,2,20,20,20,1
Style: Box,sans-serif,24,&H0000FFFF,&H000000FF,&H00402000,&H00000000,-1,0,0,0,100,100,0,0,3,4,0,8,20,20,20,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:00:01.00,0:00:05.00,Default,,0,0,0,,Plain bottom line with an outline and shadow
Dialogue: 0,0:00:01.00,0:00:05.00,Box,,0,0,0,,{\\i1}Boxed italic top line
Dialogue: 0,0:00:06.00,0:00:10.00,Default,,0,0,0,,{\\pos(320,180)\\frz15\\c&H0080FF&}Rotated at the centre
Dialogue: 0,0:00:06.00,0:00:10.00,Default,,0,0,0,,{\\an7\\pos(20,20)\\fscx150\\blur2}Wide and blurred
Dialogue: 0,0:00:11.00,0:00:15.00,Default,,0,0,0,,A long line that has to wrap because it is much wider than the whole of the picture is
";

#[test]
fn burn_in_matches_libass() {
    let Some(ffmpeg) = ffmpeg() else {
        eprintln!("skipped: jellyfin-ffmpeg not installed");
        return;
    };
    let dir = std::env::temp_dir().join(format!("foxden-ass-burn-in-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temporary directory");
    let path = dir.join("compare.ass");
    std::fs::write(&path, SCRIPT).expect("script written");
    let mut rasterizer =
        AssRasterizer::new(&AssScript::parse(SCRIPT), WIDTH, HEIGHT, RasterFonts::new());
    for time in [2.0, 7.0, 12.0] {
        let ours = raster_frame(&mut rasterizer, time);
        let libass = libass_frame(&ffmpeg, &path, time);
        let comparison = compare(&ours, &libass);
        eprintln!(
            "t={time}: lit ours {} libass {}, mean difference {:.1}",
            comparison.lit_ours, comparison.lit_libass, comparison.mean_difference
        );
        // Raw RGB frames to look at (`FOXDEN_ASS_DUMP=<folder>`).
        if let Some(dump) = std::env::var_os("FOXDEN_ASS_DUMP").map(PathBuf::from) {
            std::fs::write(dump.join(format!("ours-{time}.rgb")), &ours).expect("dump");
            std::fs::write(dump.join(format!("libass-{time}.rgb")), &libass).expect("dump");
        }
        #[expect(clippy::cast_precision_loss, reason = "pixel counts")]
        let ratio = comparison.lit_ours as f64 / comparison.lit_libass.max(1) as f64;
        assert!(
            (0.8..1.25).contains(&ratio),
            "t={time}: we light {} pixels, libass {}",
            comparison.lit_ours,
            comparison.lit_libass
        );
        assert!(
            comparison.mean_difference < 60.0,
            "t={time}: mean difference {:.1} over lit pixels",
            comparison.mean_difference
        );
    }
    drop(std::fs::remove_dir_all(&dir));
}
