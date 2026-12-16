# Plugins

Plugins here are separate programs, in any language (ADR 0061). They
follow what happens on the server through its event feed and act through
the public API, like any client. Jellyfin's .NET plugins cannot run.

A plugin needs an API key: an administrator creates one on the
dashboard's API keys page (or `POST /Auth/Keys?app=<name>`). Send it
like any client does: an `Authorization: MediaBrowser Token="<key>"`
header, or `?api_key=<key>` where headers are awkward (WebSockets).

## Writing a plugin

A plugin's life, in order:

1. Register at each start (`POST /foxden/Plugins`, below): its fixed id,
   name, version and settings schema. The server keeps its
   configuration and state across registrations.
2. Open the event feed (`/foxden/Events`), then read its configuration
   (`GET /Plugins/{id}/Configuration`) and whether it is enabled
   (`GET /foxden/Plugins/{id}`, `Enabled`): in that order, no change can
   slip between the two.
3. Handle events. Its own `PluginConfigurationChanged` says to read the
   configuration again; its own `PluginEnabled` and `PluginDisabled`
   resume and pause it; a `Missed` notice means reading both again.
4. When the feed drops, connect again (waiting longer each time) with
   `Instance` and `After` to resume; read what it tracks again if
   `Hello` says `Missed`. Send the API key in the `Authorization`
   header, not the URL, which proxies and access logs keep.

`examples/notifier` is a worked example in Rust (any language that
speaks HTTP and WebSocket will do): it posts the events an
administrator picks to a chat webhook (`{"text": "..."}`), its settings
being the webhook URL, the event types and a prefix. Run it with
`JELLYFIN_API_KEY=<key> cargo run -p example-notifier --
http://localhost:8096`, then set it up on the dashboard's Plugins page.
An integration test (foxden-server `example_plugin`) runs it against a
server.

## The event feed

`GET /foxden/Events` is a WebSocket for administrators (an API key or an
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
the `Instance` it saw and, as `After`, the last event it handled. With a
narrow `Types` that can be far behind: once the replay after `Hello` is
through (never during it, or a drop would lose the rest), it may move
`After` up to `Hello`'s `LastSequence`. When `Hello` says `Missed`, it
should read whatever it tracks from the API again. A large scan or
marking a whole series played can pass 1024 events.

### Event types

`GET /foxden/Events/Types` (administrators) lists them.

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
| `PluginInstalled`, `PluginUpdated` | A plugin registered for the first time, or with another version: `Id`, `Name`, `Version`. |
| `PluginUninstalled` | An administrator uninstalled (forgot) it. |
| `PluginEnabled`, `PluginDisabled` | An administrator enabled or disabled it (ours). A disabled plugin should pause until enabled; nothing stops it from here. |
| `PluginConfigurationChanged` | Its configuration was saved (ours): read it again. |

No event carries a token, password or API key.

## Registration

A plugin registers itself at each start with `POST /foxden/Plugins` (its
API key):

```json
{
  "Id": "5c1e2a5d0b8f4f9a9d1e3b7c6a2f8e41",
  "Name": "Chat notifier",
  "Version": "1.0.0",
  "Description": "Posts new items to a chat room.",
  "Overview": "", "Owner": "", "Category": "Notifications", "Changelog": "",
  "Settings": [
    {"Name": "Url", "Type": "String", "Label": "Chat address"},
    {"Name": "Retries", "Type": "Integer", "Minimum": 0, "Maximum": 5, "Default": 2},
    {"Name": "Token", "Type": "String", "Secret": true}
  ]
}
```

- `Id` is the plugin's own fixed GUID (any form); registering again
  replaces what it said before and keeps its configuration, image and
  enabled state. `Version` is 2 to 4 whole numbers (.NET's
  `System.Version`, written back as .NET does: `01.2` is `1.2`). Name, owner and category up to 200 characters,
  description 2000, overview and changelog 20000.
- `Settings`, in the order the settings page shows them. Each has a
  `Name` (letters, digits, `_`; the configuration's key) and a `Type`:
  `String`, `Integer`, `Number`, `Boolean` or `StringList`. Optional:
  `Label`, `Description`, `Default` (else the type's empty value, a
  number's nearest bound to 0, a `String`'s first choice), `Choices`
  (a `String`'s only values), `Minimum`/`Maximum` (numbers),
  `MaxLength` (a string's or list entry's characters, up to 65536),
  `Secret` and `Multiline` (`String`; a secret is one line of free
  text, without `Multiline` or `Choices`). An `Integer`'s values and bounds
  are whole numbers (`2.0` is not one; bounds within ±2^53). The
  default, given or not, must fit the setting. Up to 100 settings;
  anything else is a 400.
- `POST /foxden/Plugins/{id}/Image`: the body is a PNG, JPEG, WebP or GIF
  (up to 1 MiB) with its `Content-Type`.
- `GET /foxden/Plugins` and `GET /foxden/Plugins/{id}`: the registrations with
  `Settings`, `Enabled`, `HasImage`, `RegisteredAt`, `UpdatedAt`.

The plugin reads its configuration with
`GET /Plugins/{id}/Configuration`: an object with every setting's value
(its default until one is saved; a stored value its current schema
refuses falls back to the default). `POST /Plugins/{id}/Configuration`
saves one (absent settings at their default, unknown keys ignored, a
value that does not fit its setting a 400), then publishes
`PluginConfigurationChanged` if anything changed. A plugin without
settings answers `{}` (Jellyfin: 404 for a plugin without
configuration).

Jellyfin's `/Plugins` answers from the registrations: the list
(`Status` `Active` or `Disabled`), enable and disable (by id and
version; versions compare as .NET's do, so `1.2` is not `1.2.0`),
uninstall (the registration and configuration are forgotten; a plugin
still running registers again as new), the image (anyone may fetch it;
revalidated by `ETag`) and the manifest. Events are published only
when the state changed (a second Disable is quiet). Nothing installs, loads or stops a plugin here.

### Settings pages

Each plugin with settings gets a settings page generated from its
schema. Our dashboard's Plugins page lists every registered plugin
(enable, disable, uninstall) and links to it: a form that never shows
a secret (left empty, the saved one is kept), takes a `StringList` one
entry per line and a number as text (`4.0` is a whole number; emptied,
its default), changes only the settings it drew (one added since keeps
its value), and keeps what was typed when the server refuses a value. For jellyfin-web,
`/web/ConfigurationPages` lists it (`Name` `plugin-<id>`, `DisplayName`
the plugin's name, `PluginId`, not in the main menu) and
`/web/ConfigurationPage?name=plugin-<id>` serves it in jellyfin-web's
plugin page form (`emby-*` fields, `${Save}`), with the shared
controller at `?name=plugin-<id>.js`. The page holds the schema only,
never values (it is anonymous, as in Jellyfin): the controller reads
and saves the configuration through `/Plugins/{id}/Configuration`. A
`StringList` is edited one entry per line (empty lines dropped, so an
entry cannot hold a line break); an emptied number takes its default. A
refused save shows jellyfin-web's error with the server's problems.

### Packages and repositories

Nothing installs from repositories here. `/Packages` lists each
registered plugin as a package with its one version (repository
"Registered plugins", no URL); `/Packages/{name}` finds one by name
(any case, as .NET's OrdinalIgnoreCase) or `assemblyGuid`.
`POST /Packages/Installed/{name}` is a 204 for a registered plugin (at
`version`, when given: nothing to install) and a 404 for anything else,
including any `repositoryUrl`; a malformed `version` is a 400 (Jellyfin
answers 400 or 500 by how it is malformed). jellyfin-web asks to confirm
an install from a repository it does not know (the empty URL), then
reports success for the no-op. `DELETE /Packages/Installing/{id}` is a
204 (a 400 for a malformed id). `/Repositories` keeps and returns the
list it is given (`Enabled` true when absent; a `null` body a 400),
which is never fetched. A package's `timestamp` is when the plugin
first registered.

## Webhooks

For a receiver that only takes HTTP, the server posts events to
webhooks an administrator sets up, on the dashboard's Webhooks page or
through `/foxden/Webhooks`. Each delivery is a
`POST` of one event, its body exactly as the feed sends it, with:

| Header | Value |
|---|---|
| `Content-Type` | `application/json` |
| `X-Webhook-Event` | The event type. |
| `X-Webhook-Signature` | `t=<unix seconds>,v1=<hex>`: HMAC-SHA256, keyed with the webhook's secret, of `<unix seconds>.<body>`. |
| `X-Webhook-Delivery` | `<run instance>:<sequence>`, the same on every attempt of one delivery (to drop repeats). |

A receiver checks the signature over the raw body and should refuse an
old `t`. Any 2xx answer is a delivery. No answer, a 5xx, 408 or 429 is
tried again after 1, 10 and 60 seconds, then given up (logged); other
answers are not tried again. Redirects are not followed. Each webhook
gets its events in order from a queue of 1024; when that is full, new
events are dropped for it (logged). Changing, disabling or deleting a
webhook drops what its queue still held; other webhooks go on. A webhook
does not resume after a restart: use the feed for that.

| Request | Meaning |
|---|---|
| `GET /foxden/Webhooks` | Every webhook: `Id`, `Name`, `Url`, `EventTypes`, `Enabled`, `CreatedAt` (never the secret). |
| `POST /foxden/Webhooks` | A new one from `Name` (up to 200 characters), `Url` (`http` or `https`, up to 2048), `Secret` (16 to 512 characters; made, 32 random bytes in hex, when absent), `EventTypes` (all when empty), `Enabled` (default true); answered as stored, with `Secret`. A problem is a 400 naming it. |
| `POST /foxden/Webhooks/{id}` | Changes the settings given (absent ones kept: `{"Enabled": false}` only disables); the secret is shown in the answer only when given. |
| `DELETE /foxden/Webhooks/{id}` | Removes it (204). |
| `POST /foxden/Webhooks/{id}/Test` | Posts a `Test` event once, also when disabled; answers `StatusCode` or `Error`. |

