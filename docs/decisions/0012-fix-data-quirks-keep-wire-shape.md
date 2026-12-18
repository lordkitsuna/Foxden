# 0012. Fix Jellyfin's data bugs, keep its wire shape

## Context

Porting `ProbeResultNormalizer` turned up bugs that only change values:
the iTunes `iTunMOVI` reader skips the last key and lets each key wipe
the people; WTV premiere dates parse the release year instead of the
broadcast time; whitelisted artists leave a stray "|" artist; mkvmerge's
nine-digit `DURATION` tags fail `TimeSpan` parsing. The user's rule:
clients must keep working; what they display may change.

## Decision

Wire shape is fixed: routes, field names, types, nullability, status
codes, IDs, enum values and formats match Jellyfin exactly (docs/architecture.md section 3.4).
Values that come from parsing user data may be corrected where Jellyfin
is plainly wrong, when the corrected value is one Jellyfin itself could
produce for other input. Each such fix is listed in the code comment
with "ADR 0012" and in `docs/pitfalls.md`. Defaults clients may depend
on (level 0 on audio streams, `IsAVC` false, width 0 on subtitles) stay.

## Consequences

Metadata is more complete than Jellyfin's for the same files. Tests
comparing against Jellyfin output must allow these listed differences.
A fix that would need a new field or shape goes under `/foxden/` (ADR 0005)
or not at all.
