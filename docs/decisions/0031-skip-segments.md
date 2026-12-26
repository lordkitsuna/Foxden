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
  (`foxden_core::chapter_segments`): openings and recaps in the first half of
  the run time, endings, credits and previews in the second half; each
  runs to the next chapter; neighbouring chapters of one kind join. A
  chapter starting where another starts gives none (ordered-chapter
  Matroska files list the opening and ending kept in other files at
  0:00 beside the main part, 2026-12-13), nor does an opening or recap
  longer than a quarter of the run time. The
  provider is named "Chapter Names"; a library can disable it through
  `DisabledMediaSegmentProviders` (Jellyfin's MD5 provider id).
- P15.2: audio detection per season, a second extension switch
  `AudioSegments` (on). Each episode's first and last quarter (at most
  10 minutes each) is fingerprinted with ffmpeg's chromaprint muxer (raw
  32-bit points, one per 0.1238 s; jellyfin-ffmpeg and distribution
  builds have it), as Jellyfin's Intro Skipper plugin does. Every pair of
  episodes in a season is compared: candidate alignments come from
  identical points, and along each the points within 6 differing bits
  count as matching, gaps up to 3.5 s bridged. Only points where most of
  their 9 neighbours match too start or continue a run (stray matches in
  unrelated audio would otherwise stretch it), and a run's end moves on
  by 12 points (1.5 s), as a point also covers the next 15 frames and
  stops matching that much early. The longest run between
  15 s and 150 s (intro) or 300 s (credits) is the episode's segment,
  taking the best partner. Boundaries move to the nearest keyframe within
  1.5 s, so a skip lands on a clean cut. Results go to `media_segments`
  under the provider "Audio Fingerprint", rewritten only when they
  change; `segment_analysis` records which episode files were analysed,
  so only seasons with new or changed episodes are compared again.
  Each episode's fingerprints are kept in `episode_fingerprints`
  (migration 0049, audit 2026-12-25) with the `date_modified` and run
  time they were taken at, so such a season decodes only its new or
  changed episodes: a weekly episode costs one decode, not the whole
  season's. A row goes with its item, and a trigger drops it when the
  episode's `date_modified` or path changes; a row taken from a file that
  changed meanwhile is not stored. An episode whose audio cannot be read
  stores nothing and is tried again the next time its season is
  compared. The points are stored as they are (32-bit little-endian
  `bytea`: about 23 KB for a 24-minute episode, at most 39 KB with two
  10-minute parts); backups carry them.
  Jellyfin's own "Media Segment Scan" task (`TaskExtractMediaSegments`,
  Library, every 12 hours, which there runs segment plugins) runs it,
  and it is also queued after every full scan. `GET /MediaSegments`
  returns both providers' segments; a type found from chapter names
  replaces the audio segments of that type.
- The web client (P15.9) offers the skip and, per user and segment type,
  skips automatically.

## Consequences

Clients that already support media segments (jellyfin-web 10.10+, the
Android TV app) show skip buttons for chaptered releases without any
plugin. Misnamed chapters produce a wrong segment, limited to the half
of the episode where that kind belongs.
- P15.9e: our web client acts on the segments (ADR 0034 notes): a skip
  button or automatic skipping per type, and "Up next" from the outro.
