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

## rustpiped's reply (2026-11-20)

All seven requests are accepted, under `/x/`. Their proposed order:
`/x/hls` with `maxHeight`, then the Twitch follows and `/x/feed` plus
`/x/subscriptions`, then API keys, then Twitch live playback, then Twitch
VODs. They estimate the YouTube side in about 2 days and Twitch playback
and VODs in 3–4. Facts that shape our side:

- **Feed:** ordered by discovery time (when rustpiped first stored the
  item), with an opaque cursor of (discoveredAt, service, id).
  - We store the cursor as our high-water mark. No overlap window is
    needed.
  - `uploaded` is the publish time, for display.
  - `channels=service:id,…` can filter.
- **Item fields:** `service`, `id`, `channelId`, `kind`, `scheduledStartMs`,
  `membersOnly` and `ageRestricted`, the last two `null` until rustpiped
  has checked them.
  - We treat `null` as unknown: shown, and filled in later from
    `GET /x/streams/{service}/{id}`.
- **HLS:** the master points at rustpiped's own variant playlists, which
  have `BANDWIDTH`, `RESOLUTION`, `CODECS` and `FRAME-RATE`, with AAC as a
  separate `EXT-X-MEDIA` group.
  - A freshly fetched master is good for at least 2 h. We fetch it again
    for longer sessions.
  - Live items use the same URL.
- **Auth:** `Authorization: Key <key>`. Keys are created in rustpiped's
  web UI and each gets its own rate-limit bucket.
- **`/x/subscriptions`:** `service`, `id`, `name`, `avatar`, `available`,
  plus `banner` and `description` when stored.
- **Twitch images:** `thumbnailTemplate` with `{width}x{height}`
  placeholders, proxied, plus a ready 640x360 `thumbnail`.
- **Twitch VODs:** `expiresAt` comes from the creation date plus the
  channel's retention; muted segments only if cheap to get.
