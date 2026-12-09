# 0058. One ASS renderer for the browser and burn-in

## Context

P17.6 needs text subtitles drawn into bitmaps for burn-in (the GPU
path's overlays, P16.10e). PLAN named cosmic-text + tiny-skia for
SRT/VTT/simple ASS and `rassa` (a libass port) as an alternative. The
user left the choice to us, on performance and maintainability
(2026-12-09). jf-web already parses ASS, applies the override tags and
lays the text out (ADR 0036); only measuring (`TextMeasure`) and
drawing (`AssDisplay`) go through the browser's canvas.

## Decision

- The browser-independent ASS code moves from jf-web to a new L1 crate
  `jf-ass` (no internal dependencies), which jf-web uses.
- `jf-ass` gets a raster backend (cosmic-text shaping, tiny-skia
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
