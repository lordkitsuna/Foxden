# 0031. Skip segments from chapter names and from audio

## Context

The user wants Crunchyroll-style intro and credits skipping: the player
offers "Skip intro" or skips by itself. Jellyfin 10.10 added media
segments (`GET /MediaSegments/{itemId}`: Intro, Outro, Recap, Preview,
Commercial) but ships no provider: segments come from plugins (Intro
Skipper analyses audio). Many anime releases already name their chapters
"Opening", "ED", "Preview"; Jellyfin issue #16663 asks to use them.
Openings and endings repeat across a season, so their audio can be
found by comparing episodes.

## Decision

An extension under ADR 0005, `ChapterSegments`, on by default (wire
shape unchanged: Jellyfin with a segment plugin answers the same way).
- P15.1: segments are read from chapter names on each request
  (`jf_core::chapter_segments`): openings and recaps in the first half of
  the run time, endings, credits and previews in the second half; each
  runs to the next chapter; neighbouring chapters of one kind join. The
  provider is named "Chapter Names"; a library can disable it through
  `DisabledMediaSegmentProviders` (Jellyfin's MD5 provider id).
- P15.2: audio detection per season, stored in `media_segments`, with
  boundaries snapped to keyframes; chapter segments win where both exist.
  It gets its own ADR section when built.
- The web client (P15.9) offers the skip and, per user and segment type,
  skips automatically.

## Consequences

Clients that already support media segments (jellyfin-web 10.10+, the
Android TV app) show skip buttons for chaptered releases without any
plugin. Misnamed chapters produce a wrong segment, limited to the half
of the episode where that kind belongs.
