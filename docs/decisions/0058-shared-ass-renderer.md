# 0058. One ASS renderer for the browser and burn-in

## Context

P17.6 needs text subtitles drawn into bitmaps for burn-in (the GPU
path's overlays, P16.10e). The project plan named cosmic-text + tiny-skia for
SRT/VTT/simple ASS and `rassa` (a libass port) as an alternative. The
user left the choice to us, on performance and maintainability
(2026-12-09). foxden-web already parses ASS, applies the override tags and
lays the text out (ADR 0036); only measuring (`TextMeasure`) and
drawing (`AssDisplay`) go through the browser's canvas.

## Decision

- The browser-independent ASS code moves from foxden-web to a new L1 crate
  `foxden-ass` (no internal dependencies), which foxden-web uses.
- `foxden-ass` gets a raster backend (cosmic-text shaping, tiny-skia
  drawing) behind a cargo feature, so the WASM build stays without it.
- Burn-in renders every text format through it: SRT, WebVTT and
  mov_text become ASS as ffmpeg's decoders make them.
- Not `rassa`: about 300 downloads, one author, four months since its
  last release, and two C libraries; cosmic-text and tiny-skia are
  widely used, pure Rust and actively maintained.

## Consequences

Browser and burn-in draw the same ASS features from one model. The
pictures differ from libass's (pixels, not the API: allowed);
anything the renderer cannot draw is declined to ffmpeg.

## Notes

- P17.6b (2026-12-09): `AssRasterizer` draws a track into a cropped
  straight-alpha RGBA bitmap per change, with `AssTrack` (shared with
  the browser overlay) composing the moment and `RasterCanvas`
  mirroring foxden-web's canvas drawing. Fonts resolve through fontconfig's
  alias rules (`FontAliases`). Against jellyfin-ffmpeg's `subtitles=`
  on a 640x360 script (outline and shadow, BorderStyle 3 box, italic,
  `\pos`, `\frz`, `\fscx`, `\blur`, smart wrapping): lit pixels within
  7% of libass's, mean difference 17-39/255 over lit pixels
  (`tests/integration/burn_in_compare.rs`). A 1080p frame takes about
  15 ms (release), font loading 35 ms once.
