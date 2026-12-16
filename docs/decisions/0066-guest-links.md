# 0066. Guest links: a guest token behind one gate

## Context

A member with SyncPlay create permission should be able to share a link
to their group. Anyone with the link watches or listens along from a
browser under a name, without an account (P21.5, user decisions
2026-12-11). The server has no limited sign-in: a token is a device
session of a user, or an API key that acts as an administrator. Every
handler checks its own policy through the `Authorized<P>` extractor,
and the URLs the server writes (HLS playlists, subtitles) carry the
request's own token.

There were two ways to admit guests:

- Separate guest endpoints for everything a player needs: playback
  info, streams, HLS, subtitles, pictures, SyncPlay and the socket.
  Each would check the item against the queue, and each generated
  address would need a guest version. That duplicates the streaming
  surface, and every later streaming change would have to be made
  twice.
- A guest token on the existing routes, refused everywhere except a
  short list.

## Decision

The user chose the guest token behind one gate (2026-12-12).

- **Links and passes** live in `foxden_sync_play::GuestLinks`, inside
  `SyncPlayGroups`, so they change under the same lock as the groups.
  - A link has a random 128-bit code. It ends at its expiry (24 hours by
    default, at most 7 days), when its group ends, or when its creator
    or an administrator revokes it.
  - A pass (a guest's token, also 128 random bits) ends with its link,
    when its guest leaves the group or is dropped after the disconnect
    grace, or after 10 minutes if the guest never joins.
  - The guest count covers the passes held now, so a guest who leaves
    frees a place. A link lets in at most 50 at once
    (`MAX_GUESTS_PER_LINK`): `MaxGuests` 0 means 50, and more is 400,
    as a shared link could otherwise mint passes without end. Nothing is stored in the database: links last no
    longer than their group, which lives in memory.
- **Identity.** `RequestAuth` looks a token up among the passes before
  the database. A guest acts with its link creator's access, so its
  streams use the creator's limits and library access. It has its own
  device (`guest-…`, named after the guest, client
  "Jellyfin RS Web (guest)"), and `AuthorizationInfo.is_guest` is set.
  Its session has no user: it never shows as the creator, never gets
  the creator's messages, and cannot change the creator's watch history.
- **The gate** (`foxden_api::guest_gate`) is a route layer of the API
  router. For a guest token it looks up the matched route in its table
  and answers 403 to anything not listed. The table allows:
  - for the queue's items only: the item, `/Items?Ids=`, playback info,
    video and audio streams, HLS, subtitles, attachments, trickplay and
    media segments. A `mediaSourceId` must be one of the item's own
    sources, and `Ids` is read with the handler's own parser;
  - stopping encodings, only for the guest's own device;
  - pictures of queue items and of their albums, seasons and series;
  - SyncPlay: join (the handler admits only the link's group), leave,
    ready, buffering, ping, ignore-wait, and reading the own group;
  - the playback controls, only when the link lets guests control:
    pause, unpause, seek, stop, next, previous, the playlist entry,
    remove, move, repeat, shuffle. Setting or adding to the queue is
    never allowed, since a guest could otherwise reach any item the
    creator can see;
  - `GetUtcTime`, the public system info, branding, and ending its own
    transcodes.
  A test checks every row against the route tables.
- **The socket.** Guests may open one; it carries only SyncPlay and
  keep-alive messages. They cannot start the session, task or activity
  listeners.
- **Members** are named "{name} (guest)", so a guest cannot pass as a
  user.
- **Routes** (`/foxden/SyncPlay/GuestLinks`): make a link for the caller's
  group (watch-only or control, the most guests (10 by default, 0 for no
  limit), hours), list the group's links, revoke one, and, anonymously,
  read a link's group name and come in under a name.

- **The web client** (P21.5b):
  - The SyncPlay page of a browser in a group lists the group's links
    (address, watch-only or control, guests, time left) with "End
    link", and a form makes one.
  - `/web/guest/{code}` shows the group's name and asks for a name. It
    sets the guest's token, its device, the group cookie and the
    `foxden_guest` mark.
  - `/web/guest/watch` is the group's page. The SyncPlay bar opens
    videos on `/web/guest/item/{id}` (a player without "Up next" or user
    settings), and tracks play in the music bar. Leaving, a revoked or
    expired link, or the group ending lead to `/web/guest/left`, which
    forgets the cookies.
  - A guest browser asking for any other page goes back to the group's
    page. Signing in drops the guest mark. The players send no playback
    reports for guests.
  - Link addresses are built from the request's `Host` and scheme. Behind
    a proxy, they are right when the proxy passes `Host` on, as
    docs/reverse-proxy.md does.

## Consequences

- A route a guest player needs must be added to the gate's table.
  Anything missing fails closed (403).
- Behind the gate the handlers do not know about guests, except
  SyncPlay join, sessions (no user) and the socket's listeners.
- Guests see the creator's user data on queue items (played state,
  position), as the item DTOs carry it.
- Guests never act as administrators: the creator's access is copied
  without `IsAdministrator`, so a `UserId` naming someone else is
  refused (security review, 2026-12-13).
- The legacy HLS routes (`/Videos/{id}/hls/...`, `/Audio/{id}/hls/...`)
  and `/Users/{userId}/Items/{itemId}` are not open to guests: the
  legacy segments are read by file name whatever the item, and the web
  client uses neither.
- Playback reports are refused, so guests leave no trace in "now
  playing" or the creator's history.
