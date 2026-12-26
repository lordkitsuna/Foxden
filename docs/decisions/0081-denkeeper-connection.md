# 0081. An optional connection to Denkeeper

## Context

The "Up next" card stops autoplay when the episode numbers skip
(P23.8o). Numbers alone cannot tell a real gap from a numbering quirk:
an episode not aired yet, one the user chose not to get, a file the
scan has not reached. Denkeeper, the sister *arr manager, knows each
episode's air date, whether it is wanted and whether it has a file.
ADR 0060 keeps remote metadata out; the owner decided on 2026-12-25 to
ask the manager about missing episodes.

## Decision

An administrator may name a Denkeeper instance and a limited API key.
Foxden then asks it, read-only, about the episodes a gap skips: missing,
not wanted, not scanned yet, not aired, or unknown to it. Only the first
three stop autoplay; the warning names which it is. An administrator
can ask Denkeeper to search for a missing episode. Answers are cached
briefly, failures too.

The player asks, at playback start; pages never wait for Denkeeper.
Its key goes only to the server it was saved for: redirects are not
followed, and a new scheme, host or port needs the key typed again.

Metadata of items in the library still comes only from the files
(ADR 0060). Without a connection, or when Denkeeper cannot be reached,
the number check stays as it was.

## Consequences

Fewer false stops, and a way to fetch what is missing without leaving
the player. One more outside service to configure and secure; its key
is stored on the server and never answered.
