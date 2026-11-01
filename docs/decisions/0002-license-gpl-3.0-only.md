# 0002. License: GPL-3.0-only

## Context

ADR 0001 chose GPL-2.0-only. `cargo deny` then rejected `sync_wrapper`
(Apache-2.0 only), a dependency of axum and tower, because Apache-2.0 cannot
be combined with GPL-2.0-only code. Jellyfin's own licensing is mixed: the
server repository ships the GPLv2 text, its NuGet packages declare
`GPL-3.0-only`, and jellyfin-web declares `GPL-2.0-or-later`.

## Decision

The project is GPL-3.0-only, matching the server's declared package licence
and compatible with jellyfin-web's "or later" grant. `deny.toml` allows
GPL-3.0-compatible licences, including Apache-2.0 and BSL-1.0, and rejects
GPL-2.0-only and non-free licences. A `LICENSE` file holds the GPLv3 text.

## Consequences

axum, tower and the rest of the Apache-2.0 ecosystem are usable; `truehd`
becomes a TrueHD decoder candidate. Crates licensed GPL-2.0-only can never be
dependencies. This is a reading of the upstream licence files, not legal
advice.
