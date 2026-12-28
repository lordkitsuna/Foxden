# 0036. ASS/SSA subtitles drawn by our own renderer

## Context

jellyfin-web draws ASS/SSA with JASSUB (libass in WebAssembly); P15.9d
had the server burn them in instead (ADR 0034), which costs a video
encode while they show. The user rejected JASSUB as too large and chose
a renderer of our own (2026-12-08).

## Decision

- The browser profile lists `ass` and `ssa` as `External` (jellyfin-web's
  order), unless the viewer's `subtitleburnin` setting is `all` or
  `allcomplexformats`. The track comes as `Stream.ass`; the video's font
  attachments from `GET /Videos/{id}/{source}/Attachments/{index}`.
- Rust parses the script, applies the override tags and lays the text
  out; a Canvas 2D layer over the picture draws it with the browser's
  text shaping. Embedded fonts are registered with `FontFace` under the
  names their `name` tables give; the browser's fonts are the fallback.
- The renderer is a WASM chunk of its own, loaded the first time an ASS
  track plays. If it cannot start, the player asks again with ASS
  burned in, as jellyfin-web retries without its renderer.

## Consequences

No transcode for ASS in browsers that play the video, at about 59 KB of
WASM (29 KB gzip) loaded only with ASS. Rendering is close to libass,
not identical; the gaps are listed below.

## Notes

- P15.9g (2026-12-08) covers styles, colours and alpha, bold, italic,
  underline and strike-out, outlines and shadows (drawn opaque on a
  scratch canvas, then copied with their colour's opacity, the inside of
  the outline cut out as libass does), BorderStyle 3 boxes, alignment
  (`\an`, `\a`), margins, wrap styles 0-3 (smart wrapping takes the
  narrowest width giving as many lines, from the top or, for 3, from the
  bottom), `\N`, `\n`, `\h`, `\pos`, `\move`, `\fad`, `\fade`, `\fn`,
  `\fs`, `\fscx`/`\fscy`, `\fsp` (canvas `letterSpacing`), `\r`, and
  `\blur`/`\be` (canvas blur filters). Font sizes are line heights, as
  in VSFilter: each font's CSS size per ASS size is measured from its
  font bounding box. The picture's rectangle (letterboxed by `object-fit:
  contain`) and the device pixel ratio set the scale; the canvas is
  redrawn when the active events or the picture change, every frame
  while an event moves or fades.
- Checked against libass in headless Chrome with a test script using
  each feature and an embedded font renamed to a family no system has
  (a script since lost; `cargo xtask web-check ass-render`,
  `crates/foxden-web/checks/ass-render.mjs`, now compares the canvas with
  libass on every run, for placement, size and colour): frames match the server's burn-in to
  within a few pixels of glyph placement (mean difference about 7/255,
  most of it the transcode's own); libass draws a BorderStyle 3 box per
  run where we draw one per line. Playback starts about 0.7 s after the
  click, the renderer and font included.
- P15.9h (2026-12-08) adds `\t` (each run keeps its transforms;
  every frame resolves them for the moment, the progress raised to the
  acceleration, interpolating sizes, scales, spacing, outlines,
  shadows, blur, colours and alpha, rotation and shear, and the clip
  rectangle), rotation and shear (`\frz`, `\frx`, `\fry`, `\fax`,
  `\fay`, the style's `Angle`) about `\org` or the alignment's anchor,
  in libass's order, as one canvas transform per run, karaoke (`\k`,
  `\kf`/`\K` filling a run's text left of the sung share, `\ko`
  hiding the outline until its time), `\clip` and `\iclip` rectangles
  (an even-odd clip region for the whole event), and collisions:
  within a layer, events placed by their margins move up (bottom and
  middle aligned) or down (top aligned) just past what they would
  overlap, and keep that place while they show (`ass_collisions`).
  Checked against libass's burn-in with a line for each feature: the
  same places and stacking; the canvas cannot draw `\frx`/`\fry`'s
  perspective, so tipped text is drawn flattened without its
  narrowing (libass's camera is 20000 pixels away, so the difference is
  small near the origin). A paused video is not redrawn. Chunk after
  P15.9h: 84 KB (40 KB gzip), main module 167 KB (71 KB gzip).
- Known gaps: vector drawings (`\p`) are skipped and vector clips
  ignored; `\frx`/`\fry` without perspective; `\xbord` and `\ybord`
  draw the larger of the two; a `\kf` syllable broken across lines
  sweeps each part on its own; WOFF2 fonts and WOFF fonts with a
  compressed `name` table are not registered (no name to give them).
- 2026-12-18: while the player's controls show, events placed by their
  bottom margin (alignments 1 to 3, no `\pos` or `\move`) move up
  together just enough to clear them (128 CSS pixels, the clearance
  text subtitles get); signs placed by position and other alignments stay where the script
  puts them (`ShownEvent::lift_bottom`). The ass-render check compares
  with libass with the controls hidden, then checks the lift.
- P35 (2026-12-27): the server's fallback fonts are used when the
  `encoding` configuration's `EnableFallbackFont` is on, as
  jellyfin-web's `renderSsaAss` reads it: every file of `GET
  FallbackFont/Fonts` is loaded with the video's fonts (the same 4 s
  wait), and their families stand between each style's font and
  `sans-serif` in the canvas font, where libass falls back to them for
  a missing family or glyph. A WOFF2 fallback font is not registered
  (above).
