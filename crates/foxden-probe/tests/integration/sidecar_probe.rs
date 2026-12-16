//! `probe_sidecar` against jellyfin-ffprobe on sidecar files
//! (`testdata/subtitles/sidecars`, `scripts/gen-sidecar-fixtures.sh`):
//! the streams Jellyfin stores from each probe (`media_info`) are equal.

use std::path::PathBuf;

use foxden_probe::ProbeResult;
use foxden_probe::ProbedFile;
use foxden_probe::ProbedItem;

fn sidecars() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/subtitles/sidecars")
}

#[test]
fn sidecars_probe_as_ffprobe() {
    let mut compared = 0;
    let mut entries: Vec<PathBuf> = std::fs::read_dir(sidecars())
        .expect("sidecar folder")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| !path.to_string_lossy().ends_with(".ffprobe.json"))
        .collect();
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        let oracle_path = sidecars().join(format!("{name}.ffprobe.json"));
        let oracle: ProbeResult =
            serde_json::from_str(&std::fs::read_to_string(&oracle_path).expect("oracle"))
                .expect("ffprobe JSON");
        let native = foxden_probe::probe_sidecar(&path).expect("probes");
        let file = ProbedFile {
            item: ProbedItem::Video,
            video_type: None,
            path: &path,
        };
        let expected = foxden_probe::media_info(&oracle, &file).streams;
        let actual = foxden_probe::media_info(&native, &file).streams;
        assert_eq!(actual, expected, "{name}");
        compared += 1;
    }
    assert_eq!(compared, 9, "every sidecar sample compared");
}
