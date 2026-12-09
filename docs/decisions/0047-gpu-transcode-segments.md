# 0047. GPU transcode segments

## Context

P16.5b1 turns the GPU pieces (decode ADR 0044, stage ADR 0045, encode
ADR 0046) into HLS segments. Transcode playlists have equal-length
segments (`SegmentPlan::equal_lengths`), so segment boundaries do not
fall on source keyframes, and clients ask for any segment in any order
(seeking), each in its own request.

## Decision

- `jf_media::gpu_transcode::GpuTranscode` makes one segment per call,
  like `RemuxSource`: it reads from the keyframe before the segment's
  start (the remuxer's seek), decodes up to the first keyframe after its
  end, and encodes the pictures shown inside it with a fresh encoder,
  the first as an IDR picture. Segments are independent; no encoder
  state is kept between requests.
- Output times are the source's presentation times in its time base;
  with no B pictures, decode times equal them and the video track has no
  edit. The last picture lasts until the first one after the segment.
- Audio is copied exactly as the remuxer copies it (same tracks,
  fragments and TS packaging); only video is re-encoded. Jobs that also
  transcode audio, change the frame rate, or start from anything but
  progressive 8-bit 4:2:0 H.264 are declined (`GpuTranscode::check`)
  and go to ffmpeg.
- The encode (`gpu_encode_settings::h264_settings`): the job's output
  size made even, the source's frame rate and colours (passed through,
  no tone mapping), VBR with the job's video bitrate as average and
  peak (Jellyfin's `-maxrate`), an IDR picture at least every ten
  seconds.
- The GPU objects (stage, decoder, encoder) are made per segment from a
  `VideoDevice` the caller owns; the call blocks while the GPU works.
- jf-media's `gpu` feature (default) builds it; jf-api's `gpu` and
  jf-server's `vulkan` turn it on.

## Consequences

Seeking costs at most one source GOP of extra decoding per segment, and
segment starts are exact (every picture once across segments). Making
the GPU objects per segment costs some milliseconds each; P16.5b2 can
keep them if that matters. The clip test transcodes 320x240 to 256x192
at about 40 dB luma against the source scaled with bicubic.
