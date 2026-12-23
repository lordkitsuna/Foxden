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
  encoded from a fresh one), so a lane can take any of them: the lanes'
  segments hold the same samples with the same timing as one transcode
  taking them in order (byte for byte while the GPU does nothing else;
  a hardware encoder's sizes may change with other work on it).
- A playback reads ahead only while it has the GPU to itself: no other
  GPU playback asked for a segment in the last 30 seconds
  (`GpuPlaybacks`). With others playing, the GPU is busy anyway, and a
  second lane each would only cost encode sessions (some drivers cap
  them) and memory; a playback's spare lane closes once idle, and
  comes back when it is alone again.
- A spare lane that cannot open (an encode session limit, GPU memory)
  leaves the playback on the lane it has, with a warning in the log;
  the segment is made there instead of failing.
- Playbacks burning in picture subtitles (PGS, VobSub) keep one lane:
  the subtitle timeline needs every segment's packets in order.
- Remuxes are unchanged: they are bounded by reading, not by the GPU.

## Consequence

A client fetching segments back to back gets them about 2.2 times as
fast (`gpu_costs::read_ahead_lanes`, ignored). A lone GPU playback
uses twice the GPU memory and two encode sessions while both lanes are
open, and the work of one segment ahead may be wasted on a seek or a
stop. Several GPU playbacks at once use one lane each, as before.
