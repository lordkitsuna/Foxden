# 0064. SyncPlay: the group keeps its own clock

## Context

Jellyfin's SyncPlay pauses the whole group while any member buffers,
with no time limit, and pauses everyone when someone joins. One slow
or disconnected member stalls everyone, often for good. A tick and
millisecond mix-up and one fixed 500 ms tolerance make slow links loop
on corrections. Late joiners start at the wrong position because the
queue snapshot's `LastUpdate` and `StartPositionTicks` disagree. The
clients (jellyfin-web, which the Android app, Jellyfin Desktop, webOS
and Tizen show) only follow the server's timed commands. Their own
sync correction has been off by default since 10.9.

## Decision

The user decided (2026-12-11): the group keeps playing on its own
clock, and a member who stalls, lags, joins late or reconnects catches
up alone.

- `foxden-sync-play` (L1, no I/O) holds the groups' state machine. Requests
  and a timer tick go in with the current time; the messages to send
  come out.
- Deliberate pause, unpause, seek, stop and queue changes apply to the
  whole group, as in Jellyfin. A new item or seek waits for every
  member for at most 15 s, then starts with those who are ready.
- A member behind by more than its tolerance (500 ms, more on slow
  links) gets a seek, sent to it alone, to where the group will be once
  it has loaded. When it is ready, an unpause timed for the moment the
  group reaches that point. The lead is learned from its load times.
  After three misses the member plays on its own, and the server tries
  again a minute later.
- A disconnected member stays in the group for 60 s and is resynced
  when it comes back.
- Group messages go to every socket of a session.
- Queue snapshots carry `LastUpdate` = their sending time and the
  position at that time.
- A server setting brings back waiting for everyone. Even then, a
  member's stall pauses the group only after 2 s and for at most 60 s.

## Consequence

Same wire protocol and endpoints. Members of one group may be a
fraction of a second apart.

The syncplayv2 project's conformance kit (kontell/syncplay-conformance)
does not apply: it tests that project's protocol v2 extension
(`StateSnapshot`, `Members`, position beacons, `/SyncPlay/Hello`), which
jellyfin-web, the apps and Jellyfin Desktop do not speak, and two of its
scenarios require a stalled member to pause the group, which this
design avoids.
