# 0057. Subtitle burn-in on the GPU path

## Context

Jellyfin burns picture subtitles (PGS, VobSub) in with ffmpeg's
`overlay` filter and text subtitles with `subtitles=` (libass), after
the main filter chain (scaling, tone mapping), on a canvas scaled to the
output (`video_arguments::overlay_graph`). The GPU path (P16.4 onwards)
decodes, scales, tone maps and encodes on the device; until P16.10 it
did not draw subtitles, and `GpuTranscode::check` took burn-in jobs
anyway, transcoding them without the subtitle. It now declines them
until a part of P16.10 can draw that kind (P16.10 a-e).

## Decision

- Picture subtitles are decoded natively in foxden-media (`subtitles`) into
  `SubtitlePicture`s, ffmpeg's `AVSubtitle`: RGBA bitmaps (straight
  alpha) placed on the stream's canvas, shown from the packet's time
  plus `start_ms` until plus `end_ms` (`u32::MAX`: no end) or the next
  picture; an empty picture clears. As ffmpeg's CLI (`sub2video`), an
  end is only acted on at a heartbeat from the same file's video (the
  first frame whose time less 1 µs reaches it); a 0 end the decoder
  leaves becomes the packet's duration. The GPU stage draws them as
  libplacebo overlays (P16.10c).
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

Checked by `pgs_decoding` (foxden-media) on hand-made `.sup` files, every
frame within 1 per channel of ffmpeg's overlay, fed a segment or a
display set per packet: two objects (one in two fragments, one forced
and cropped), alpha, long runs, a clear and a palette-only update at
320x240, 720x576, 720x578 and 1280x720 (BT.601 up to 576 lines); and a
damaged script (a new epoch resending part of a palette, a position past
the canvas, an oversized object, short data, a missing object and a
missing palette).

## VobSub (P16.10b)

`VobSubDecoder` ports `dvdsubdec.c`:
- The track's private data (Matroska `CodecPrivate`, the `.idx` header)
  gives `palette:` (sixteen `0xRRGGBB` values read as `strtoul` reads
  them) and `size:` (the canvas; an invalid size refuses the track, as
  ffmpeg fails to open the decoder). Without a palette the four colours
  are shades of white by how many are opaque (`guess_palette`).
- An SPU whose control sequences lie past the bytes received is kept and
  the next packets appended (up to 64 KiB). Control sequences set the
  start and end (ticks of 1024/90 ms), colour map and alpha (kept
  between SPUs), area, field offsets, menu (forced) and the HD forms
  (4-byte offsets, 8-bit runs with a YCbCr palette and 256 alphas).
  The 2-bit run-length fields give the even and odd lines.
- Ordinary SPUs are cropped to their non-transparent pixels (nothing
  left: no subtitle); menu SPUs are not. A picture's time is that of the
  packet completing its SPU; a packet discarded for control sequences
  past its own size keeps an SPU being put together, a failed one drops
  it.

Checked by `vobsub_decoding` (foxden-media): a PGS script turned into a DVD
track by ffmpeg's `dvdsub` encoder in Matroska beside a lossless black
video, demuxed by `SourceDemuxer` and decoded by us, against ffmpeg
overlaying the same file, every frame it gives within 1, at 720x576 and
720x480, stopping at the next subtitle and at the encoder's 0xFFFF "no
end"; unit tests cover the guessed palette, an HD SPU with 8-bit runs,
reassembly and damage.

## Overlays in the stage (P16.10c)

`PlaceboStage::upload_overlay` makes an `OverlayImage` (an RGBA8
texture, straight alpha) and `PlaceboStage::render` draws a list of
`Overlay`s (an image stretched over a rectangle in target pixels) on
the target frame, after scaling and tone mapping: libplacebo target
overlays (`PL_OVERLAY_COORDS_DST_FRAME`, RGB full range,
`PL_ALPHA_INDEPENDENT`), their RGB taken in the target's colour space.

This is what jellyfin-ffmpeg 7.1's `overlay` does: it negotiates the
RGBA input's conversion with the main input's matrix (opaque red over
BT.709 video gives Y 63, Cb 102, Cr 240; over BT.470BG Y 81, Cb 90,
Cr 240) and blends in YUV. libplacebo blends in the target's encoded
RGB before converting; the conversion is affine, so the result is the
same up to clipping and chroma subsampling at overlay edges.

Checked by `placebo_stage::overlays_are_drawn_in_the_target_colours`
(foxden-gpu): an opaque red overlay gives those BT.709 values within 1, a
half-alpha white one stretched from 2x2 blends luma within 2 of the
YCbCr mix, and the picture outside is untouched.

## Burn-in on the GPU path (P16.10d)

`GpuTranscode::check` takes jobs burning an embedded PGS or VobSub
track in (`PictureSubtitleCodec`) when Jellyfin's graph would draw it
(a known output size); text subtitles, sidecar picture files and other
picture codecs (DVB) stay with ffmpeg.

- Placement: `SubtitleScaling` is Jellyfin's
  `GetGraphicalSubPreProcessFilters` rule, now shared by the ffmpeg
  arguments (`filters()`) and the GPU (`place()`): a canvas of the
  output's shape (within 0.01) is stretched to the output size
  (`GetFixedOutputSize`); another is scaled to the output height
  (`scale=-1`: `av_rescale`), then centred by `pad` (truncated) or
  `crop` (`lrint`), both offsets made even because the chain runs in
  yuva420p, the overlay's input. Bitmaps not inside the canvas are
  skipped, as `sub2video` skips them. The canvas is the subtitle
  stream's probed size, or the video's.
- Timing: `SubtitleTimeline` feeds each segment's subtitle packets
  (read alongside the video, `SideStream`, not ending the read) to one
  decoder in file order, skipping packets already fed, and keeps the
  pictures with their `sub2video` times in microseconds
  (`av_rescale_q`). A video frame shows the last picture starting at or
  before its time, unless that picture's end is less than the frame's
  time less 1 µs, or it has no bitmaps. Pictures replaced more than
  two minutes before the segment asked for are dropped; asking for a
  time before what is kept starts the decoder again there, as ffmpeg
  starts again after a seek (a subtitle shown from before then is not
  drawn until the next).
- Each picture's bitmaps are uploaded once (`OverlayImage`) and drawn
  on every frame it shows.

## Text subtitles on the GPU path (P16.10e)

Text subtitles are drawn by foxden-ass (ADR 0058) from the file Jellyfin's
`subtitles=` filter reads (`burn_in_files::prepare`, run by the segment
route before a GPU transcode opens), turned into ffmpeg's script by
`BurnInScript`; the check takes them when that file's format is one it
reads and the system has fonts.
- Size: `subtitles=` is last in the chain, so libass draws on the
  output frame; the rasterizer is made at the encode's size and its
  cropped bitmap placed unscaled.
- Time: the frame's presentation time in whole milliseconds, truncated
  (`vf_subtitles` passes `pts * time_base * 1000` to a `long long`),
  compared with the script's times as they are: HLS copies timestamps,
  so a track extracted relative to the file's start is drawn against
  the source's times, as ffmpeg draws it. SubRip and WebVTT cues keep
  their millisecond times beside the script (`BurnInScript::cues`,
  amended 2026-12-27, P35): `subtitles=` hands them to libass in
  milliseconds, while a script line's times are read in centiseconds,
  as libass reads them, so lines would round them to 10 ms steps
  (ffmpeg's `ass` encoder does). A negative duration shows to the end,
  as libavcodec's unsigned `end_display_time` makes it.
- Fonts: the system's (fontconfig alias rules) and every file in the
  media's attachment folder, as `fontsdir`.

Checked by `gpu_burn_in` (foxden-media): Matroska files of x264 video
(256x192) and the clean PGS script on a 640x480 canvas (stretched) and
a 1920x1080 one (scaled and cropped), cut into one-second segments on
the GPU (HEVC output) and compared with jellyfin-ffmpeg running the
same filters and `overlay` on the same file: every frame within 40 dB,
ours within a few levels of ffmpeg's on the samples its subtitle
changes, and almost no sample far from ffmpeg's (a missing or extra
subtitle fails). A SubRip file is compared with `subtitles=` on the
same frames: the drawn box within a pixel of libass's on exactly the
frames it draws, with 86-94% of its changed samples.
