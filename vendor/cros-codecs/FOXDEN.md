# cros-codecs 0.0.6, patched for Foxden

cros-codecs 0.0.6 as published on crates.io (`.cargo_vcs_info.json`
names the upstream commit), used through `[patch.crates-io]` in the
workspace manifest (ADR 0075). Removed: the test data its unit tests
read (`src/**/test_data`, so those tests do not build) and the ChromeOS
build, CI and ownership files.

Changed:

- `src/codec/h265/parser.rs`, `Parser::parse_slice_header`: keeps the
  first 32 `entry_point_offset_minus1` values and reads past the rest
  instead of indexing out of bounds (more than 32 entry points: WPP in
  4K and up); reads offsets longer than 16 bits in two parts, as
  `read_bits` takes at most 31. Reported upstream as
  chromeos/cros-codecs#108.
- `src/codec/h265/parser.rs`, `Parser::parse_slice_header`: more than
  16 long-term pictures in a slice header (`num_long_term_sps +
  num_long_term_pics`, which the 16-entry arrays hold and a conforming
  stream never exceeds) is a parse error instead of an index out of
  bounds: chromeos/cros-codecs#100.
- `src/codec/h264/parser.rs` and `src/codec/h265/parser.rs`,
  `visible_rectangle`, and `src/codec/h264/picture.rs`,
  `PictureData::new_from_slice`: the crop arithmetic saturates. Crop
  offsets come from the stream unchecked, so a hostile SPS panicked here
  in debug builds and wrapped in release. (`max` is the visible size,
  not the end point, which `new_from_slice` misreads; foxden-media
  computes the visible rectangle itself.)

- `Cargo.toml`: `mismatched_lifetime_syntaxes` allowed, since cargo does
  not cap the lints of a path dependency (the build showed its warnings).

Drop this copy when a release fixes both.
