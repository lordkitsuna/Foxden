# StreamBuilder fixtures

Copied unchanged from Jellyfin 10.11.11
`tests/Jellyfin.Model.Tests/Test Data` (`DeviceProfile-*.json`,
`MediaSourceInfo-*.json`). `cases.txt` lists the `InlineData` rows of
Jellyfin's `StreamBuilderTests` theories, which
`crates/foxden-api/tests/stream_builder.rs` runs on them. The media source files
write `MediaStream.Type` as a number and leave out `Audio` (0); the test
reads those as Jellyfin's serializer does.
