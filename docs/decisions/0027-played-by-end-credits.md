# 0027. A stop in the end credits counts as played

## Context

Jellyfin marks a video played only past `MaxResumePct` (90%). Anime
episodes end with a 90-second ending song and often a preview, so
stopping at the ending leaves them "in progress" and Next Up stuck on
them. The user asked for this to be fixed. Jellyfin 10.10 media segments
(`Outro`) would mark the credits, but we do not detect segments yet.

## Decision

A stop report at or past the start of an ending chapter (named like
"ED", "Ending", "Closing", "Outro" or "Credits"; the exact rule lives
with the code) that starts after the middle of the run time is a full
play, as past `MaxResumePct`. Videos only; progress reports keep
Jellyfin's rule. An extension under ADR 0005, on by default
(`PlayedByEndCredits`); wire shapes are unchanged, only the stored
played state differs. Outro segments join the rule once segments exist.

## Consequences

Files without chapter names (most web releases) behave as in Jellyfin.
A misnamed chapter can end an episode early; the middle-of-run-time
limit keeps that to the second half.
