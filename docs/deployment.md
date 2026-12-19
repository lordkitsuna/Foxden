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
`/dev/dma_heap`, `/dev/udmabuf`, `/dev/nvidia*`), and write only its
output folder; it opens no TCP connection unless its input is a URL,
and (kernel 7.2 or later) sends no UDP and connects to no Unix socket
outside its folders.
ffmpeg parses files no one vetted: an exploit in it then cannot read
the rest of the disk, change the library or call out. ffmpeg for
background work (intro detection, loudness, pictures) also runs at
nice 19. Where a confined ffmpeg fails on an unusual system (drivers
or fonts outside those folders), `FOXDEN_SANDBOX=off` starts it
unconfined; the server logs that once.

The server itself runs read-only outside its own folders (ADR 0070): at
start, before anything else, it lets itself write only below its data,
configuration, cache and log folders, the transcode folder, the Unix
socket's folder, the temporary folder and `/dev`, and start only
programs from the system's folders, ffmpeg's and its own. Reading is
not restricted, so libraries need no setup. The log says "media are
read-only" when the lock holds. Clients get no "Delete" for media
(collections and playlists still can be deleted); delete through the
*arr manager. A folder changed in the dashboard (the transcode folder)
becomes writable at the next fresh start: under systemd the dashboard's
restart is one (`RestartForceExitStatus=75` in the unit,
docs/reverse-proxy.md). `FOXDEN_SANDBOX=off` also turns this off.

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
