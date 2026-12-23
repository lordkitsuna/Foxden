# 0078. GPU playbacks make the next segment ahead on a second lane

## Context

A GPU playback made its HLS segments one at a time, on request, with
one `GpuTranscode`. Each frame's decode, render and encode wait on the
host in turn, so one transcode leaves the GPU's engines idle much of the
time: on the development machine's integrated GPU it makes about 105
frames a second, while two at once make 2.2 times as many
(`docs/pitfalls.md`, "GPU segment costs"). Overlapping the stages
inside one transcode would gain about 1.3 times and needs unsafe
lifetimes; keeping its setup between segments saves under 1 %.

## Decision

- A GPU playback holds a `GpuSegmentLanes` (foxden-media): up to two
  `GpuTranscode`s, the second opened when first needed. A request for
  segment n waits for n (made by a free lane, or already being made)
  and starts n + 1 on the other lane. Made segments wait in memory
  until asked for; on a seek those the client skipped are dropped.
- Segments are independent (each decoded from its own keyframe and
  encoded from a fresh one), so a lane can take any of them; both lanes
  make byte-identical segments to one transcode taking them in order.
- Playbacks burning in picture subtitles (PGS, VobSub) keep one lane:
  the subtitle timeline needs every segment's packets in order.
- Remuxes are unchanged: they are bounded by reading, not by the GPU.

## Consequence

A client fetching segments back to back gets them about 2.2 times as
fast (`gpu_costs::read_ahead_lanes`, ignored). A GPU playback uses
twice the GPU memory while both lanes are open, and the work of one
segment ahead may be wasted on a seek or a stop. Many GPU playbacks at
once gain little: the GPU is then busy anyway.
