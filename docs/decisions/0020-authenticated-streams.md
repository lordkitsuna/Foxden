# 0020. Stream routes require a token

## Context

Jellyfin 10.11 serves `/Videos/{itemId}/stream[.{container}]` and
`/Audio/{itemId}/stream[.{container}]` without `[Authorize]`, and looks
the item up without a user. Item ids are an MD5 of the item's type and
path, so a guessed path gives a working URL to the file for anyone who
can reach the server. The URLs the server and the official clients build
(`TranscodingUrl`, the web client's direct-play URLs, cast receivers)
carry `ApiKey` or `api_key`.

## Decision

The four stream routes (GET and HEAD) take the default policy: a valid
token from any of the usual places (authorization headers, `ApiKey` or
`api_key` in the query). The item must be one the token's user may see;
an API key sees every item. The user was asked on 2026-12-06 and this
was the recommended default; the user confirmed it the same day. It
can be reverted by giving these routes an anonymous policy.

## Consequences

A client that builds a stream URL with no token gets a 401; none of the
official clients do. Users restricted to some libraries can no longer
stream items outside them by id. Later progressive routes that work the
same way (`/Audio/{itemId}/universal`, Phase 12's transcodes) follow
this decision.

## Notes

- P11.4d: the legacy `HlsSegmentController` segment routes
  (`/Audio/{itemId}/hls/{segmentId}/stream.mp3|aac`,
  `/Videos/{itemId}/hls/{playlistId}/{segmentId}.{segmentContainer}`),
  anonymous in Jellyfin, take the default policy too. They serve
  transcode-folder files, which remuxes never write.
- P11.5c1: the subtitle stream routes
  (`/Videos/{routeItemId}/{routeMediaSourceId}/Subtitles/{routeIndex}/[{routeStartPositionTicks}/]Stream.{routeFormat}`)
  stay anonymous as in Jellyfin, unlike the media streams: subtitle URLs
  are handed to players that may not pass a token along (external
  players, cast receivers building their own), a missing subtitle fails
  quietly where a missing video is obvious, and the text exposes far
  less than the media file. With a token, the item must be one its user
  may see (as for the anonymous image routes). `subtitles.m3u8` is
  `[Authorize]` in Jellyfin and stays so.
