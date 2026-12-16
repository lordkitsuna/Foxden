# 0050. HDR tone mapping in the libplacebo stage

## Context

Jellyfin tone maps HDR video to SDR with ffmpeg's `libplacebo` filter
(`EncodingHelper`: `tonemapping=<algorithm>:peak_detect=0`, BT.709
primaries, transfer and matrix, `upscaler=none:downscaler=none`) or with
`tonemapx` in software. The GPU stage (ADR 0045) renders with libplacebo
too, so it can tone map the same way. libplacebo needs the source's HDR10
static metadata (mastering display, content light levels), which HEVC
carries in SEI messages.

How libplacebo tone maps changes between versions: 7.387 adds a "film
response" (`film_strength`, 0.3) and mastering clipping that whiten and
brighten compressed highlights, and jellyfin-ffmpeg links its own, older
libplacebo statically. The same parameters therefore give pictures about
17 dB (luma PSNR) apart from jellyfin-ffmpeg's on a test clip, while an
ffmpeg linked to the same libplacebo matches within dithering (about
39 dB).

## Decision

- `HevcStream` reads mastering display and content light SEI messages
  (prefix SEI, emulation prevention removed) and gives each picture the
  last values (`HevcPicture.hdr`, `foxden_gpu::HdrMetadata`). The values are
  kept across sequences (H.265 limits them to the coded video sequence);
  streams that change them send them again with each IRAP picture.
- `PlaceboStage::render` takes the source as a `PictureColour` (its
  `VideoColour` and `HdrMetadata`). It tone maps with libplacebo's
  default colour mapping, the algorithm `set_tone_mapping` chose
  (`ToneMapAlgorithm`, Jellyfin's `TonemappingAlgorithm`; BT.2390 by
  default, `none` clips) and no peak detection, as Jellyfin does.
- The stage keeps libplacebo's default scalers (ADR 0045) instead of
  Jellyfin's `none`; at sharp chroma edges the two differ by tens of
  levels.
- The stage uses the linked libplacebo's defaults for everything else,
  new parameters included: tone mapped pictures follow the installed
  libplacebo, not jellyfin-ffmpeg's. `PlaceboStage::LIBRARY_API_VERSION`
  names it.
- The test reference `testdata/video/hevc_hdr10.placebo<API>.yuv` is made
  by `scripts/gen-video-fixtures.sh` with an ffmpeg linked to that
  libplacebo; the comparison runs only when a reference for the linked
  API version exists. Checks that hold on any version (the metadata is
  read; the algorithm and the metadata change the picture) always run.

- GPU transcodes (P16.7b) take PQ and HLG sources: `GpuEncode` keeps the
  source's colours for the stage and encodes BT.709 (the `Tonemapping*`
  options' algorithm; a name the GPU does not know takes BT.2390). The
  ffmpeg path's `EnableTonemapping` and `tonemapx` availability do not
  matter here: the GPU always tone maps HDR it takes. Dolby Vision stays
  with ffmpeg until P16.7c. Only the algorithm is used: `TonemappingRange`,
  `TonemappingPeak`, `TonemappingDesat` and `TonemappingParam` are not
  applied on the GPU (the output is limited range). The GPU transcode
  segment test compares with ffmpeg's libplacebo filter from an ffmpeg
  linked to the same libplacebo, when there is one.

- Dolby Vision (P16.7c) with a compatible base layer (profile 8.1, 8.4,
  8.2, profile 7's base layer) is transcoded from that layer, its RPUs
  ignored: Jellyfin reshapes with the RPUs only for range type `DOVI`
  (profile 5) and tone maps every other HDR range type from its base
  layer (8.2's is SDR and is not tone mapped). Profile 5 stays with
  ffmpeg (any profile 5 record, whatever its flags). `HevcStream` skips
  NAL units of the unspecified types 48..=63 before cros-codecs' parser,
  which rejects them: RPUs are 62, and profile 7's enhancement layer in
  a single track is carried in 63.

## Consequences

GPU tone mapping does not look exactly like Jellyfin's ffmpeg path, and
changes when the system libplacebo is upgraded; a new libplacebo needs
its reference made (or the comparison is skipped with a note). Dynamic
HDR metadata (HDR10+, Dolby Vision RPUs) is not read yet.
