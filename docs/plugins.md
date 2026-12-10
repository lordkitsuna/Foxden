# Plugins

Plugins here are separate programs, in any language (ADR 0061). They
follow what happens on the server through its event feed and act through
the public API, like any client. Jellyfin's .NET plugins cannot run.

A plugin needs an API key: an administrator creates one on the
dashboard's API keys page (or `POST /Auth/Keys?app=<name>`). Send it
like any client does: an `Authorization: MediaBrowser Token="<key>"`
header, or `?api_key=<key>` where headers are awkward (WebSockets).

## The event feed

`GET /rs/Events` is a WebSocket for administrators (an API key or an
administrator's token). Query parameters, all optional:

| Parameter | Meaning |
|---|---|
| `Types` | Comma-separated event types to receive (any case); all when absent. An unknown type is a 400. |
| `Instance`, `After` | Resume: the events of run `Instance` after number `After`. |

The server sends JSON text messages and ignores what the plugin sends.
It pings the feed every 30 seconds, drops a plugin that stops reading
(a send stalled for 30 seconds), and closes the feed when it stops.
Access is checked when the feed opens: deleting a key does not close
feeds already open with it.

1. `{"Type": "Hello", "Data": {"Instance": "<id>", "LastSequence": n, "Missed": false}}`:
   the server run's id (it changes when the server restarts), the
   number of the last event before the live ones, and whether events
   after `After` were lost (no longer kept, or `Instance` names another
   run).
2. When resuming, the kept events after `After`, oldest first.
3. Each event as it happens:
   `{"Sequence": n, "Date": "<UTC time>", "Type": "<type>", "Data": {...}}`.
   Numbers rise by one within a run (filtered types leave gaps).
4. `{"Type": "Missed", "Data": {"Count": n}}` when the plugin read too
   slowly and `n` events were dropped (counting every type, also those
   `Types` leaves out).

The server keeps the last 1024 events. A plugin that reconnects passes
the `Instance` it saw and, as `After`, the larger of the last event's
`Sequence` and `Hello`'s `LastSequence` (with a narrow `Types`, the last
event seen can be far behind); when `Hello` says `Missed`, it
should read whatever it tracks from the API again. A large scan or
marking a whole series played can pass 1024 events.

### Event types

The names follow Jellyfin's Webhook plugin, so plugins written for it
map over. Ids are GUIDs without dashes, as in Jellyfin's API; the data is
kept small, and a plugin asks the API for more.

| Type | Data |
|---|---|
| `ItemAdded`, `ItemUpdated`, `ItemDeleted` | `Id`, `Name`, `Type` (`BaseItemKind`), `ParentId`. One event per item; scans, refreshes and edits. |
| `PlaybackStart`, `PlaybackProgress`, `PlaybackStop` | `SessionId`, `UserId`, `UserName`, `DeviceId`, `DeviceName`, `Client`, `ItemId`, `ItemName`, `PlaySessionId`, `PositionTicks`, `IsPaused`. Progress comes from client reports only. |
| `UserDataSaved` | `UserId`, `ItemId`, `SaveReason` (`PlaybackStart`, `PlaybackProgress`, `PlaybackFinished`, `TogglePlayed`, `UpdateUserRating`, `UpdateUserData`). |
| `UserCreated`, `UserUpdated`, `UserDeleted`, `UserPasswordChanged`, `UserLockedOut` | `UserId`, `UserName`. `UserUpdated` covers a rename, the user's configuration and policy. |
| `AuthenticationSuccess`, `AuthenticationFailure` | `UserId` (none on failure), `UserName` (the name tried), `DeviceName`, `Client`, `RemoteEndPoint`. |
| `SessionStart`, `SessionEnd` | `SessionId`, `UserId`, `UserName`, `DeviceId`, `DeviceName`, `Client`, `RemoteEndPoint`. |
| `TaskCompleted` | The task's result as `/ScheduledTasks` reports it (`TaskResult`: `Key`, `Name`, `Status`, `StartTimeUtc`, `EndTimeUtc`, `ErrorMessage`, ...). |

No event carries a token, password or API key.
