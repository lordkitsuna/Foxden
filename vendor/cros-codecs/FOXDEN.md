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
- `src/codec/h265/parser.rs`, from a report on damaged streams: a NAL
  unit shorter than its two-byte header (`Nalu::next` drops a second
  header byte of zero as a trailing zero) is a parse error in
  `parse_vps`, `parse_sps`, `parse_pps` and `parse_slice_header`
  instead of a slice out of range; `vps_max_sub_layers_minus1` and
  `sps_max_sub_layers_minus1` over 6 (the specification's range, and
  the 6-entry sub-layer arrays of `ProfileTierLevel`) are errors;
  `scaling_list_pred_matrix_id_delta` is read with its bound (7.4.5:
  at most `matrixId`, or `matrixId / 3` for 32x32), so `refMatrixId`
  can no longer underflow; the PPS range extension bounds
  `log2_sao_offset_scale_luma`/`_chroma` with `saturating_sub`
  (`bit_depth - 10` underflowed for 8-bit `u8` depths) and the chroma
  one by the chroma depth, as 7.4.3.3.2 says.
- `src/codec/h265/parser.rs`, `parse_sps` and `parse_pps`: the four
  extension flags and `*_extension_4bits` are read before the
  extensions, as 7.3.2.2.1 and 7.3.2.3.1 order them (upstream read
  each flag just before its extension, so a range extension was read
  from the other flags' bits).
- `src/codec/av1/parser.rs`, `parse_tile_group_obu`: the remaining
  size is counted with `checked_sub`, and `tile_size_minus_1 + 1` in
  64 bits, so a tile size past the tile group is a parse error instead
  of an overflow; `parse_frame_obu`: a frame header longer than the
  frame OBU (a header copied from an earlier OBU while
  `SeenFrameHeader` is set) is an error instead of a slice out of range.
- `src/codec/av1/parser.rs`, `parse_tile_group_obu`: `tg_start` and
  `tg_end` must keep `tg_start <= tg_end < NumTiles` (5.11.1); their
  fields take as many bits as a power of two of tiles, so with another
  count a tile past the rows and columns indexed the starts out of
  range. Each tile's `mi_col_start`/`mi_col_end` come from
  `MiColStarts`, not `MiRowStarts` (foxden-gpu reads the frame header's
  arrays, not these fields).
- `src/codec/av1/parser.rs`, `setup_shear`, and `src/codec/av1/helpers.rs`,
  `round2signed64`: the `gamma0` and `delta0` products are computed in
  64 bits, as 7.11.3.6 needs (the `w * divFactor` product overflowed
  32 bits), and `gamma0`'s lower clamp is -32768, not -32678. foxden-gpu
  does not use the `warp_valid` result, only `gm_type` and `gm_params`.
- The copy's own unit tests do not build (their test data is removed),
  so the tests of these changes are in foxden-gpu's integration tests
  (`hevc_stream.rs`, `av1_stream.rs`), on hand-made and damaged fixture
  bytes.

- `Cargo.toml`: `mismatched_lifetime_syntaxes` allowed, since cargo does
  not cap the lints of a path dependency (the build showed its warnings).

Drop this copy when a release fixes both.
