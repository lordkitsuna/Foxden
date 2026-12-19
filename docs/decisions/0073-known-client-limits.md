# 0073. Known clients' limits over their profiles

## Context

Clients describe what they play in the device profile they send, and
the server decides from it (`StreamBuilder`, ADR 0019). Some profiles
claim what the app cannot do. jellyfin-web, which the Samsung TV app
(jellyfin-tizen, `Client="Jellyfin for Tizen"`) bundles, reports FLAC as
playable on every Tizen TV without asking the browser. Tested on
2026-12-19 on a Tizen 8 TV: every FLAC song stalled at its start (16 and
24 bit, 44.1 and 48 kHz, with and without an embedded cover) and the
app moved on after seconds, while Ogg Opus and AAC songs sent the same
way played. The server answered those requests correctly (ranges,
`HEAD`); Jellyfin would have made the same decision. The safe retry
(ADR 0019) does not help: it takes back our own bolder layers, not what
the client's profile claimed, and the app reports no failure.

## Decision

- `foxden_media::known_client::KNOWN_CLIENTS` lists apps, by the name
  they send, with what their profile cannot be trusted on: audio codecs
  never played directly as audio files, and the format audio files are
  converted to instead. The user decided on 2026-12-19 that the Samsung
  app gets FLAC as Opus at 192 kbit/s ("transparent in almost all
  media"), streamed over HTTP in Ogg, which the app played.
- The `KnownClient` layer applies first in a decision: the refused codecs
  are excluded from the profile's audio direct play entries (an entry
  left with none is dropped) and the audio streaming transcoding profile
  is replaced by the app's format, keeping its channel limit. It is
  recorded in the decision records, and an administrator can turn it off
  for one device (`DisabledLayers`, ADR 0019 item 8), for a TV that turns
  out to play FLAC.
- Only audio files are covered. For videos jellyfin-web already leaves
  FLAC out of the audio codecs it claims on Tizen
  (`canPlayAudioFormat('flac') && !browser.tizen`), so FLAC tracks in
  videos are converted from the profile alone (seen on the same TV:
  `AudioCodecNotSupported` for an MKV with FLAC).

## Consequences

FLAC music plays on Samsung TVs, lossy at a rate few can tell apart,
for a small ffmpeg job per song (no GPU needed). A wrong entry would
cost quality but not playback, and the per-device switch undoes it. New
entries need a test on the real app; the name an app sends is the key,
so a renamed app falls back to its profile.
