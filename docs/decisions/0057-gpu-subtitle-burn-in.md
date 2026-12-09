# 0057. Subtitle burn-in on the GPU path

## Context

Jellyfin burns picture subtitles (PGS, VobSub) in with ffmpeg's
`overlay` filter and text subtitles with `subtitles=` (libass), after
the main filter chain (scaling, tone mapping), on a canvas scaled to the
output (`video_arguments::overlay_graph`). The GPU path (P16.4 onwards)
decodes, scales, tone maps and encodes on the device; until P16.10 it
did not draw subtitles, and `GpuTranscode::check` took burn-in jobs
anyway, transcoding them without the subtitle. It now declines them
until a part of P16.10 can draw that kind (PLAN P16.10 a-e).

## Decision

- Picture subtitles are decoded natively in jf-media (`subtitles`) into
  `SubtitlePicture`s: RGBA bitmaps (straight alpha) placed on the
  stream's canvas, each shown from its time until the next picture, as
  ffmpeg's decoders give them to the CLI (no end time; an empty picture
  clears). The GPU stage draws them as libplacebo overlays (P16.10c).
- Decoders port ffmpeg's (7.1) behaviour, damaged input included, as
  it runs without `-err_detect explode`; they are checked against
  jellyfin-ffmpeg overlaying the same stream on black
  (`overlay=format=rgb`).

## PGS (P16.10a)

`PgsDecoder` ports `pgssubdec.c`:
- Packets may hold a display set (Matroska, MP4) or one segment (the
  `.sup` demuxer); palettes and objects live across packets until a
  presentation starts a new epoch (composition state not 0). A picture
  comes from each end segment, at the presentation's time.
- Palettes convert limited range YCbCr with libavutil's fixed point
  (`colorspace.h`): BT.601 for canvases up to 576 lines, BT.709 above.
  A palette slot reused in a new epoch keeps the colours the new
  palette does not set, as in ffmpeg.
- At most two objects per presentation, 64 objects and 8 palettes per
  epoch; cropping is read and not applied (ffmpeg's TODO). An object
  segment larger than the canvas is ignored (an earlier version of the
  object stays); short run-length data or a missing object leave that
  object out; a missing palette gives no picture at all, so the
  previous one stays; an object length past libavutil's allocation
  limit ends the packet without a picture, as ffmpeg's ENOMEM does.
- Segment reads past a segment's end read on into the packet, as
  ffmpeg's unchecked byte reads do; an end segment's outcome becomes the
  time later segments of its packet see (`sub->pts`).

Checked by `pgs_decoding` (jf-media) on hand-made `.sup` files, every
frame within 1 per channel of ffmpeg's overlay, fed a segment or a
display set per packet: two objects (one in two fragments, one forced
and cropped), alpha, long runs, a clear and a palette-only update at
320x240, 720x576, 720x578 and 1280x720 (BT.601 up to 576 lines); and a
damaged script (a new epoch resending part of a palette, a position past
the canvas, an oversized object, short data, a missing object and a
missing palette).
