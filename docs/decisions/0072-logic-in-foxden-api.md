# 0072. What logic may live in foxden-api

## Context

Section 1 of `docs/architecture.md` said route handlers stay thin and
that `foxden-api` holds no business logic. By the end of 2026 the crate
held 63,000 lines, more than `foxden-library`, `foxden-db`, `foxden-auth`
and `foxden-providers` together. About 120 of its files never touch
axum; 50 of those (10,000 lines) take the whole `AppState`. The rule
was not followed, and following it to the letter would mean untangling
every piece from `AppState` (most publish server events through it),
which buys no behaviour and a lot of churn.

What the rule protects is still worth having. A function given
`&AppState` can reach the database, configuration, sessions, events and
ffmpeg alike: nothing shows what it depends on, and nothing stops it
from coming to depend on more. A service in its own crate names its
inputs, and the layer check (`cargo xtask check-layers`) holds them.
Reuse is no reason here: the web client calls the API through its
router in the same process, and the server's tasks already call into
`foxden-api`, so there is no second caller to serve. The user decided
on 2026-12-19 to state the rule as it can be kept.

## Decision

- Route handlers stay thin: extract, call, serialize.
- Logic that needs only the database, the configuration or an outside
  service lives in a service crate (L3: `foxden-library`, `foxden-media`,
  `foxden-providers`, `foxden-auth`) and takes what it uses as
  arguments, not `AppState`.
- Code that coordinates several parts of the running server through
  `AppState` (sessions with events, a job with its sockets, a task that
  touches the library, the caches and the clients) may stay in
  `foxden-api`, in the folder of its area.
- Existing code moves when it is next worked on, not in one sweep. The
  first to move are those with clean edges: the rustpiped sync (a
  client of an outside service), next-up (queries over the library) and
  the scheduled tasks' triggers (timing without HTTP).

## Consequences

The rule describes the code again, and a reviewer can tell which side
of it a change falls on. `foxden-api` stays the largest crate for a
while; it shrinks as pieces with clean edges move out. Coordination
code keeps its `&AppState` parameters, so its dependencies stay
implicit; that is accepted where several server parts meet.
