# 0030. No Live TV, no plugin channels

## Context

Live TV and DVR (41 operations: tuners, guide providers, channels,
programs, timers, recordings) is one of Jellyfin's largest features and
was planned for after the first release. The user finds it complicated
and rarely used, and asked to drop it as long as clients keep working.
Plugin channels (5 operations) only exist through .NET plugins, which
cannot run here.

## Decision

Both are out of scope. Every Live TV and Channels operation stays and
answers as a Jellyfin server with only its built-in Live TV service, no
tuner types, no guide providers and no channel plugins answers: Live TV
info names the built-in service with no enabled users, every list is
empty, single items are not found, and adding tuners, guide providers or
timers is refused with the error Jellyfin gives when the type or the
program is missing. Clients already handle that state (no Live TV view,
the menu entry hidden). The details, and the few places where we answer
404 where Jellyfin would crash or reach the internet, are in
docs/wire-format.md ("Live TV and channels").

## Consequences

No watching or recording broadcast TV through this server. The `livetv`
configuration is still stored (and imported), and deleting a tuner or a
guide provider still removes it from there. Our web client has no Live TV
pages. Reversing this later means implementing the feature, not changing
the API.
