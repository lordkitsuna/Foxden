# 0017. No multiple versions or multi-part videos

Replaced by ADR 0080 (2026-12-24): versions are found by file name
again, as Denkeeper names them; multi-part videos stay unsupported.

## Context

Jellyfin can show several files of one movie or episode as versions of a
single item (found by file name, or merged by an administrator through
`/Videos/MergeVersions`), and joins multi-part files into one item. ADR
0003 already stopped the scanner from recognising either. Sonarr and
Radarr keep one file per episode or movie, and their naming and episode
order are what we rely on; a lower quality copy is what transcoding is
for. The user decided (2026-12-05) to drop the feature altogether.

## Decision

Every video item has exactly one file and one media source. Items are
never merged: `POST /Videos/MergeVersions` is refused with 400 (an
administrator still needs to pass the policy first) and changes nothing;
`DELETE /Videos/{itemId}/AlternateSources` succeeds with nothing to
remove; `GET /Videos/{itemId}/AdditionalParts` is an empty list. DTOs
send `MediaSourceCount` 1, no `PartCount`, no `LocalAlternateVersions`,
and `PlaybackInfo` one media source.

## Consequences

No version storage, grouping or source selection logic; one file per
item keeps playback decisions simple. Wire shapes are unchanged; a client
asking to group versions gets an error message. A library with duplicate
files shows them as separate items.
