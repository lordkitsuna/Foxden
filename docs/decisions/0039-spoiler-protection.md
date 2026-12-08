# 0039. Spoiler protection

## Context

PLAN P15.12f asks for a per-user spoiler protection: unwatched
episodes' pictures blurred and their descriptions hidden. jellyfin-web
10.11.11 has nothing like it, so this is ours.

## Decision

- One setting per user, kept with jellyfin-web's own settings in the
  `usersettings` display preferences (client `emby`) under
  `rsspoilerprotection` ("true"/"false"; the `rs` prefix of ADR 0005),
  so it follows the user to every browser. Off by default. It is set on
  the Display settings page, a plain form.
- An episode is protected while it is neither played nor started (no
  resume position): a started one has been partly seen already.
  Series, seasons, movies and everything else are left alone.
- A protected episode's own pictures (its still, thumb or backdrop) are
  asked blurred from the server (the image API's `blur`, which Jellyfin
  clients already know): what reaches the browser is already blurred,
  and the blurred copies are cached like any other size. Pictures
  borrowed from its series or season are not spoilers and stay sharp.
  This covers cards, the episode list, the episode's page and the
  player's "Up next" card.
- Its description is folded away behind "Show description" (a plain
  `<details>`, no script), in the season's episode list and on the
  episode's page: hidden, one click from being read.
- Pages learn the setting with the rest of the shell's data (one more
  in-process request per page) and render protected episodes that way
  on the server; nothing depends on script.

## Consequences

Turning it on changes only how pages are drawn, never the library or
other clients. Titles stay visible (they rarely spoil and are needed to
find an episode).
