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

## Notes

- 2026-12-11: rustpiped's integration guide (2026-12-10) fixes the
  contract. Available: API keys (`Authorization: Key`), 30 requests/s
  per key, `/x/subscriptions`, `/x/feed` (`since`, `cursor`, `limit` up
  to 200, `channels`), `/x/live` (Twitch), `/x/streams/{service}/{id}`,
  `/x/hls/...` playlists that need no key, `/x/history`. Item key:
  `service` + `channelId` + `id` (Twitch broadcast ids are unique only
  per channel). Planned, additive, announced in `GET /config`
  `extensions`: `itemFlags` (A: `membersOnly`/`ageRestricted`, a
  `reason` on playback errors), `channelMeta` (B: banner,
  description), `twitchArtwork` (C: a fixed `thumbnails` size list
  instead of the template, `vod`/`ended` kinds, the batch lookup
  `GET /x/feed/items`), `youtubeLive` (D). Unknown kinds are kept and
  not playable.
- 2026-12-11: the guide corrects two statements above. A 500 means
  the item exists but cannot be played (age-restricted, private): show
  rustpiped's `message`, do not retry; 502 and 503 are the ones to
  retry, 429 after `Retry-After`. A fetched master playlist is good
  for at least 2 hours (not 6): fetch it again for longer sessions or
  after a long pause. Errors are told apart by status, never by the
  `error` field. Twitch playback routes take the channel's login,
  which can change; channels are kept by the numeric id. Twitch items
  have no `uploaded`: they are dated by `startedMs`. Fields of parts
  not shipped are `null`, so every reader tolerates `null`.
- 2026-12-11: presentation. Each linked user gets a TV-shows library:
  a channel is a series, a season per year, an item an episode dated
  by `uploaded`, so every Jellyfin client shows Next Up, Continue
  Watching and Latest for it unchanged. Sub-steps: P20.9a–h.
- 2026-12-11: P20.9b. A user's library is a library they own
  (`libraries.owner_id`): seen by them alone, administrators included,
  never scanned; an administrator names the instance, each user links
  with their own key, checked against rustpiped before it is kept.
- 2026-12-14: P20.9h, part A (`itemFlags`). The feed sends an item
  once, mostly before rustpiped knows its flags, so each sync rechecks
  the YouTube episodes of the last 14 days (at most 500) through the
  batch lookup `GET /x/feed/items`: an age-restricted video is rated
  `18` (an age, which every rating system reads as adults only, so
  parental controls hide it), a members-only one leaves the library.
  A refused playback (`reason` `age_restricted`, `members_only`,
  `private`, `geo_blocked`) answers `PlaybackInfo` with `NotAllowed`.
  Part B (`channelMeta`) needed nothing more: series already take the
  banner (as their Banner image) and the description.
- 2026-12-14: P20.9h, part C (`twitchArtwork`). A saved Twitch
  broadcast is an episode keyed by its VOD id
  (`rustpiped://<owner>/twitch/vod/<channel>/<vod>`), so the feed's
  `vod` item and the channel's VOD list meet in one; it plays
  `/x/hls/twitch/vod/{vodId}.m3u8` (no `maxHeight`: only YouTube's
  playlist takes it), and leaves when `expiresAt` passes. A live
  episode whose broadcast has ended is looked up in `/x/feed/items`:
  saved, it comes back as its VOD's episode (a new id: live
  broadcasts keep no position worth carrying); `ended`, missing, or a
  failed lookup remove it; still `live` there (rustpiped not caught up)
  keeps it until a later sync. A Twitch channel's saved broadcasts of
  the first sync's 90 days are read once (`/x/channels/twitch/{login}/videos`,
  at most 10 pages), on its first sync, or on the next one for channels
  synced before; the series' `DateLastRefreshed` records it. Live
  episodes show Twitch's preview, served from rustpiped rather than
  kept (its address changes every few minutes).
- 2026-12-14: P20.9h, part D (`youtubeLive`). A YouTube stream is its
  video's episode (the same id as its recording): from the feed's
  `live` item, or made from `/x/live` when the feed has not sent it.
  It has no run time while live, which playback reads as endless; the
  recheck through the batch lookup turns it into the recording (a run
  time, a playlist cached apart from the stream's). P20.9h is done.
- 2026-12-29: YouTube's check on guests now refuses rustpiped's plain
  stream links for this server, and `/x/hls` stays a guest's. So a
  recorded YouTube video whose detail (`/x/streams/youtube/{id}`,
  fetched with the owner's key) names `dash` plays rustpiped's
  signed-in DASH manifest (`/x/dash/{id}.mpd`) instead. rustpiped
  serves that manifest and every segment in it only to the key that
  opened it, so:
  - Clients never get it: `PlaybackInfo` offers no direct play, and
    the server remuxes (H.264 and AAC are chosen first, so most clients
    get a copy) or transcodes it. The representations are the tallest
    within the client's limits, the audio's bits counted.
  - ffmpeg reads it through `remote_relay`, a listener on a loopback
    port of its own: the key would otherwise go on ffmpeg's command
    line (jellyfin-ffmpeg 7.1 cannot read `-headers` from a file),
    which is logged and seen in the process list. A relay is opened
    per playback (owner, manifest, limits), named by a random token,
    and shared by that playback's requests (each new manifest is a new
    stream on rustpiped, which can take seconds to open: YouTube's
    ad-break wait); one unused for an hour is forgotten.
  - ffmpeg gets HLS from the relay, not DASH: jellyfin-ffmpeg builds
    without libxml2 (the Arch package's, 8.1) have no DASH demuxer and
    refuse any manifest with "Invalid data found when processing
    input". The relay reads the manifest itself and serves a master
    playlist: the chosen video representation as its variant (first,
    so ffmpeg numbers it 0), the chosen audio one as its audio
    rendition, each a media playlist of its `SegmentList`'s
    initialization (`EXT-X-MAP`) and segments, their lengths from the
    `SegmentTimeline`; a `BaseURL` is one segment as long as the
    presentation. WebM goes in too, named `.mkv` (ffmpeg's HLS reader
    takes it so): rustpiped lists only the formats YouTube started
    sending, which may be Opus alone for the audio. MP4 is still chosen
    first; a stream with no audio to play is refused, not played
    silent. It names each address by representation and
    number, not rustpiped's signed address. rustpiped drops a stream idle for 120 s (a paused
    playback) and its addresses expire after 12 h: a segment answered
    404 or 403 makes the relay fetch the manifest again and send the
    request, once, to the address of the same representation ending in
    the same path segment (the SABR sequence number, `init`, or the
    plain shape's `videoplayback`), not the same position: a new stream
    lists from the segments it has measured. With no such address (the
    representation not described by the new stream, or the plain shape
    where a list was) the relay is given up rather than another
    representation put in (ffmpeg holds the first one's
    initialization); the next ffmpeg started opens a new one.
  - A SABR stream is pushed from one position at a time: rustpiped
    seeks it for a request more than 60 s ahead of or behind that
    position, and a stream made to jump back and forth can end: a 502
    whose text ends in `(session:transport)` (its connection to YouTube
    failed) or `(session:stalled)`. So a remote source
    is read by one ffmpeg (no segment-parallel encode), and the
    stream's own 502 opens a new stream like a 404. Refetches in a
    row wait 1, 2 and 4 s; after three, or when a new stream lacks the
    segment, the relay is given up: it answers ffmpeg itself (nothing
    more reaches rustpiped) and its playback is refused for a minute,
    so a client stepping on from segment to segment does not open a
    stream for each (2026-12-29: about 130 requests a second for a
    minute before this). rustpiped allows 4 streams per user.
  - The streams are described with the formats' bit rates: without
    one, no client's bit rate limit lets the video be copied, and every
    video was encoded again (1080p60 to HEVC on the CPU, below real
    time).
  - Both of rustpiped's shapes pass through: a `SegmentList` of signed
    addresses, or a `BaseURL` read in byte ranges (`Range` passed on).
  - Every absolute address in the manifest must be on rustpiped's
    origin (`DashManifest::parse`), as with the HLS playlists.
  - Without `dash` (live streams, which `/x/dash` refuses; a rustpiped
    before the route) playback stays on `/x/hls`, as before.
- 2026-12-29: rustpiped's feed serves the thumbnail address it saw first,
  and YouTube's custom thumbnails (`hq720_custom_N.jpg`) carry a
  signature (`sqp`) that expires: such pictures answer 404. rustpiped
  (from its commit 3bbd304) adds `thumbnailFallback` to each `/x/feed`
  and `/x/feed/items` YouTube item: its signed `hqdefault`, which does
  not expire (an address Foxden built would lack rustpiped's `qhash`).
  The episode's picture is both, as the image fetcher's alternatives
  (`thumbnail|thumbnailFallback`); a picture kept before is still found
  under its first address, so none is fetched again.
