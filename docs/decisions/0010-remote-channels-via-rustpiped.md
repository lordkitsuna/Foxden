# 0010. Remote channels (YouTube, Twitch) through rustpiped

## Context

The owner wants the user's YouTube and Twitch subscriptions to show up as
a library: subscribed channels only, no search or discovery. The owner
also maintains rustpiped, a Piped-compatible Rust server (Postgres, behind
nginx) that already handles YouTube and is adding Twitch under its `/x/`
extension API. Its coordinator answered our questions on 2026-11-20
(rustpiped commit 5f600b7).

## Decision

- jellyfin-rs talks only to rustpiped, never to YouTube or Twitch.
  rustpiped proxies all media and images, so Jellyfin clients need no
  special headers.
- Each Jellyfin user links one rustpiped account. We store a per-user API
  key (requested), not a password.
- A "remote channels" library type: one folder per subscribed channel, one
  item per video, VOD or live stream. Items are stored in our database, as
  for local media. Media URLs are never stored: playback resolves them from
  rustpiped at play time, and again after about 6 h for long sessions.
- Sync polls rustpiped's store, never the upstream platforms:
  - the merged feed every 10–15 min, with a since-cursor (requested);
  - Twitch live status every 1–2 min;
  - a channel's back catalogue paged once, when it is first added.
  Removal is lazy: a 404 from `/streams` marks an item gone. A 500 or 503
  means retry later, with backoff and `Retry-After`.
- Playback uses one HLS URL per item: rustpiped's `/x/hls/{id}.m3u8`
  (H.264/AAC, requested), and Twitch's proxied live/VOD HLS. Clients can
  direct-play it, and our transcoder can take it as input when needed.
- Played state lives in Jellyfin. Two-way sync with rustpiped's
  `/x/history` is optional, per user.
- Shorts, upcoming premieres and members-only videos are hidden by
  default (per-library options). Age-restricted videos get a parental
  rating so that existing parental controls apply.

## Requested from rustpiped (all `/x/`, additive)

Needed:
1. `/x/hls/{id}.m3u8`, one combined HLS playlist per YouTube item.
2. `/x/feed?since=&cursor=` covering YouTube and Twitch, with `service`,
   `kind` and absolute timestamps.
3. Item flags: `kind`, `scheduledStartMs`, `membersOnly`, `ageRestricted`.
4. Per-user API keys, and a rate-limit exemption for a trusted backend
   (all our requests come from one address).

Wanted:
5. `maxHeight` on the HLS playlist, for per-user bitrate limits.
6. Twitch VOD expiry date, so expired VODs leave the library on time.
7. `"available": false` on channels in an `/x/` subscription list.

Not needed: feed retention config (we keep our own items), a thumbnail
sizes array for YouTube (fixed file names), clips, chat.

## Consequences

A rustpiped instance is required for this library type. The library is
only as fresh as rustpiped's refresher (15 min–6 h per channel). Twitch
items arrive once rustpiped's Twitch phase ships; YouTube can start first.
The feature is an extension (ADR 0005): plain Jellyfin clients see
ordinary folders and videos.
