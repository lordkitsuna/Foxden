# Subtitle test files

`example.srt`, `example2.srt`, `example.ass` and `example.ssa` are
Jellyfin's own test files (`tests/Jellyfin.MediaEncoding.Tests/Test Data`,
Jellyfin 10.11.11, GPL-2.0-or-later), used by the ports of its
`SrtParserTests`, `AssParserTests` and `SsaParserTests`.

`sidecars/` holds sidecar samples and what jellyfin-ffprobe reports for
each (`<file>.ffprobe.json`), made by `scripts/gen-sidecar-fixtures.sh`;
jf-probe's `sidecar_probe` test compares its native probe with them.
