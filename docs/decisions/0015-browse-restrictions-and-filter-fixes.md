# 0015. Browse restrictions always apply; filter bugs fixed

## Context

Porting `/Items` showed that a user's limits can be bypassed and some
filters do not do what they say: `maxOfficialRating` replaces the
user's own maximum, `hasParentalRating=true` skips the unrated-item
block, items requested by id ignore library access, `IsLiked` and
`IsFavoriteOrLikes` ignore likes, `personTypes` is ignored, and
`hasTrailer`, `hasThemeSong`, `hasThemeVideo` and `hasSpecialFeature`
all test for "any extra".

## Decision

A user's restrictions (libraries, maximum parental rating, blocked
unrated kinds, blocked and allowed tags) apply to every query made for
them, in addition to any request filter. Items requested by id from a
library the user cannot see are dropped. The listed filters do what
their names say. Parameters, response shape and paging stay Jellyfin's.

## Consequences

A restricted user never sees more than their policy allows, whatever a
client sends. Some filtered lists differ from Jellyfin's for the same
request; those requests were already wrong there.
