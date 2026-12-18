# 0003. *arr naming instead of an Emby.Naming port

## Context

The project plan made NFOs the source of identity but still planned a full port of
Emby.Naming (~4K lines, ~30 regexes) for the no-NFO fallback and for extras,
multi-part stacks and versions. Our libraries are laid out by Sonarr/Radarr/
Lidarr, which write one video file per item, Kodi NFOs and artwork beside
it, and names from the user's configured formats. File naming never reaches
clients; only the API shape does.

## Decision

`foxden-naming` is built around the *arr layout, not ported from Emby.Naming:
pair sidecars (NFO, artwork, subtitles) with videos as the *arr Kodi
metadata writes them; recognise extras folders; and, only when no NFO
exists, parse names with a small parser for the user's Sonarr/Radarr
formats. Multiple versions, multi-part stacks, stub files and 3D filename
tags are not recognised.

## Consequences

Phase 2 shrinks to a few hundred lines. Libraries not organised by the *arr
apps get filename titles and no numbering until an NFO exists. API output
stays Jellyfin-compatible.
