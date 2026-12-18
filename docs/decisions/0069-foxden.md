# 0069. The name Foxden

## Context

The project started as "jellyfin-rs", a working name that says what it
rewrites but not what it is. The user decided on 2026-12-15 to call it
Foxden. Their own rewrite of Sonarr is called Denkeeper, in the same
theme. Nobody uses the project yet, so its own names can change
without migrations or fallbacks.

## Decision

- Everything that belongs to this project is named Foxden: the
  program (`foxden`, `foxden import`), its data folder
  (`$XDG_DATA_HOME/foxden`), its environment variables (`FOXDEN_*`),
  the crates (`foxden-*`), the web client ("Foxden Web") and its
  cookies and browser storage, user agents, our scheduled task keys
  (`Foxden.*`) and our own routes (`/foxden/`, formerly `/rs/`).
- What clients and Jellyfin's own data depend on keeps Jellyfin's
  name, because wire compatibility comes first (docs/architecture.md section 1): the product
  name "Jellyfin Server", `JellyfinVersion`, the `Jellyfin.*` provider,
  service and plugin ids, the `MediaBrowser`/`X-Emby` headers, the
  `/web/` path, the discovery messages, the `JELLYFIN_*` environment
  variables Jellyfin itself reads, and jellyfin-ffmpeg. The importer
  and the docs still name Jellyfin where they mean Jellyfin.
- Types named after Jellyfin's wire formats (`JfGuid`, `JfDateTime`)
  keep their names: they describe Jellyfin's formats, not this
  project.
- The default theme is "Ember" (fox orange and amber on warm
  near-black); `docs/branding.md` lists the colours and the assets to
  design.
- No compatibility with the old names: a data folder, cookie or stored
  key under the old name is not looked for.

## Consequences

Browsers signed in before the rename sign in again; a data folder made
under the old default must be moved or named with `--datadir`.
Commit messages keep the old names as written; earlier ADRs say
jellyfin-rs where they record how things were decided, but name the
crates by their new names.
