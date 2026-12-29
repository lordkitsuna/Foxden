# 0083. Channels in the home Next Up are opt-in

## Context

A user's Subscriptions library (ADR 0010) has a series per channel they
follow, and a channel's next video is always there: the home screen's
Next Up filled with them and pushed out local media. Capping them at two
(2026-12-29) kept the row usable but chose the channels by when one was
last played, not by what the user cares about. The user asked to choose:
local series stay tracked until dropped (ADR 0026), channels should stay
out until the user tracks them.

## Decision

A per-user mark on a series of the user's own libraries,
`/foxden/Users/{userId}/Items/{itemId}/Tracked` (`GET` says whether the
item's channel can be tracked and is; `POST` and `DELETE` set and clear
it; an episode or season stands for its series; other items answer 400).
`/Shows/NextUp` over every library (no `parentId` or `seriesId`) leaves
out the series of the user's own libraries they do not track, then keeps
at most `HomeNextUpLimit` next episodes of the tracked ones (the series
played last), a per-user option on the rustpiped link (0 to 100, 2 by
default, `POST /foxden/Users/{userId}/Rustpiped/Options`, shown in
`GET /foxden/Users/{userId}/Rustpiped`). Playing a video does not track
its channel. The library's own Next Up row (`parentId`) and Continue
Watching are unchanged (Continue Watching keeps its cap of two).

## Consequences

The home Next Up shows only channels the user chose. Stock clients
cannot set the mark: until the user tracks a channel in foxden-web (the
item page's "⋯" menu), no channel appears in any client's home Next Up;
once tracked, every client shows it. One more table (`tracked_series`)
and a column on `rustpiped_accounts`.
