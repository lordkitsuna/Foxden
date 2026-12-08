# 0038. Sleep timer by episodes

## Context

PLAN P15.12e asks for a sleep timer that stops playback after a number
of episodes. jellyfin-web 10.11.11 has none (its sources have no sleep
or "stop after" setting; "sleep" appears only in scheduled task
triggers), so this is ours: no wire format or stored key of
jellyfin-web's to follow.

## Decision

- The timer counts the episodes still to play, the current one
  included: "After this episode" is 1, "After {n} episodes" is n
  (1 to 5). The player's OSD offers it in a menu of its own, shown for
  episodes with a next episode (anything else stops at its end anyway),
  with "Off"; its button is highlighted while a timer runs.
- Each move to the next episode uses one: the automatic one at the end
  and the viewer's own ("Start now", the next-episode key). When the
  current episode is the last the timer allows, its end plays nothing
  more and the timer is cleared; its "Up next" card is not shown. An
  explicit move from that last episode is the viewer's choice: it
  plays, and the timer ends.
- It is per tab, not a setting: kept in session storage under
  `rssleeptimer` (the `rs` prefix of ADR 0005), so it survives the page
  change to the next episode and a reload, and is gone with the tab. It
  is not sent to the server and other devices do not see it.

## Consequences

A viewer falling asleep stops after the episodes they chose, also
across our page swaps. A timer left set in a tab still counts the next
series played there until it runs out or is turned off; the menu shows
it. A time-based timer (minutes) could join the same menu later.
