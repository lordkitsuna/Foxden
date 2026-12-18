# 0060. No remote metadata providers

## Context

ADR 0001 and docs/architecture.md section 1 made local sidecars the source of truth
but left remote providers (TMDB, MusicBrainz, OMDb, the Identify flow)
as an optional, off-by-default Phase 19 item. That misrecorded the
project's decision: matching files against remote databases is the
part upstream Jellyfin still struggles with, and the *arr managers
(Sonarr, Radarr, Lidarr) already do it well.

## Decision

Metadata comes only from what sits beside or inside the media: the
*arr managers' NFO files, local artwork and embedded tags. The server
has no remote metadata providers, matches nothing and offers no
Identify flow, neither by default nor as an option. This replaces the
"optional remote providers" clause of ADR 0001.

## Consequences

No API keys, rate limits or mismatches to handle. The lookup, remote
search and remote image endpoints stay, answering empty for wire
compatibility. An item without an NFO keeps what its file name and tags
give it; fixing it is the manager's job or a metadata editor override.
Plugins (Phase 19) must not bring remote providers back.
