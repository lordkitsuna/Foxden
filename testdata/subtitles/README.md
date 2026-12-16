# Subtitle test files

`example.srt`, `example2.srt`, `example.ass` and `example.ssa` are
Jellyfin's own test files (`tests/Jellyfin.MediaEncoding.Tests/Test Data`,
Jellyfin 10.11.11, GPL-2.0-or-later), used by the ports of its
`SrtParserTests`, `AssParserTests` and `SsaParserTests`.

`sidecars/` holds sidecar samples and what jellyfin-ffprobe reports for
each (`<file>.ffprobe.json`), made by `scripts/gen-sidecar-fixtures.sh`;
foxden-probe's `sidecar_probe` test compares its native probe with them.

`burn-in/` holds text subtitle files with what jellyfin-ffmpeg's
`subtitles=` filter hands libass for each (`<file>.ass`, its `-c:s ass`
output), made by `scripts/gen-burn-in-oracles.sh`; foxden-media's
`burn_in_script` test compares `BurnInScript` with them.
`jellyfin_example2.srt` is a copy of `example2.srt`.
