# 0026. Dropping a series from Continue Watching and Next Up

## Context

Jellyfin keeps a started video in Continue Watching and a started series
in Next Up until it is finished; a user who gives up on a show can only
clear it by marking episodes played, which falsifies their history. The
user asked for a "stop tracking this series" menu entry that lasts until
they play it again.

## Decision

A per-user mark on a series or a video, set and cleared through
`/foxden/Users/{userId}/Items/{itemId}/Hidden` (an episode or season marks
its series). Marked videos and the episodes of marked series leave
`/UserItems/Resume`; marked series leave `/Shows/NextUp` unless asked for
by `seriesId`. Starting playback of the item or any episode of the series
clears the mark. It is an extension under ADR 0005: switchable
(`HiddenResumeItems`), stock clients see only shorter lists.

## Consequences

Watch history stays true. Stock clients cannot set or see the mark; only
foxden-web offers the menu entry. One more table and one more query filter.
