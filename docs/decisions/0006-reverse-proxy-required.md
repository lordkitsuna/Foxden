# 0006. A reverse proxy is required for internet access

## Context

Jellyfin can terminate TLS itself (`EnableHttps`, a PKCS#12 certificate,
port 8920). Most installs put nginx, Traefik or Caddy in front anyway, and
those already do TLS, HTTP/2 and HTTP/3 towards clients better than we
would. Owning TLS means certificates, reloads and a larger attack surface.

## Decision

- The server speaks plain HTTP only: HTTP/1.1 and cleartext HTTP/2, over
  TCP and an optional Unix socket. No TLS, no HTTP/3, no port 8920.
- Supported setups: LAN or loopback directly, and anything reachable from
  the internet only through a reverse proxy. The docs say never to expose
  the server to the internet directly.
- Unix socket first (user decision, 2026-12-05): the recommended setup is
  nginx in front, talking to the server over its Unix socket; the docs and
  examples lead with it. A proxy over HTTP/1.1 on TCP stays supported but
  is the fallback. TLS is always the proxy's job.
- Jellyfin's HTTPS settings stay in the API and round-trip unchanged, but
  do nothing; startup warns when `EnableHttps` is set.
- Forwarded headers (`X-Forwarded-For/Proto/Host`) are trusted from
  `KnownProxies` as in Jellyfin, and always from the Unix socket. With
  `KnownProxies` empty they are also trusted (last hop) from a loopback
  TCP peer, since a same-host proxy is the expected setup (M1 review).

Supersedes the HTTP/3 and TLS parts of ADR 0005.

## Consequences

No certificate handling or QUIC stack to build or secure. Users without a
proxy get no HTTPS; the docs show nginx and Traefik setups.
