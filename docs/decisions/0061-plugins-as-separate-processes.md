# 0061. Plugins as separate processes

## Context

Jellyfin plugins are .NET assemblies loaded into the server with full
access to its internals; none of them can run here. Rust offers no
stable ABI for loading native plugins, and a sandboxed runtime (WASM
components) costs a large dependency and a versioned hook interface.
Most popular plugins are either integrations (webhooks, sync,
notifications, reporting), already built in (skip segments, trickplay)
or ruled out (remote metadata, ADR 0060; Live TV, ADR 0030; versions,
ADR 0017). The main remaining one, LDAP/OIDC/SSO sign-in, is core.

## Decision

Plugins are separate processes in any language: they follow server
events (a complete event feed, optionally signed webhooks) and act
through the public API with an API key. A plugin declares a settings
schema; our dashboard renders its settings page. No in-process plugins:
no native libraries, no WASM runtime. `/Plugins` and `/Packages` stay
wire compatible, listing the registered plugins in Jellyfin's shape.
LDAP, OIDC and SSO sign-in are built-in features, not plugins.

## Consequences

Plugins cannot crash the server or break on its upgrades, and need no
rebuild. They cannot change server behaviour (scans, auth, playback)
from inside; such needs become core features or API additions.
