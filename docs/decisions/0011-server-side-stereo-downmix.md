# 0011. Stereo downmix on the server

## Context

Multichannel audio often sounds hollow or echoey on stereo devices,
especially Android. When a client direct-plays 5.1 it folds the surround
channels (ambience, reverb, phase-shifted copies) into left and right
itself, and the server cannot influence that mix. When the server
transcodes, Jellyfin 10.11 offers `DownMixStereoAlgorithm` (None, Dave750,
NightmodeDialogue, Rfc7845, Ac4) and `DownMixAudioBoost`, defaulting to the
plain mix.

## Decision

- Implement all five algorithms and the boost as Jellyfin does, with
  Dave750 (centre kept, surrounds lowered) as our default.
- Add a per-user and per-device preference, "downmix on the server", off
  by default (ADR 0005: set through `/foxden/` and our web client). When on,
  playback decisions treat that device as stereo-only, so it receives a
  server-mixed stereo track; video still direct-plays or remuxes.

## Consequences

Devices with the preference cost an audio transcode (cheap). The server
cannot know whether a phone is on headphones or a receiver, so the choice
stays with the user per device. A plain Jellyfin client without the
preference sees Jellyfin's behaviour, apart from the better default mix.
