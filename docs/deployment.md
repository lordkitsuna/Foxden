# Deployment

**Never expose Foxden to the internet directly.** It speaks plain HTTP
only (HTTP/1.1 and cleartext HTTP/2), with no TLS (ADR 0006). Use it
directly on a LAN or loopback; for anything beyond that, put a reverse
proxy (nginx, Traefik, Caddy, ...) in front to handle TLS, HTTP/2 and
HTTP/3 towards clients.

Jellyfin's HTTPS settings (`EnableHttps`, `CertificatePath`, port 8920)
are kept for API compatibility but do nothing.

## Listeners

- TCP: `InternalHttpPort` from network.toml (default 8096) on all
  interfaces, or `--bind ADDR:PORT` / `FOXDEN_BIND`.
- Unix socket (optional, for a proxy on the same host): `--unix-socket`
  or `JELLYFIN_kestrel__socket=true`; path `--unix-socket-path` /
  `JELLYFIN_kestrel__socketPath` (default `$XDG_RUNTIME_DIR/jellyfin.sock`,
  else `<configdir>/jellyfin.sock`); mode `--unix-socket-permissions` /
  `JELLYFIN_kestrel__socketPermissions` (octal, e.g. `660`, so the proxy's
  group can connect). A leftover socket is replaced at start and removed
  at exit; any other file at that path stops startup.

## Server limits

- Connections: 1024 at once over every listener, 64 per client on a
  public address (an IPv4 address or an IPv6 /64; local networks and the
  Unix socket are not counted). An HTTP/1.1 WebSocket keeps its
  connection's places until it closes. An HTTP/2 connection carries 32
  requests at once.
- Request bodies: 64 KiB on routes anyone may call (signing in, Quick
  Connect, password reset, the setup wizard, OIDC, guest links), 4 MiB
  on routes taking large JSON documents (device profiles, play queues,
  configurations, item metadata), 30 MB on uploads (images, subtitles,
  lyrics), 1 MiB on every other route. Larger bodies are a 413.
- Open files: the server raises its soft `RLIMIT_NOFILE` to the hard
  limit at startup and logs both; it warns below 2048. The packaged
  unit sets `LimitNOFILE=65536`; another init system needs the same
  (`ulimit -n` for a shell).

## Transcoding (jellyfin-ffmpeg)

Media that needs transcoding runs through jellyfin-ffmpeg (docs/architecture.md section 1). The server looks for it once at startup, as Jellyfin does: the
`--ffmpeg` option (or `JELLYFIN_FFMPEG`), else the `encoding`
configuration's `EncoderAppPath` (`encoding.toml` in the configuration
folder), else `ffmpeg` on `$PATH`; the first one set is the only one
tried, and it must report version 4.4 or later. ffprobe is taken from
beside it. Without one the server still starts and remuxes, logs a
warning (kept for the dashboard), and PlaybackInfo reports sources that
need a transcode as not transcodable. `transcoding.toml` holds
`FallbackPolicy = "Ffmpeg"` (default) or `"Fail"` to refuse such jobs
even with ffmpeg installed. On Intel GPUs, `IntelVulkanVideo = true`
there turns on Mesa's Vulkan Video, which the GPU path needs (ADR 0074);
it takes a restart.

On Linux every ffmpeg the server starts with a media file runs in a
Landlock sandbox (kernel 5.13 or later, unprivileged): it may read the
system's files (`/usr`, `/lib*`, `/etc`, `/opt`, `/proc`, `/sys`, the
font caches, `/nix/store`), its own folder, the folders of the files
it takes in (the media, sidecar subtitles and audio, the server's
cached subtitles and fonts), read `/dev`, write to `/dev/null`,
`/dev/shm` and the GPU's nodes (`/dev/dri`, `/dev/kfd`,
`/dev/dma_heap`, `/dev/udmabuf`, `/dev/nvidia*`), and write only
regular files and folders in its output folder (no links, pipes or
sockets: the server sends files from there, and refuses links there
too). It opens no TCP connection unless its input is a URL, and then
(kernel 6.7 or later) only to ports 80, 443 and 53 and the ports its
input and `http_proxy` name; with kernel 7.2 or later it sends no UDP
but name lookups (port 53) and connects to no Unix socket (but
`/dev/shm`'s). A remote input gives up after 30 seconds without data.
ffmpeg parses files no one vetted: an exploit in it then cannot read
the rest of the disk, change the library or call out. ffmpeg for
background work (intro detection, loudness, pictures) also runs at
nice 19. Where a confined ffmpeg fails on an unusual system (drivers
or fonts outside those folders), `FOXDEN_SANDBOX=off` starts it
unconfined; the server logs that once.

The server never writes, moves or deletes anything in the media folders
(ADR 0070): clients get no "Delete" for media (collections and playlists
still can be deleted; delete media through the *arr manager), trickplay
sets always go to the server's trickplay folder whatever
`SaveTrickplayWithMedia` says, and folders it writes to may not overlap
a library folder. On top of that, as defence in depth, the process locks
itself at start, before anything else: it lets itself write only below
its data, configuration, cache and log folders, the transcode folder,
the Unix socket's folder, the temporary folder and `/dev`, and start
only programs from the system's folders, ffmpeg's and its own. Reading
is not restricted, so libraries need no setup. The log says "the
process is locked" when the lock holds. A folder changed in the
dashboard (the transcode folder) becomes writable at the next fresh
start: under systemd the dashboard's restart is one
(`RestartForceExitStatus=75` in the unit, docs/reverse-proxy.md).
`FOXDEN_SANDBOX=off` (or a kernel without Landlock) turns the lock off;
the media stay untouched, without the second guard.

## Client addresses behind the proxy

The server must see each client's real address (remote access rules, LAN
checks). It reads `X-Forwarded-For/Proto/Host`:
- always on the Unix socket and from a proxy on the same host over TCP
  (127.0.0.1 or ::1), the last hop only, when `KnownProxies` is empty;
- from the addresses in `KnownProxies` (network.toml) otherwise. A proxy
  on another host or in a Docker network must be listed there.

When a request carries `X-Forwarded-For` from a peer that is not trusted,
the server logs a warning once: add that proxy to `KnownProxies`.

## Reverse proxy

`docs/reverse-proxy.md`: nginx over the Unix socket (the recommended
setup), with HTTP/3, TLS, compression, the system settings around it,
and nginx over TCP.

## Database

`docs/postgresql.md`: PostgreSQL 19 on the host or in a container,
tuning, backups and restore, and upgrades.

## Renard and Denkeeper

Both connections are optional and set in the dashboard; the wiki's
"Renard and Denkeeper" page walks through them.

- **Renard** (YouTube and Twitch subscriptions, ADR 0010): Dashboard >
  Subscriptions, kept in `rustpiped.toml` (Renard's earlier name). Each
  user links their own Renard API key in their settings. Clients that
  play HLS themselves play live broadcasts, and videos Renard offers
  only as HLS, from Renard's address directly: it must be reachable
  from where people watch, not only from the server.
- **Denkeeper** (ADR 0081): Dashboard > Denkeeper, kept in
  `denkeeper.toml`, with a limited API key made in Denkeeper. Only the
  server talks to it.
