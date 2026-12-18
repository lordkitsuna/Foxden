# 0013. Audio tags read like ATL, on our own tag readers

## Context

Jellyfin 10.11 takes music metadata from ATL 7.9 (`AudioFileProber`):
ATL's field names per format (ID3v2 frames, Vorbis comments, MP4 atoms,
APE, Matroska), its tag priority (ID3v2, APE, native, ID3v1), how it
joins multiple values, parses dates and track numbers, and names
non-standard fields decide what users see. P6.4 named lofty, whose
own key mapping differs from ATL's. foxden-probe already reads ID3v1/v2,
Vorbis comments, MP4 metadata and Matroska tags (ADR 0009), but converts
them to ffprobe's keys.

## Decision

foxden-probe's tag readers also keep the raw fields (frame ids or keys with
their separate values). A port of ATL's reading rules builds ATL's view
(standard fields plus additional fields) from them, and a port of
`AudioFileProber.FetchDataFromTags` maps that view to item metadata.
APEv2 gets a small reader of its own. lofty is not used.

## Consequences

One parser per tag format, shared by probing and tag reading; parity
with ATL is testable field by field. ATL's quirks are reproduced unless
ADR 0012 applies. Writing tags stays out of scope (read-only, docs/architecture.md section 1).
