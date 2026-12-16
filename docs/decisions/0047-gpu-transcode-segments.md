# 0047. GPU transcode segments

## Context

P16.5b1 turns the GPU pieces (decode ADR 0044, stage ADR 0045, encode
ADR 0046) into HLS segments. Transcode playlists have equal-length
segments (`SegmentPlan::equal_lengths`), so segment boundaries do not
fall on source keyframes, and clients ask for any segment in any order
(seeking), each in its own request.

## Decision

- `foxden_media::gpu_transcode::GpuTranscode` makes one segment per call,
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
- foxden-media's `gpu` feature (default) builds it; foxden-api's `gpu` and
  foxden-server's `vulkan` turn it on.
- Serving (P16.5b2): `GpuBackend` accepts HLS jobs `GpuTranscode::check`
  takes when the startup probe's capabilities decode the source profile
  at its coded size and encode H.264 High at the output size; progressive
  jobs stay with ffmpeg. foxden-api keeps the playback's `GpuTranscode` open
  in `HlsJobs` like a remux source (the key includes the video output,
  so a quality change is another playback) and makes segments on a
  blocking thread. One `VideoDevice` (`SharedGpu`) is opened by the first
  GPU segment and shared by all: Vulkan objects are per segment, queue
  submissions take the device's queue lock.
- (P16.6c2) HEVC sources too: 8-bit and 10-bit 4:2:0 (`yuv420p`,
  `yuvj420p`, `yuv420p10le`), through `HevcStream`/`HevcDecoder` and the
  stage's P010 input, to the same 8-bit H.264 output. HDR sources (PQ or
  HLG transfer, or a Dolby Vision configuration) are declined until
  tone mapping (P16.7). The decode reaches past the ending keyframe when
  pictures it leads are shown inside the segment (open GOPs: CRA
  pictures with RASL pictures, H.264 recovery points with leading B
  pictures): the keyframe and those pictures are decoded with the
  segment (`segment_window::collect` with `VideoCut::Decode`), and the
  next segment, starting at that keyframe, skips them.
- A segment the GPU fails to make answers 500 and drops the playback,
  as a broken remux does; there is no fallback to ffmpeg mid-playback.

## Consequences

Seeking costs at most one source GOP of extra decoding per segment, and
segment starts are exact (every picture once across segments). Making
the GPU objects per segment costs some milliseconds each; P16.5b2 can
keep them if that matters. The clip test transcodes 320x240 to 256x192
at about 40 dB luma against the source scaled with bicubic.
