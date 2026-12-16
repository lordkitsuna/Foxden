# 0005. API extensions without breaking Jellyfin clients

## Context

We want features Jellyfin lacks (HTTP/2 and HTTP/3, DASH, better caching,
a sync endpoint) while every existing client keeps working unchanged.

## Decision

- Transport and protocol upgrades are negotiated, never assumed: ALPN for
  HTTP/2, `Alt-Svc` for HTTP/3, `Accept-Encoding` for Brotli/zstd,
  conditional requests for ETags. A client that asks for nothing gets
  exactly Jellyfin's behaviour.
- New endpoints live only under `/foxden/`, described by their own OpenAPI
  file (`docs/foxden-openapi.json`), outside `api-coverage`.
- Existing routes, DTOs, enums, status codes and playlist formats never
  change shape. Additive response headers are allowed when HTTP says
  clients must ignore unknown ones.
- Every extension is switchable in configuration and covered by a test
  that a plain Jellyfin request sees no difference.

## Consequences

Clients that know about us opt in through `/foxden/` or negotiation; legacy
clients are unaffected. Two API documents to maintain. HTTP/3 needs TLS
in the server itself, so it only applies when we terminate TLS.
