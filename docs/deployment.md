# Deployment

**Never expose jellyfin-rs to the internet directly.** It speaks plain HTTP
only (HTTP/1.1 and cleartext HTTP/2), with no TLS (ADR 0006). Use it
directly on a LAN or loopback; for anything beyond that, put a reverse
proxy (nginx, Traefik, Caddy, ...) in front to handle TLS, HTTP/2 and
HTTP/3 towards clients.

Jellyfin's HTTPS settings (`EnableHttps`, `CertificatePath`, port 8920)
are kept for API compatibility but do nothing.

## Listeners

- TCP: `InternalHttpPort` from network.toml (default 8096) on all
  interfaces, or `--bind ADDR:PORT` / `JF_BIND`.
- Unix socket (optional, for a proxy on the same host): `--unix-socket`
  or `JELLYFIN_kestrel__socket=true`; path `--unix-socket-path` /
  `JELLYFIN_kestrel__socketPath` (default `$XDG_RUNTIME_DIR/jellyfin.sock`,
  else `<configdir>/jellyfin.sock`); mode `--unix-socket-permissions` /
  `JELLYFIN_kestrel__socketPermissions` (octal, e.g. `660`, so the proxy's
  group can connect). A leftover socket is replaced at start and removed
  at exit; any other file at that path stops startup.

## Transcoding (jellyfin-ffmpeg)

Media that needs transcoding runs through jellyfin-ffmpeg (PLAN section
1). The server looks for it once at startup, as Jellyfin does: the
`--ffmpeg` option (or `JELLYFIN_FFMPEG`), else the `encoding`
configuration's `EncoderAppPath` (`encoding.toml` in the configuration
folder), else `ffmpeg` on `$PATH`; the first one set is the only one
tried, and it must report version 4.4 or later. ffprobe is taken from
beside it. Without one the server still starts and remuxes, logs a
warning (kept for the dashboard), and PlaybackInfo reports sources that
need a transcode as not transcodable. `transcoding.toml` holds
`FallbackPolicy = "Ffmpeg"` (default) or `"Fail"` to refuse such jobs
even with ffmpeg installed.

## Client addresses behind the proxy

The server must see each client's real address (remote access rules, LAN
checks). It reads `X-Forwarded-For/Proto/Host`:
- always on the Unix socket and from a proxy on the same host over TCP
  (127.0.0.1 or ::1), the last hop only, when `KnownProxies` is empty;
- from the addresses in `KnownProxies` (network.toml) otherwise. A proxy
  on another host or in a Docker network must be listed there.

When a request carries `X-Forwarded-For` from a peer that is not trusted,
the server logs a warning once: add that proxy to `KnownProxies`.

## nginx (minimal)

```nginx
# WebSockets get "upgrade"; everything else an empty Connection header,
# which keeps upstream connections alive.
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      '';
}
upstream jellyfin {
    server unix:/run/jellyfin/jellyfin.sock;
    keepalive 32;
}
server {
    listen 443 ssl;
    http2 on;
    # ssl_certificate ...;
    location / {
        proxy_pass http://jellyfin;
        proxy_http_version 1.1;
        proxy_set_header Connection $connection_upgrade;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header X-Forwarded-Host $http_host;
        proxy_buffering off;
    }
}
```

A full guide (Traefik, HTTP/3 at the proxy, tuning) is Phase 20.1.
