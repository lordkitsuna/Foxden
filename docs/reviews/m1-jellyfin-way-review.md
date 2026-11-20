# M1 review: where we copy Jellyfin, and whether we must

Milestone M1 (Phase 4 complete), 2026-11-19. Scope: everything built in
Phases 0–4 (wire model, naming, schema, HTTP shell, auth, startup, users,
sessions, devices, API keys, QuickConnect), as recorded in
`docs/wire-format.md` and the code.

## The rule applied

Copy Jellyfin only where a client can observe it: the spec's paths, query
names, JSON shapes and names, enum strings, status codes and error bodies,
and behaviour a client relies on (what a login returns, which users a login
screen lists, how tokens behave). Everything behind that line — storage,
hashing, defaults that only affect security, internal bookkeeping — is ours
to do better, as long as the wire stays the same.

## Already done our way (no change needed)

- Own PostgreSQL schema (typed permission columns, side tables, closure
  table) instead of Jellyfin's wide tables; TOML configuration instead of
  XML.
- Plain HTTP behind a required reverse proxy (ADR 0006); Unix socket.
- Restart re-execs the binary instead of an in-process host restart.
- Jellyfin bugs not copied: stale user entity writes after login,
  non-persisted lockout, tokens revoked before a refused user delete,
  out-of-range schedule hours, null preference lists, the HTTPS stack.
- Oversized device and API key values are cut to the column limits
  instead of failing.
- We never log tokens (Jellyfin logs them on logout).

## Kept on purpose (observable by clients)

Auth header parsing quirks, ProblemDetails and "Error processing request."
bodies, GUID/date formats, item IDs (MD5 of type + path, also needed by the
Phase 18 importer), username rules and name order, session IDs (stable
MD5 of client + device), `UserDto`/`SessionInfoDto`/`DeviceInfoDto`
contents including Jellyfin's odd ones (default `Capabilities` in device
info, sparse API key info), `LocalAddress` selection, 32-hex tokens,
QuickConnect code and secret formats, Jellyfin's policy matrix.

## Proposed changes

Ordered by impact. None changes the wire contract unless marked.

### A. Forwarded headers behind a TCP proxy (security, high)

With empty `KnownProxies`, `X-Forwarded-For` is ignored on TCP (Jellyfin's
rule). A proxy on the same host over TCP (Traefik, Caddy, nginx without the
socket) then makes every internet client look like 127.0.0.1, which counts
as LAN: remote-access restrictions stop applying, LAN-only policies open
up, and `/Users/Public` shows LAN results. Our docs require a proxy, so this
misconfiguration is the expected case, not an edge case.

Proposal: with empty `KnownProxies`, trust forwarded headers from loopback
peers (the proxy is the only loopback client in a supported setup), and log
a loud warning once when a request carries `X-Forwarded-For` from a peer we
don't trust (catches Docker-network proxies). Document both.

### B. `POST /System/Restart` open to anonymous LAN clients (security, high)

Jellyfin's `LocalAccessOrRequiresElevation` lets anyone on the LAN restart
the server without signing in. Only the admin dashboard calls it, signed in
as an administrator. Proposal: `RequiresElevation`. (Only changes who may
call it; with A unfixed this is reachable from the internet.)

### C. Login brute force and lockout abuse (security, high)

No rate limit on logins. Jellyfin's lockout permanently disables a user
after N failures. The dashboard's default value 0 is stored as 3 for
everyone (its help text promises 5 for administrators; the 10.11 server
ignores that), so most users get locked after three bad guesses by anyone —
administrators included, and a locked-out only administrator needs a
database edit to recover. Options:
1. Per-client-address backoff on failed logins (delay grows per failure,
   resets on success) — no wire change.
2. Never auto-disable an administrator; log and back off instead (policy
   `IsDisabled` stays as Jellyfin shows it for everyone else).
Recommendation: both.

### D. Device tokens stored in plain text (security, medium)

No endpoint ever returns a device's token after login (Jellyfin's
`DeviceInfoDto.AccessToken` is never set), so we can store a SHA-256 of
each device token and look it up by hash; a database leak then exposes no
usable sessions. API keys must stay readable (`GET /Auth/Keys` lists them).

### E. Password hashing algorithm (security, medium)

Plan P4.5 said "PBKDF2 format compatible with Jellyfin". Clients never see
hashes; only the Phase 18 importer needs to *read* Jellyfin's PBKDF2
hashes. Proposal: new and changed passwords use Argon2id in the same
`$id$params$salt$hash` string; PBKDF2 (SHA-512 and legacy SHA-1) still
verifies and is rehashed to Argon2id on the next login, as rehashing works
today. Also drops the copied "salt without zero bytes" detail. (Adds the
`argon2` crate, MIT/Apache-2.0.)

### F. An administrator changing their own password (security, medium)

Jellyfin skips the current-password check when an administrator calls
`POST /Users/Password` without `userId`, even for their own account; a
stolen admin session can then change the admin's password silently.
Proposal: always require the current password when the target is the
caller. jellyfin-web's password form always names the user and sends the
current password when one is set, so it already passes the check.

### G. QuickConnect authorizes for disabled users (low–medium)

`AuthenticateDirect` skips the disabled check, so an administrator can
QuickConnect-authorize a disabled user (the token then fails anyway).
Proposal: refuse with Jellyfin's disabled-account 403 at authorize time.

### H. Login timing reveals which user names exist (low)

An unknown user name fails at once; a known one costs a full hash check.
Proposal: verify against a fixed dummy hash for unknown users.

### I. Search terms with `% _ [ ] ^` become raw `LIKE` patterns (low; revisits P3.6)

We copied Jellyfin's quirk (its SQLite query does not escape them), so
searching "100%" or "a_b" matches more than typed. Clients don't depend on
it. Proposal: always escape.

### J. Crash-style 500s (low, wire-visible, optional)

Places where Jellyfin's 500 comes from a null dereference or an
`InvalidOperationException` rather than a design: deleting the last user,
authorizing a QuickConnect code twice, adding an unknown user to a session,
`POST /Users` without `Configuration`. None is in the spec's documented
responses. Proposal: 400 (409 for the double authorize). Clients show these
as generic errors either way.

## Considered and left as is

- Sessions and QuickConnect requests live in memory (Jellyfin too):
  clients re-create sessions on their next capabilities report; persisting
  adds writes for little gain.
- The first user is named after the server's OS account ("root" in a
  container); the wizard shows it for editing. Harmless.
- `GET /Startup/User` creates the first user as a side effect (Jellyfin's
  wizard depends on it).
- Device activity is written at most every 3 minutes, user activity every
  60 seconds: fine as Jellyfin has them.

## Outcome (2026-11-19)

The user approved A–H and J; I stays as it is. Done in P4.7a–d:
A and B (P4.7a), C, F, G, H (P4.7b), D and E (P4.7c), J (P4.7d: last
user 400, QuickConnect double authorize 409, unknown session user 404,
`POST /Users` without `Configuration` 400 before the rename).
