# Wire format (Jellyfin 10.11.11)

All facts cite the reference source.

## JSON settings

`JsonDefaults` shares one options instance; Pascal and Camel differ only in
naming policy.

- `ReadCommentHandling = Disallow` — `reference/server/src/Jellyfin.Extensions/Json/JsonDefaults.cs:31`
- `WriteIndented = false` — `JsonDefaults.cs:32`
- `DefaultIgnoreCondition = WhenWritingNull` — `JsonDefaults.cs:33`
- `NumberHandling = AllowReadingFromString` — `JsonDefaults.cs:34`
- Pascal: `PropertyNamingPolicy = null` — `JsonDefaults.cs:52`; Camel: `CamelCase` — `JsonDefaults.cs:57`
- Converters on all three: Guid, NullableGuid, Version, FlagEnum (factory), DefaultStringEnum (factory), StringEnum, NullableStruct (factory), DateTime, String — `JsonDefaults.cs:37-46`

## HTTP shell (Startup.cs order)

1. `BaseUrlRedirectionMiddleware`: the empty path, the base URL itself (with
   or without `/`) and any path outside it get `302` to the relative URI of
   `<base>/web/` (`Uri.MakeRelativeUri`: `/` → `web/`, `/Users/x` with base
   `/jf` → `../jf/web/`); `/health` → `<base>/health`.
2. Inside `Map(BaseUrl)`: unhandled exceptions → status by exception type,
   `text/plain` body `Error processing request.`; CORS per request from
   `CorsHosts` (`*` or empty: any origin, no credentials; else the listed
   origins with credentials; any method/header; Foxden sends none on its
   web client's pages, which carry the token); `/emby` and
   `/mediabrowser` prefixes are stripped (`UsePathTrim` =
   `LegacyEmbyRouteRewriteMiddleware`).
3. `/web` static files (`/web` → `301 /web/`; `index.html` with
   `Cache-Control: no-cache`; Jellyfin itself has no SPA fallback — we serve
   `index.html` for unknown paths inside `/web/` only, for our client's
   routes); `/robots.txt` → `302 web/robots.txt`.
4. Routing ignores case; literal segments beat parameters. `/health` →
   `200 Healthy` (text/plain). Unmatched paths → bare `404`.
5. Controller status results (`NotFound()` ...) → RFC 9110 `ProblemDetails`
   (`application/problem+json`, `type`/`title`/`status`/`traceId`).
6. `ResponseTimeMiddleware` (P23.1c1): every answer carries
   `X-Response-Time-ms`, the milliseconds until its headers (a decimal
   number), and one slower than `SlowResponseThresholdMs` (default 500)
   is logged at debug level while `EnableSlowResponseWarning` is on, as
   Jellyfin logs it.

## Listeners and client address

- Plain HTTP only: HTTP/1.1 and cleartext HTTP/2 (prior knowledge), on TCP
  and the optional Unix socket (docs/deployment.md, ADR 0006). Jellyfin's
  `EnableHttps` and certificate settings round-trip but do nothing.
- At most 1024 connections are served at once; more wait in the
  listener's queue (`foxden_server::serve`: `axum::serve` gives hyper no
  timer, so hyper's own header timeout never fired). None may hold one
  for nothing: a request's headers must arrive within 60 seconds; a
  connection with no request in progress closes after 60 seconds (one
  that never sends a byte, an idle keep-alive, an HTTP/2 connection
  without streams; a response counts until its body is sent, so a
  paused player's stream stays, and a WebSocket's connection never
  closes for this); a request body must deliver its next bytes within
  60 seconds (each read, so large uploads are fine); HTTP/2 peers are
  pinged every 30 seconds and dropped after 20 without an answer. One
  client (an IPv4 address, or an IPv6 /64) holds at most 64
  connections; past that its connections are closed at once, unanswered.
  Clients on loopback, private, shared (carrier NAT, VPN) and link-local
  networks and the Unix socket are not counted: reverse proxies connect
  from there and carry many clients. A proxy on a public address is
  counted as one client (the first refusal is logged as a warning).
  The 1024 are shared by every listener, so a proxy on the Unix socket
  waits too while they are all taken. The base URL matches whole path
  segments (`/jf` does not take `/jfx/...`), as ASP.NET's `UsePathBase`.
- Forwarded headers (`ConfigureForwardHeaders` + ASP.NET Core 9
  `ForwardedHeadersMiddleware`, `RequireHeaderSymmetry` off, no prefix):
  - Empty `KnownProxies`: `X-Forwarded-*` are ignored on TCP. Otherwise
    For/Proto/Host apply with no forward limit.
  - `KnownProxies` entries: IP (IPv4-mapped → IPv4), CIDR (.NET 8
    `IPNetwork.TryParse`: no host bits set past the prefix), else a host
    name resolved once (we re-resolve when the list changes). Families off
    in `EnableIPv4`/`EnableIPv6` are dropped.
  - Values: all header lines split on commas outside quotes, trimmed,
    dequoted, empties dropped; hops are taken right to left. A hop is used
    while its sender is known (the peer first; a missing peer address is
    trusted). An unparsable `For` stops the walk, keeping earlier hops. A
    `For` is `IPEndPoint.TryParse` (`a.b.c.d[:port]`, `::1`,
    `[::1][:port]`). Proto must be `[A-Za-z0-9+.-]+`, Host a valid
    `host[:port]`; invalid ones are skipped, not fatal.
  - Unix socket (ADR 0006): always applied; with empty `KnownProxies` only
    the last hop (ASP.NET's default limit 1).
  - **Deviation (M1 review, A):** with empty `KnownProxies`, a loopback TCP
    peer is trusted the same way (last hop only). Jellyfin ignores the
    headers there, so a same-host proxy makes every client look local.
    An ignored `X-Forwarded-For` (untrusted peer) logs one warning per
    process naming the peer.
  - Not ported: `X-Original-*` headers and truncating consumed values
    (nothing reads them); .NET's lenient IPv4 forms (`1` = `0.0.0.1`) and
    IPv6 zone ids are rejected.
- `ClientOrigin` (foxden-api): the remote IP as `GetNormalizedRemoteIP`
  (IPv4-mapped → IPv4, loopback when unknown), scheme (`http` unless
  forwarded), host (`Host`, HTTP/2 authority, or forwarded).

## Credentials (`AuthorizationContext`)

- Header: `Authorization`; if it is missing or empty and
  `EnableLegacyAuthorization` (default `true`) is on, `X-Emby-Authorization`.
  Only the first value is read. Scheme `MediaBrowser` (any case), or `Emby`
  with legacy on, then a space; anything else means no parameters.
- Parameters (`GetParts`): split on commas outside `"`; key = text before
  `=`, trimmed, **case-sensitive**, last duplicate wins; value = raw text
  with leading/trailing `"` removed (spaces are not trimmed, so `a= "b"`
  gives ` "b`), then `WebUtility.UrlDecode` (`+` → space, `%XX` bytes as
  UTF-8 with U+FFFD for invalid, lone `%` kept). Bare empty values are
  dropped; `""` gives an empty value.
- Read keys: `DeviceId`, `Device`, `Client`, `Version`, `Token`.
- Token fallbacks while the token is missing or empty: `X-Emby-Token`
  (legacy), `X-MediaBrowser-Token` (legacy), query `ApiKey`, query `api_key`
  (legacy). Query names match in any case; repeated values join with `,`.
- Token lookup (only when the token is not blank/white space): a device
  session first. Blank Client/Device/Version take the device's values;
  DeviceId is always the device's (Jellyfin keeps the header's, so
  another user's device id there reached that user's session, remote
  control and transcodes; audit 2026-12-22). A different Device or Version (ignoring case) is saved to the
  device unless Client contains "chromecast" (any case). Last activity is
  saved when older than 3 minutes. Otherwise an API key: Client = key
  name, IsApiKey, and blank DeviceId/Device/Version become the server id,
  "Jellyfin Server" and "10.11.11". An unknown token stays
  unauthenticated (no error here).
- We cut a saved device name to 64 and an app version to 32 characters
  (the columns' limits; Jellyfin's SQLite stores any length).
- Server id: `<datadir>/device.txt`, 32 hex digits, created when missing
  or not a GUID (`DeviceId.cs`); product name "Jellyfin Server" and
  version 10.11.11 are what clients see.

## Authentication and policies

- Authentication (`AuthService.Authenticate`): no token (blank) → no
  result; unknown token ("Invalid token.") or disabled user → failed. Both
  leave the request anonymous; only success gives a principal. Role
  Administrator for API keys and users with `IsAdministrator`, else User.
- Policies (`AddJellyfinApiAuthorization`): a requirement must be succeeded
  by some handler and failed by none.
  - `[Authorize]` (Default): API keys pass; users fail off the LAN without
    `EnableRemoteAccess` (admins too), then admins pass, then the parental
    schedule; anonymous never passes. `IgnoreParentalControl`: no schedule.
  - `FirstTimeSetupOrDefault` (= `...OrIgnoreParentalControl`): open while
    the wizard is incomplete, else any authenticated principal (plus the
    Default remote-access check). `FirstTimeSetupOrElevated`: open during
    the wizard, else admins only. Foxden (not Jellyfin): during the
    wizard, an anonymous request a browser sent from another origin
    (`Sec-Fetch-Site` other than `same-origin`/`none`, or an `Origin`
    not the request's own) is not let in (401).
  - `RequiresElevation`: Administrator role only. Jellyfin has no
    remote-access check here; Foxden refuses an administrator without
    `EnableRemoteAccess` off the LAN, as `[Authorize]` does.
  - `LocalAccessOrRequiresElevation`: LAN or admin. `AnonymousLanAccess`:
    LAN only. Neither is used here (the one route, `/System/Restart`,
    needs an administrator). Permission policies: API keys, or users with
    the permission.
- Failure: 401 when authentication did not succeed, else 403; the status
  only, no body or extra headers (ASP.NET `AuthenticationHandler` default
  `HandleChallengeAsync`/`HandleForbiddenAsync`, via
  `AuthorizationMiddlewareResultHandler`).
- Difference: Jellyfin authenticates every request (default scheme), so
  any request with a token refreshes the device's activity; we
  authenticate only on endpoints with a policy or that read credentials.

## Local network and access schedules

- `IsInLocalNetwork` (`NetworkManager`): IPv4-mapped → IPv4; loopback is
  always local (`TrustAllIPv6Interfaces` is never set). Otherwise the
  address must be in a LAN subnet and in no excluded one.
  `LocalNetworkSubnets` entries (`TryParseToSubnet`: trimmed, `!` =
  excluded, `a/len` strict or a single address) form the LAN. With no
  valid plain entry the LAN is: IPv6 (if enabled) `::1/128`, `fe80::/10`,
  `fc00::/7`; IPv4 (if enabled) `127.0.0.0/8` and RFC 1918.
- Parental schedule (`IsParentalScheduleAllowed`): allowed with no
  schedules, else when any schedule's day group (`Everyday`, `Weekday`
  Mon–Fri, `Weekend`, or one day) contains today and
  `start <= hour <= end`, with fractional hours in the server's local time.

## LocalAddress (`GetSmartApiUrl`)

- `EnablePublishedServerUriByRequest`: the request's host and scheme
  (after forwarded headers); the port is dropped when absent or default
  for the scheme (80/http, 443/https).
- Else `--published-server-url` (trimmed of `/`), else the bind address for
  the client:
  1. `PublishedServerUriBySubnet` (`id=uri`; `all` replaces the rest,
     `external`, `internal` = each LAN subnet, a subnet, or an interface
     name; any entry without exactly one `=` drops every override). Matching
     overrides on the client's side (internal/external), most specific
     subnet first, apply when an interface lies in the subnet or the
     override is "any". `host:port` (second `:`-part numeric) sets the port.
  2. A bind interface on the client's side: in its subnet first, then
     longer prefix, then interface index. External side skips link-local.
  3. For external clients: an external interface of the same family.
  4. The first non-loopback interface (LAN first, by index), or one whose
     subnet holds the client; none → `127.0.0.1` (IPv4 only) or `::1`.
- Interfaces (`GetInterfacesCore` + `FilterBindSettings`): up, non-loopback
  (.NET on Linux reports `lo` as Unknown), enabled families;
  `LocalNetworkAddresses` (addresses or interface names) restrict them,
  `IgnoreVirtualInterfaces` drops names starting with a
  `VirtualInterfaceNames` prefix (`*` removed); one entry per address.
- URL (`GetLocalApiUrl` + .NET `UriBuilder`): a host starting with `http`
  is returned as is (trailing `/` trimmed); else `http://host:port` with
  the port always written (even 80), IPv6 in brackets, then `BaseUrl` (or
  `/`), and the trailing `/` trimmed. Port = `InternalHttpPort` unless an
  override gave one. Never `https` (ADR 0006).

## Client discovery (UDP 7359, `AutoDiscoveryHost`)

P23.4b, `foxden_api::run_auto_discovery`. When the network setting
`AutoDiscovery` is on at startup (a change needs a restart, as in
Jellyfin), the server listens on `0.0.0.0:7359` (IPv4 only). A datagram
whose text contains `who is JellyfinServer?` (any case) is answered to
its sender with `{"Address":..., "Id":..., "Name":...,
"EndpointAddress":null}` in that order: `Address` is
`GetSmartApiUrl(IPAddress)` for the sender (the published URL, else the
best bind address, as `LocalAddress` without the by-request option),
`Id` the server id, `Name` the server name (else the machine name).
Other datagrams get no answer; a port already taken is logged and
discovery stays off. Foxden (not Jellyfin) answers only senders on the
LAN (`LocalNetworkSubnets`, else loopback and the private ranges, plus
IPv4 link-local), so the server cannot be used to reflect floods.

## Response formatting (MVC output formatters)

- Order (`ApiServiceCollectionExtensions`): PascalCase profile
  (`application/json`, `application/json; profile="PascalCase"`), CamelCase
  profile (`application/json; profile="CamelCase"`), MVC's defaults
  (`text/plain` for strings, `application/json`/`text/json`), CSS
  (`text/css`, strings), XML (`text/xml`, writes `ToString()`).
  `RespectBrowserAcceptHeader = true`; never 406.
- Selection (`DefaultOutputFormatterSelector`): `Accept` ranges sorted by
  `q`; for each, the first formatter with a media type inside it (all of
  the range's parameters before `q` must match, so a `charset` parameter
  matches nothing); else the first formatter that can write the value.
  Browsers' `text/html,...,*/*;q=0.8` therefore get JSON.
- `Content-Type` is the chosen media type plus `; charset=utf-8`.
- A `string` result is a JSON string, or the raw text for `text/plain`,
  `text/css` and `text/xml` (empty string → empty body).
- Not ported: `text/xml` for objects (.NET writes the type's name), and
  `Accept-Charset` (always UTF-8). CamelCase renames property names with
  `JsonNamingPolicy.CamelCase`; dictionary keys keep their case
  (`ImageTags.Primary`, `ProviderIds.Tmdb`). The transform works on the
  JSON, so it finds dictionaries by the property holding them
  (`negotiation::DICTIONARIES`, checked against the spec; a map nested in
  a map, `Trickplay`, and named maps, `ImageBlurHashes`, included).

## System endpoints

- `GET /System/Info/Public` (anonymous) and `GET /System/Info`
  (`FirstTimeSetupOrIgnoreParentalControl`): `Id`, `ProductName`
  "Jellyfin Server", `Version` "10.11.11", `ServerName` (config
  `ServerName`, else the host name before the first `.`), `LocalAddress`,
  `StartupWizardCompleted`, `OperatingSystem` "" (obsolete, still
  written). Info adds the full paths (`ProgramDataPath`, `WebPath`,
  `LogPath`, `CachePath`, `InternalMetadataPath` = `ItemsByNamePath` =
  `<data>/metadata` (the folder in use; config `MetadataPath` is not,
  ADR 0070), `TranscodingTempPath` = the transcode folder in use
  (`TranscodingTempPath`, else `<cache>/transcodes`, as
  `GetTranscodePath`); administrators and the setup wizard only, left
  out for other users, who Jellyfin shows them to),
  `WebSocketPortNumber` = `InternalHttpPort`,
  `CompletedInstallations` [], `CastReceiverApplications` from config,
  `IsShuttingDown`, `PackageName` (`--package-name`, omitted when unset), and
  the obsolete constants `CanSelfRestart` true, `CanLaunchWebBrowser`
  false, `HasUpdateAvailable` false, `EncoderLocation` "System",
  `SystemArchitecture` "X64", `OperatingSystemDisplayName` "".
- `GET`/`POST /System/Ping` (anonymous): the product name as a `string`
  result.
- `GET /System/Endpoint` (`[Authorize]`): `IsLocal` = the connection's local
  and (forwarded) remote addresses are equal or both unknown;
  `IsInNetwork` = `IsInLocalNetwork(remote)`.
- `device.txt` lives in Jellyfin's `DataPath` = `<data>/data`.
- `GET /System/Info/Storage` (`RequiresElevation`): per folder
  (`ProgramData`, `Web`, `ImageCache` = `<cache>/images`, `Cache`, `Log`,
  `InternalMetadata` = `<data>/metadata`, `TranscodingTemp` = the
  transcode folder in use, which is created first as
  `GetTranscodePath` does) .NET `DriveInfo(path)` on Linux: `statfs`,
  `FreeSpace` = `f_bsize × f_bavail`, `UsedSpace` = `f_bsize × f_blocks` −
  free, `StorageType` = `DriveType` from the file system magic
  (`scripts/gen-drive-types.py` from .NET's tables), `DeviceId` = the path.
  Any failure (missing folder) → -1, -1, no type, no device. `Libraries`:
  each library `GET /Library/VirtualFolders` lists (`GetVirtualFolders`),
  by name, with `Id`, `Name` and its media folders' storage as `Folders`.
- `GET /System/Logs` (`RequiresElevation`): `.txt`/`.log` files directly in
  the log folder (extension case-sensitive) and the logs in the log
  archive (ADR 0028) not also there, `DateModified` desc, `DateCreated`
  desc (birth time when the file system has one), `Name`.
- `GET /System/Logs/Log?name=` (`RequiresElevation`): case-insensitive name
  match on any file in the log folder, else on an archived log
  (decompressed); the file as
  `text/plain; charset=utf-8` with `Content-Length`, no ranges; unknown →
  404 with the negotiated string "Log file not found."; missing or blank
  `name` → MVC validation 400.
- `POST /System/Restart` and `POST /System/Shutdown` (`RequiresElevation`):
  204, then stop after 100 ms. **Deviation (M1 review, B):** Jellyfin's
  Restart is `LocalAccessOrRequiresElevation`, open to anonymous LAN
  clients. Jellyfin restarts its
  host in-process; we shut down gracefully and re-exec the same binary with
  the same arguments (same PID).
- `LocalAddress` (and the auto-discovery answer) carries the port the
  server listens on: `--bind`'s when given, else `InternalHttpPort`
  (Jellyfin always listens on the configured port, so it reports that).

## Branding

- Stored as the `branding` named configuration (`branding.toml` here,
  `branding.xml` in Jellyfin): `LoginDisclaimer`, `CustomCss`,
  `SplashscreenEnabled` (default false), `SplashscreenLocation`.
- `GET /Branding/Configuration` (anonymous): `BrandingOptionsDto` without
  `SplashscreenLocation`; nulls omitted (defaults →
  `{"SplashscreenEnabled":false}`).
- `GET /Branding/Css` and `/Branding/Css.css` (anonymous,
  `[Produces("text/css")]`): `CustomCss ?? ""` as
  `text/css; charset=utf-8` whatever the `Accept` header (only the CSS
  formatter can write it). Empty CSS is a 200 with an empty body: the
  documented 204 needs a null result, which never happens.
- `/Branding/Splashscreen` belongs to `ImageController` (images phase).

## Configuration (`/System/Configuration`)

P14.4a (`foxden_api::configuration_routes`, `named_configuration`).
- Reads are `[Authorize]` (any user); writes, `MetadataOptions/Default`
  and the branding update need an administrator.
- `POST` bodies are read as `System.Text.Json` fills a new object: the
  properties named (any case) replace the type's constructor defaults
  (`config_defaults`), nested objects likewise; a property left out takes
  its default, not its current value (`json_overlay`). A body that does
  not fit the type is 400 (`ArgumentException`).
- `POST /System/Configuration` (`ReplaceConfiguration`): a changed
  non-blank `CachePath` or `MetadataPath` must be a folder (404,
  `DirectoryNotFoundException`) apart from every library folder (400
  with the field's reason, stricter than Jellyfin: the write check would
  put a file into the media) the server can write to (500); nothing is
  saved otherwise. Settings read only at start (ports, log retention,
  the folders) apply after a restart.
- Named configurations, keys ignoring case, stored as `<key>.toml` in the
  config folder (defaults written on first read): `network`, `branding`
  (the live copies `network.toml`, `branding.toml`), `encoding`
  (`encoding.toml`; `DownMixStereoAlgorithm` defaults to `Dave750`, ADR
  0011; `EncoderAppPathDisplay` is the ffmpeg found at start; a new
  `TranscodingTempPath` must exist (404) and `EncoderAppPath` cannot
  change (500), as `EncodingConfigurationStore.Validate`; Foxden also
  answers 400 for a `TranscodingTempPath` over a library or the server's
  own folders), `metadata`,
  `xbmcmetadata`, `subtitles`, `livetv` (stored, unused until those
  features exist) and `database` (`DatabaseType` is `PostgreSQL` here, not
  `Jellyfin-SQLite`; ADR 0012). An unknown key is 404 on `GET`
  (`ResourceNotFoundException`) and 500 on `POST` (`First()` throws).
- `POST /System/Configuration/Branding` (`BrandingOptionsDto`) keeps
  `SplashscreenLocation`. ASP.NET prefers the literal segment, so a
  `POST` to `.../branding` in any case lands here, while a `GET` still
  reaches the named configuration: a hidden `GET` on the literal path
  serves it, since axum would answer 405.
- `GET /System/Configuration/MetadataOptions/Default`: `new
  MetadataOptions()` (no `ItemType`, empty lists).

## Environment (`/Environment`, `FirstTimeSetupOrElevated`)

P14.4b (`foxden_api::environment_routes`), the dashboard's folder browser.
- `DirectoryContents?path=&includeFiles=&includeDirectories=` (both
  default false, so nothing is listed without one): the entries directly
  in the folder (a relative path is resolved against the working
  folder), hidden ones included, a symbolic link typed as what it points
  to, `Path` the full path. Sorted by path as .NET's culture comparer
  roughly does (ignoring case, lower case first); ICU's handling of
  punctuation is not copied. Missing folder 404, a file 500, an
  unreadable folder `[]` (`IgnoreInaccessible`), a bare `\\host` `[]`.
- `Drives`: mount points from `/proc/self/mounts` (in order, each once)
  whose `statfs` type .NET calls Fixed, Network or Removable, with a
  non-zero size and an existing folder; `Name` and `Path` are the mount
  point.
- `ParentPath?path=`: `Path.GetDirectoryName` on Unix (separators
  collapsed, trailing ones trimmed; `""` for a bare name), else the part
  of a UNC path before its last `\`; 204 when none (the root). The
  answer is a negotiated string (JSON `"/media"` by default).
- `POST ValidatePath` (`ValidatePathDto`): 404 unless the path exists as
  a file (`IsFile` true), a folder (false) or either (absent);
  `ValidateWritable` (only without `IsFile`) writes and deletes a probe
  file, a missing folder giving 404 and other failures 500. A library
  folder or a folder inside one is not written to and answers 500, as a
  folder the server cannot write to (stricter than Jellyfin; ADR 0070).
  jellyfin-web 10.11.11 sends `ValidateWriteable`, which neither server
  reads, so its folder pickers never ask for the write check.
- `NetworkShares` (obsolete) `[]`; `DefaultDirectoryBrowser` `{}`.

## Localization (`FirstTimeSetupOrDefault`)

Data copied from Jellyfin by `scripts/import-localization.py` into
`crates/foxden-core/data/localization`.

- `GET /Localization/Cultures`: `iso6392.txt` lines with an English name
  and an alpha-2 code; `Name` = the English name, or the alpha-2 code when
  it contains `-` (e.g. `fr-ca`); `ThreeLetterISOLanguageNames` = 639-2/T
  then /B; `ThreeLetterISOLanguageName` = the first. Distinct by display
  name ignoring case (first wins), ordered by display name (ICU and ordinal
  agree for this data; a test pins it). 192 entries.
- `GET /Localization/Countries`: `countries.json` as `CountryInfo`.
- `GET /Localization/ParentalRatings`: the rating system of
  `MetadataCountryCode` (ignoring case; none → empty), each rating string
  with its score in first-insertion order; then "Unrated" (null score)
  always (Jellyfin's `ratings.Any(x => x is null)` tests the items, never
  null); then, when no rating has that score, Approved 0, 10, 13, 14, 21
  (only when no score ≥ 21), XXX 1000, Banned 1001; stable sort by score
  then sub-score, nulls first. `Value` = score; `RatingScore` serializes
  as lowercase `score`/`subScore` (explicit `JsonPropertyName`), nulls
  omitted.
- `GET /Localization/Options`: the 71 UI languages of
  `GetLocalizationOptions`, in source order.

## UserDto (`UserManager.GetUserDto`)

- `HasPassword` = `HasConfiguredPassword` = a stored hash;
  `HasConfiguredEasyPassword` false; `ServerName`, `PrimaryImageAspectRatio`
  null; `PrimaryImageTag` only with a profile image (Phase 9).
- Configuration: the user's columns; `SubtitleLanguagePreference` null →
  ""; GUID preferences (`OrderedViews`, `GroupedFolders`, `MyMediaExcludes`,
  `LatestItemExcludes`) skip unreadable values; `CastReceiverId` = the
  user's id when the server lists it, else the server's first application.
- Policy: permissions from the typed columns; preferences as arrays ([]
  when unset); `LoginAttemptsBeforeLockout` null → -1,
  `RemoteClientBitrateLimit` null → 0; `EnableLyricManagement` is always
  false (`GetUserDto` never copies it; `UserPolicy`'s default stays).
- Users load in one query whatever their number (`UserRepository::
  details`: columns, permission names, schedules, preferences as JSON).

## Login (`POST /Users/AuthenticateByName`, anonymous)

Sources: `UserController.AuthenticateUserByName`,
`SessionManager.AuthenticateNewSessionInternal`/`GetAuthorizationToken`/
`LogSessionActivity`, `UserManager.AuthenticateUser`,
`DefaultAuthenticationProvider`, `DeviceManager.CanAccessDevice`.

- Body `request` (`AuthenticateUserByName {Username, Pw}`); MVC body errors
  first. Client, DeviceId, Device and Version come from the request's
  authorization (filled from the device when it also carries a valid
  token); each must be non-empty, else `ArgumentException` → 400.
- Blank user name → 400. User by `NormalizedUsername`; unknown → 401.
- Default provider only: a user assigned to another provider fails (the
  `InvalidAuthProvider`); an empty provider id succeeds as default and is
  then stored as the default's type name. No hash + empty `Pw` (null is
  empty) succeeds. A correct password with a hash that is not
  PBKDF2-SHA512 at the default iterations is rehashed — before the checks
  below, so also for a user then refused.
- For a found user, whatever the password result: disabled → 403
  (`SecurityException` "The {name} account is currently disabled. Please
  consult with your administrator."), not `EnableRemoteAccess` and not in
  the LAN → 403, outside every access schedule → 403. All 401/403/400 here
  are `ExceptionMiddleware`'s text/plain "Error processing request.".
- Success: `LastActivityDate` = `LastLoginDate` = now, failed count 0.
  Failure: count + 1 and, when `LoginAttemptsBeforeLockout` is set and the
  count reaches it, `IsDisabled` — one atomic UPDATE here. **Deviation:**
  Jellyfin's `LogSessionActivity` later saves its stale user entity and can
  write the old `LastLoginDate`/count back, and its result's `User` shows
  the old `LastLoginDate`; we keep and show the new values.
- Then 403 unless `EnableAllDevices`, administrator, the device id in
  `EnabledDevices` (ignoring case) or the device's capabilities lack a
  persistent identifier (none reported before P4.6: they have one); 403
  when `MaxActiveSessions` ≥ 1 and the user's active sessions reach it.
- Token: the user's devices with this exact DeviceId are deleted (and the
  user's sessions whose DeviceId matches ignoring case end; Jellyfin ends
  every user's, so signing in with another's device id signed them out),
  then a device with a new GUID "N" token. Device values longer than their columns (app name
  64, version 32, device name 64, id 256) are clipped when stored (SQLite
  never enforced Jellyfin's `MaxLength`).
- Session: key Client + DeviceId ignoring case, and the user (Jellyfin's
  key has no user: another user on the same device id took the session
  over); `Id` = `GetMD5(Client + DeviceId)` "N" (MD5 of UTF-16LE, read
  as a .NET Guid) for a session without a user, `GetMD5(Client +
  DeviceId + user id "N")` for a user's. New sessions: DeviceName ""
  → "Network Device" (custom names: P4.6), `IsActive` true,
  `SupportsMediaControl`/`SupportsRemoteControl` false, default
  `Capabilities` (`SupportsPersistentIdentifier` true, empty lists),
  default `PlayState` (`RepeatNone`, `Default`), `AdditionalUsers`,
  `NowPlayingQueue`, `NowPlayingQueueFullItems` [], `LastPlaybackCheckIn`
  0001-01-01. Each activity sets user, `RemoteEndPoint` (normalized IP),
  Client, DeviceName (unless custom), version and `LastActivityDate`.
- Result: `AuthenticationResult {User, SessionInfo, AccessToken,
  ServerId}`.
- **Ours (M1 review):** failed logins are throttled per client address:
  three free failures, then 1, 2, 4 … (at most 60) seconds after the last
  failure; an attempt inside the wait is refused before any password check
  with `429`, `Retry-After: <seconds>` and a text/plain message. Failures
  are wrong names or passwords (also the current-password check of a
  password change); only 15 quiet minutes forget them (a success does not
  clear the address, or logging in to one account would reset guessing at
  another's). A check in progress counts as a failure until it ends, so parallel
  attempts wait as if made one after another; IPv6 addresses count by
  their /64 (security review, 2026-12-13). Each account also counts its
  failures from every address, under its name as the user lookup
  normalizes it (per-character upper case, so `admın` and `ſam` are
  `ADMIN` and `SAM`; audit, 2026-12-25): ten free, then 1, 2, 4 … (at most 10)
  seconds, the same `429` (audit, 2026-12-22). That wait never holds back
  the local network (`LocalNetworkSubnets`, or the private ranges) or an
  address (by its /64) that signed in to the account in the last 30 days
  (until the password changes), so guesses from elsewhere cannot lock the
  owner out (audit, 2026-12-23). Lockout (`LoginAttemptsBeforeLockout`) never disables an
  administrator; the count still rises and a warning is logged. An unknown
  name costs a password check against a fixed hash, so timing does not
  reveal which names exist; so does a name longer than 1024 bytes, which
  is refused as unknown without being looked up or remembered (Jellyfin's
  names are at most 255 UTF-16 units, 765 bytes).

## User management (`UserController`)

Responses: `NotFound()`/`BadRequest()` are `ProblemDetails`;
`NotFound("User not found")` and `StatusCode(403, "text")` are the text as a
negotiated JSON string; `ArgumentException` 400, `ResourceNotFoundException`
404 and `InvalidOperationException` 500 are the text/plain "Error
processing request.". A `{userId}` that is not a GUID is a validation 400
("The value 'x' is not valid for userId."). Body parameter names:
`request` (New, Password), `userConfig`, `updateUser`, `newPolicy`.

- `GET /Users` (`[Authorize]`): `isHidden`/`isDisabled` filters; ordered
  by name (culture order: ignoring case first, lower case first on ties).
  A non-administrator gets itself and the users neither hidden nor
  disabled (Jellyfin lists every user to anyone signed in).
- `GET /Users/Public` (anonymous): neither hidden nor disabled; after the
  wizard also only users the signed-in device may use (`CanAccessDevice`;
  only with a valid token) and, outside the LAN, with remote access.
- `GET /Users/{userId}` (`IgnoreParentalControl`): 404 "User not found",
  also for a user `GET /Users` would not list to the caller (another
  user's hidden or disabled account; Jellyfin shows it to anyone signed
  in, policy included).
  `GET /Users/Me` (`[Authorize]`): `BadRequest()` for an API key (empty
  user id) or a missing user.
- `POST /Users/New` (`RequiresElevation`): invalid or taken name (ignoring
  case) → 400; Jellyfin's defaults (the column defaults; hidden, not
  administrator); `Password` non-null → `ChangePassword`. 200 `UserDto`.
- `DELETE /Users/{userId}` (`RequiresElevation`): 404; the last user → 400
  (Jellyfin: 500, an `InvalidOperationException`; M1 review J);
  the last administrator → 400; then devices and sessions end, the user
  (with preferences, schedules, devices) is deleted, 204. **Deviation:**
  Jellyfin revokes the tokens before those checks, so a refused delete
  still logs the user out; here it changes nothing.
- `AssertCanUpdateUser` (password, configuration, update): administrators
  (and API keys) may update anyone; users only themselves and only with
  `EnableUserPreferenceAccess`. Target: `userId` query (or route in the
  obsolete variants), else the caller; missing → `NotFound()`.
- `POST /Users/Password`: 403 "User is not allowed to update the
  password."; `ResetPassword` → no password (an administrator's: 400).
  Else the current password is checked (`AuthenticateUser`, not a new
  session: failed-attempt counting and lockout apply, dates do not change;
  disabled/remote/schedule → 403 text/plain; wrong → 403 "Invalid user or
  password entered.") unless an administrator changes another user's
  password (**deviation, M1 review F:** Jellyfin also skips it for an
  administrator's own password when `userId` is left out); then `ChangePassword` (empty → none; an
  administrator's blank → 400) and every other device of the user is logged
  out (tokens compared ignoring case). 204.
- `POST /Users/Configuration`: 403 "User configuration update not
  allowed"; stores the configuration columns and the `OrderedViews`,
  `GroupedFolders`, `MyMediaExcludes`, `LatestItemExcludes` preferences
  (GUIDs as .NET `ToString()`, "D"); `CastReceiverId` only when non-empty
  and listed by the server (ordinal), else the stored one stays. 204.
- `POST /Users`: 403 "User update not allowed."; a `Name` different
  (ordinal) from the stored one renames (`RenameUser`: invalid, equal
  ignoring case, or taken → 400), then the configuration is stored. 204.
  A missing `Configuration` is a 400 before anything changes (Jellyfin: a
  null dereference, 500, after the rename; M1 review J).
- `POST /Users/{userId}/Policy` (`RequiresElevation`): a blank or missing
  `AuthenticationProviderId` or `PasswordResetProviderId` is a validation
  400 before anything else (`[Required(AllowEmptyStrings = false)]`;
  stored empty, the first would mean the local password); 404; removing the
  last administrator → 403 "There must be at least one user in the system
  with administrative access."; disabling an administrator → 403
  "Administrators cannot be disabled."; disabling the last enabled user →
  403 "There must be at least one enabled user in the system."; disabling
  logs the user out (except the caller's token). Stores every policy value
  and permission (`EnableLyricManagement` too, though `UserDto` never shows
  it), `LoginAttemptsBeforeLockout` -1 → none and 0 → 3, the schedules
  (replacing; their `Id`/`UserId` ignored) and the `BlockUnratedItems`,
  `BlockedTags`, `AllowedTags`, `EnabledChannels`, `EnabledDevices`,
  `EnabledFolders`, `EnableContentDeletionFromFolders` preferences. 204.
  **Deviations:** schedule hours outside 0–24 are a 400 (Jellyfin stored
  them); a missing preference list is stored empty (Jellyfin: 400 from
  `string.Join` on null).
- Hidden routes (`IgnoreApi`, served, not in the spec):
  `POST /Users/{userId}/Authenticate?pw=` (anonymous; `pw` required; 404
  "User not found"; then as `AuthenticateByName` with the stored name),
  `POST /Users/{userId}`, `/Users/{userId}/Password`,
  `/Users/{userId}/Configuration` (the `userId` variants), and
  `POST /Users/{userId}/EasyPassword` (`[Authorize]`, always an empty 403).

## Sessions (`SessionController`, `SessionManager`)

- Sessions live in memory only and start when a client logs in or reports
  capabilities (`RequestHelpers.GetSession` → `LogSessionActivity`); an
  ordinary authenticated request does not start one. `LogSessionActivity`
  needs non-empty client, version and device id (`ArgumentException`,
  400), uses the request's authorization fields (header values win over
  the token's device, except the device id), and moves the user's `LastActivityDate` when it is
  more than 60 seconds old. An API key's session has the empty user id
  and no additional users.
- A user has at most 32 sessions (`MAX_SESSIONS_PER_USER`): starting
  another ends the user's least recently active session without an open
  WebSocket, announced as any ended session. Jellyfin keeps every session
  until logout, so a client naming itself anew on each request grows the
  list without end.
- `/Sessions/Logout` and a new login end only the caller's user's
  sessions on the device. The capabilities kept per device id (for the
  next session there) are dropped once the device has no session left,
  and at most 1024 devices (32 MiB) are kept, the least recently used
  going first. A `DeviceProfile` larger than 256 KiB (as JSON) is not
  kept (the rest of the capabilities are).
- A SyncPlay guest's session has no user. It is shown (`GET /Sessions`)
  and may be controlled only by its link's creator, the users in its
  SyncPlay group and administrators (Jellyfin has no guests).
- A new session takes the device's `CustomName` (`device_options`) with
  `HasCustomDeviceName` true, else the client's name ("Network Device"
  when empty), and the capabilities last reported for that device id
  (ordinal), else `new ClientCapabilities()` (`SupportsPersistentIdentifier`
  true). Without a WebSocket, `SupportsMediaControl` and
  `SupportsRemoteControl` are false and `IsActive` is true; while one is
  open both follow the capabilities' `SupportsMediaControl`, and when the
  session's last socket closes the session ends.
- `TranscodingInfo` shows on a session whose play method is `Transcode`
  (a report claiming it without a job of its play session is a direct
  play, `ValidatePlayMethod`). Jellyfin writes it at each ffmpeg progress
  line (`ReportTranscodingProgress`); we build it when `GET /Sessions` is
  read, from what the device's last transcode request makes (foxden-api
  `TranscodeSummaries`, matched by `DeviceId`): codecs ("copy" streams
  give the source's codec and `IsVideoDirect`/`IsAudioDirect`), output
  container, size, channels, `TranscodeReasons` from the request, and the
  running ffmpeg's frame rate, bit rate and completion, else the target
  bit rate and the last segment's position. ffmpeg encodes in software
  here (`HardwareAccelerationType` `none`); a native GPU encode leaves the
  field out, as the enum has no Vulkan.

## WebSocket (`WebSocketHandlerMiddleware`, `SessionWebSocketListener`)

- Any GET asking to upgrade to `websocket` is taken over, whatever the
  path (clients use `/socket?api_key=<token>&deviceId=<id>`); a plain
  request to `/socket` is a 404. The token is read as for any request
  (header, `api_key`, ...); without a valid one: `SecurityException`
  "Token is required", 403 before the upgrade.
- On connect the caller's session is found or started
  (`RequestHelpers.GetSession`, so client, version and device id must be
  known, from the request or the token's device) and the socket is bound
  to it. The server sends `{"Data":60,"MessageId":"<guid>",
  "MessageType":"ForceKeepAlive"}` at once.
- Client messages are `{"MessageType": ..., "Data": ...}`, property
  names and type values ignoring case; unreadable ones are logged and
  dropped. `KeepAlive` is answered with
  `{"MessageId":"<guid>","MessageType":"KeepAlive"}` (no `Data`).
- Every 12 seconds a socket whose client has not sent `KeepAlive` for 45
  to 60 seconds gets `ForceKeepAlive` again; past 60 it is no longer
  watched but stays open (Jellyfin's "TODO").
- Messages for a session go to its open socket that received data last
  (`WebSocketController.SendMessage`). At most 512 messages wait for a
  socket; a client that stops reading is closed once its queue is full.
  A client message may be at most 1 MiB (tungstenite's default, 64 MiB,
  is buffered whole). A session has at most 4 open sockets: another one
  closes the least recently active. A change of a user's policy closes
  the user's sockets (their subscriptions were allowed under the old
  one); clients reconnect.
- `SessionsStart` (data `"<initial delay ms>,<interval ms>"`; anything
  else is logged and dropped) subscribes the socket to session lists,
  `SessionsStop` (or closing) ends it; a second `SessionsStart` on the
  same socket replaces the first (Jellyfin adds it again, multiplying
  every list). Nothing is sent at once: a session
  starting or ending or its capabilities changing sends
  `{"Data":[SessionInfoDto...],"MessageId":"000...0","MessageType":
  "Sessions"}` to every subscriber at once; activity (a session's request
  more than 10 seconds after its previous one) only to those whose
  interval has passed since their last list. Administrators and API
  keys get every session, other users the sessions they are in (primary
  or additional user). Playback events join with P14.2.
- `UserDataChanged` (`UserDataChangeNotifier`): a save of a user's data
  for an item (played, unplayed, favourite, rating, `UserData` updates,
  playback start and stop; never playback progress) queues the item and
  its owner or parent; 500 ms after the last save the user's sessions
  get `{"Data":{"UserDataList":[UserItemDataDto...],"UserId":"<N>"},
  "MessageId":"<new>","MessageType":"UserDataChanged"}`, one entry per
  item in order, with `ItemId`, as `GET /UserItems/{id}/UserData` shows
  it. Marking a folder played queues every item it marked and their
  parents, not the folder.
- `UserUpdated` (`UserUpdatedNotifier`): after a rename (`POST /Users`
  and its obsolete form with a `Name` that differs, ordinal), every
  session the user is in (primary or additional user) gets
  `{"Data":UserDto,"MessageId":"<new>","MessageType":"UserUpdated"}`
  with the stored user as `GET /Users/{id}` shows it. A configuration or
  policy change sends none: in Jellyfin 10.11.11 only `RenameUser`
  publishes `UserUpdatedEventArgs`.
- `LibraryChanged` (`LibraryChangedNotifier`): items a scan adds,
  changes (row or probed media) or removes, and items edited through the
  API (metadata, images, identify, subtitles), are queued, leaving out
  by-name items other than artists and non-folders without a path. Once
  `LibraryUpdateDuration` seconds (30) pass with no further change,
  every user with a session (its primary user) gets a `LibraryUpdateInfo`
  of `N`-format ids: added, updated (minus added) and the folders added
  to or removed from that the user may see, removed items always, the
  physical root as the user root, `CollectionFolders` = every library of
  the user when a folder other than the root gained or lost items;
  nothing when all lists are empty. Not announced yet: removing a
  library, collection and playlist edits.
- `RefreshProgress` (`LibraryChangedNotifier` with `ProviderManager`'s
  active refreshes): only libraries (top-level folders) report. A
  library scan's start, each rise of its share (0 to 100; a fall is
  ignored) and its end send `{"Data":{"ItemId":"<N>","Progress":
  "<number as text, e.g. 37.5>"},...}` to every session an administrator
  is in, then the same for the collection folder holding it (itself) at
  its share as tracked then, which is `"0"` after the end. Shares
  strictly between 0 and 100 are sent at most once a second per library.
  A whole scan thus sends `0, 0, ..., 100, 100, 100, 0`.
- `ServerRestarting` or `ServerShuttingDown` (`OnApplicationStopping`):
  when the server stops, every session gets `{"Data":"","MessageId":
  "<new>","MessageType":"..."}` (the spec's messages have no `Data`;
  Jellyfin sends the empty string), then every socket is closed.
- `GET /Sessions` (`[Authorize]`): `deviceId` (ignoring case);
  `controllableByUserId` (another user than the caller needs an
  administrator: `SecurityException` 403; the empty GUID means the caller)
  keeps sessions that support remote control, have a user unless the
  controlled user has `EnableSharedDeviceControl`, belong to the caller (or
  are anonymous) unless the caller has `EnableRemoteControlOfOtherUsers`,
  and whose device the caller may use (`CanAccessDevice`; API keys skip
  this); without it, non-administrators see only their own (primary or
  additional user) and anonymous sessions. A caller user that no longer
  exists, or an unknown controlled user, gets `[]`.
  `activeWithinSeconds` > 0 keeps sessions active since then.
- `POST /Sessions/Capabilities?id=` (query `playableMediaTypes`,
  `supportedCommands` comma lists, unknown values skipped;
  `supportsMediaControl` default false, `supportsPersistentIdentifier`
  default true) and `/Sessions/Capabilities/Full?id=` (body
  `capabilities`; `ClientCapabilitiesDto` has no initializer, so a missing
  `SupportsPersistentIdentifier` is false): blank `id` → the caller's
  session; another session's needs an administrator (403; Jellyfin
  lets anyone rewrite any session's capabilities); unknown →
  `ResourceNotFoundException` 404. Stored on the session
  (also its `PlayableMediaTypes`/`SupportedCommands`) and for its device.
  `CanAccessDevice` admits a device whose capabilities lack a persistent
  identifier.
- `POST /Sessions/Logout`: deletes the device holding the caller's token
  (exact) and ends every session with that device id (ignoring case). 204.
- `POST`/`DELETE /Sessions/{sessionId}/User/{userId}`: session by id
  (ordinal; unknown 404); the primary user → 400; adding an unknown user
  → 404 unless already listed (Jellyfin: a null dereference, 500; M1
  review J). 204.
- `GET /Auth/Providers`, `/Auth/PasswordResetProviders`
  (`RequiresElevation`): `[{Id: <type full name>, Name}]` — "Default" and
  "Default Password Reset Provider".
- Not yet (need WebSocket controllers or items): `/Sessions/{id}/Viewing`,
  `/Playing*`, `/System/*`, `/Command*`, `/Message`, `/Sessions/Viewing`.

## Devices and API keys (`DevicesController`, `ApiKeyController`)

Both `RequiresElevation`. `id`/`app` query values are `[Required]`
(validation 400 when missing or blank).

- `GET /Devices?userId=`: `QueryResult<DeviceInfoDto>` of every device
  session (one per token, so a device can appear more than once), most
  recently active first, then device id. `userId` (or the caller; an API
  key: no filter) keeps devices the user may use (`CanAccessDevice`); an
  unknown user → `ResourceNotFoundException` 404.
- `DeviceInfoDto`: `Name` (device name), `CustomName` (device options),
  `Id` (device id), `AppName`, `AppVersion`, `LastUserId`,
  `LastUserName`, `DateLastActivity`; `Capabilities` is always a default
  `ClientCapabilities` (Jellyfin never copies the reported ones) while
  `IconUrl` comes from the reported ones; `AccessToken` is never set.
- `GET /Devices/Info?id=`: the device id's (exact) most recently active
  session; none → `NotFound()`.
- `GET /Devices/Options?id=`: `{Id, DeviceId, CustomName}` from stored
  options; none → `NotFound()`. `POST /Devices/Options?id=` (body
  `deviceOptions`): stores `CustomName` (null clears), creating the
  options; live sessions of that device id (ordinal) get the name and
  `HasCustomDeviceName` when it is not blank, else only lose the flag. 204.
- `DELETE /Devices?id=`: no session for the id → `NotFound()`; else every
  session of it is logged out (deleted, its sessions end). 204.
- `GET /Auth/Keys`: `QueryResult<AuthenticationInfo>` with only `AppName`,
  `AccessToken`, `DateCreated` and empty `DeviceId`/`DeviceName`/
  `AppVersion` set (`Id` 0, `IsActive` false, `DateLastActivity`
  0001-01-01, the empty `UserId`). `POST /Auth/Keys?app=`: a new key with a
  GUID "N" token (names over 64 characters are cut; Jellyfin's SQLite kept
  them). `DELETE /Auth/Keys/{key}`: deletes the key with that token (exact),
  if any. 204.

## QuickConnect (`QuickConnectController`, `QuickConnectManager`)

In memory; `QuickConnectAvailable` (server configuration) switches it.

- `GET /QuickConnect/Enabled` (anonymous): the flag as JSON `true`/`false`.
- `POST /QuickConnect/Initiate` (anonymous; obsolete `GET` too, outside
  the spec): the request's DeviceId, Device, Client and Version must be
  non-empty (`ArgumentException` 400, checked first); disabled → 401 with
  the negotiated string "Quick connect is disabled". Returns
  `QuickConnectResult {Authenticated false, Secret (32 random bytes,
  upper-case hex), Code (6 digits, 100000–999999), DeviceId, DeviceName,
  AppName, AppVersion, DateAdded}`. **Ours:** a code no current request
  has (Jellyfin replaces the request holding a repeated code, so a flood
  of anonymous requests could take over the one a user is authorizing),
  and at most 1,000 requests at once, at most 5 of them waiting for a code
  from one client address (IPv6 by its /64; authorized ones do not
  count): past either, `503` (audit, 2026-12-25). The four client fields
  are cut to the device columns' lengths (Client and Device 64
  characters, Version 32, DeviceId 256); Jellyfin keeps them whole.
- `GET /QuickConnect/Connect?secret=`: disabled → 401 string; unknown →
  404 "Unknown secret" (string); else the request.
- `POST /QuickConnect/Authorize?code=&userId=` (`[Authorize]`): another
  user than the caller needs an administrator (403); disabled → 401 string;
  unknown code → 404 (text/plain); already authorized → 409 (Jellyfin:
  500; M1 review J). Moves the
  request's `DateAdded` to now + 1 minute, then `AuthenticateDirect`: no
  password, remote or schedule check, but `CanAccessDevice` and
  `MaxActiveSessions` (403); a disabled user → 403 (**deviation, M1 review
  G:** Jellyfin authorizes it and the token is then refused); a new token for the requesting device, its
  session without `RemoteEndPoint`. Returns `true`. **Deviation (outside
  review, 2026-12-24):** a wrong code is a failed login of the caller's
  address and account (429 with `Retry-After` after three), and after 20
  wrong codes in a minute from anyone every code gets 429 until the
  oldest is a minute old; Jellyfin lets any signed-in user try all
  900,000 codes.
- `POST /Users/AuthenticateWithQuickConnect` (anonymous, body `request`
  `{Secret}`): disabled → `AuthenticationException` 401 (text/plain);
  unknown or expired → 404; else the stored `AuthenticationResult` (the
  same token on every call).
- Requests expire ten minutes after `DateAdded`, authorized logins ten
  minutes after authorization (checked on every call).

## Delimited list properties

`JsonCommaDelimitedCollectionConverterFactory` / `...Pipe...` on
`ClientCapabilitiesDto.PlayableMediaTypes`/`SupportedCommands`,
`CreatePlaylistDto.Ids`, `UpdatePlaylistDto.Ids` and `GetProgramsDto`
(`ChannelIds`, `SortBy`, `SortOrder`, `GenreIds`, `EnableImageTypes`,
`Fields`; `Genres` with `|`): a JSON array reads as usual (strictly); a
string is split, empty entries dropped, each entry trimmed, entries that do
not convert skipped. gen-model attaches `manual::delimited` to these.

## Startup wizard (`FirstTimeSetupOrElevated`)

- `GET /Startup/Configuration`: `ServerName`, `UICulture`,
  `MetadataCountryCode`, `PreferredMetadataLanguage` from the server
  configuration. `POST` sets them, null → "" (body parameter
  `startupConfiguration`), 204.
- `POST /Startup/RemoteAccess` (`startupRemoteAccessDto`): sets
  `EnableRemoteAccess`; `EnableAutomaticPortMapping` is ignored. 204.
- `GET /Startup/User` and `/Startup/FirstUser`: `{"Name": ...}` of the first
  user, created when none exists (see Users).
- `POST /Startup/User` (`startupUserDto`): no user → 404 `ProblemDetails`;
  blank password → 400 with the negotiated string "Password must not be
  empty"; a different name (ignoring case) renames (invalid or taken →
  `ArgumentException` → 400 "Error processing request."); then the password
  is hashed and stored. 204.
- `POST /Startup/Complete`: `IsStartupWizardCompleted` = true, 204; the
  wizard routes then need an administrator.

## Model validation (`[ApiController]`)

- Invalid model state → 400 `application/problem+json; charset=utf-8`:
  `{"type":"https://tools.ietf.org/html/rfc9110#section-15.5.1","title":
  "One or more validation errors occurred.","status":400,"errors":{field:
  [messages]},"traceId":...}`. A `[Required]` string that is missing, empty
  or white space: "The {name} field is required." (`QueryParams::required`).

## Request bodies (MVC)

ASP.NET's MVC JSON options start from `JsonSerializerDefaults.Web`, and
Jellyfin copies `JsonDefaults` over them without touching
`PropertyNameCaseInsensitive` — `Jellyfin.Server/Extensions/ApiServiceCollectionExtensions.cs:140-159`.
So request bodies:
- match property names **case-insensitively** (`itemId`, `ITEMID` and
  `ItemId` all bind);
- read numbers from JSON strings (`AllowReadingFromString`);
- read any JSON token into a `string` property as its raw text
  (`Converters/JsonStringConverter.cs`).
- read enum values given as JSON numbers (System.Text.Json's
  `JsonStringEnumConverter` allows integers) — **not** done here: the
  numbers are .NET's, which the OpenAPI spec does not carry, and no client
  we know sends them. Numbers in strings are common (jellyfin-web sends a
  transcoding profile's `MinSegments` as `"2"`) and are read.

serde derives match names exactly, so request bodies go through
`foxden_model::lenient::from_slice` (the `foxden_api::JsonBody<T>` extractor), not
straight `serde_json::from_slice`. It also reads `null` as empty/default for
non-`Option` collections, structs and strings (the server stores null in
those reference-type properties; Rust has no null there). Number strings
must be plain JSON numbers: no spaces, `NaN` or `Infinity`. Nested values,
nullable value types and oneOf variants are read leniently too. An empty
body is a 400 (`[FromBody]` requires one). Body errors follow MVC with
`[ApiController]`: a Content-Type other than `application/json`,
`text/json` or `application/*+json` (or none) → 415 `ProblemDetails`;
empty → validation 400 with `""`: "A non-empty request body is required."
and `<parameter>`: "The <parameter> field is required."; invalid JSON →
the error under `$` (serde's text, not System.Text.Json's) plus the same
required error. A body over the limit is a bare 413 (it was a 500).

## Query strings

MVC's query value provider matches keys case-insensitively and decodes
`+` as a space. `foxden_api::QueryParams` mirrors each binder:

| Binder | Rule | Rust | Source |
|---|---|---|---|
| default (`SimpleTypeModelBinder`) | first value; blank → null; else trimmed parse, failure → 400 | `optional::<T>`, `optional_bool` (`true`/`false`, any case) | ASP.NET Core |
| `NullableEnumModelBinder` | first value; invalid or empty → null, never 400 | `optional_enum::<T>` | `Jellyfin.Api/ModelBinders/NullableEnumModelBinder.cs:30-45` |
| `CommaDelimitedCollectionModelBinder` | repeated key → each value whole; single value → split on `,` dropping empty pieces; each item trimmed; unparsable items skipped; absent → empty | `comma_list::<T>` | `CommaDelimitedCollectionModelBinder.cs:33-84` |
| `PipeDelimitedCollectionModelBinder` | same with `\|` | `pipe_list::<T>` | `PipeDelimitedCollectionModelBinder.cs` |
| `LegacyDateTimeModelBinder` | only when the key appears once; `yyyyMMddHHmmss` as UTC, else the normal date binder | `legacy_date_time` | `LegacyDateTimeModelBinder.cs:33-50` |

Known differences: enum values given as numbers (`Enum.Parse("2")`) are not
accepted; a date without an offset is read as UTC (the server's default
binder reads it as server-local time).

## Search (`searchTerm`)

`BaseItemRepository.TranslateQuery`/`ApplyOrder` and `OrderMapper`:
the term is cleaned like names (`GetCleanValue`: Diacritics 4.0.17
`RemoveDiacritics`, then lowercase) and matched as a substring of the item's
`CleanName`, or the lowercased term as a substring of the lowercased
`OriginalTitle`. If the cleaned term contains `% _ [ ] ^` it is used as a raw
SQLite `LIKE` pattern (`%term%`, no escape). Results are ordered by match
quality (exact 0, prefix + space 1, prefix 2, contains 3), then sort name and
name, then the requested sort. Series names are not searched. `Name`
sorting uses `CleanName`; `SeriesSortName` uses the series' name.

## Folder values from their children (P15.8e)

Jellyfin's metadata services give some folders values from their
children when the folder is refreshed after a change
(`MetadataService.UpdateMetadataFromChildren`): albums their run time,
premiere date and year, genres, studios, name, artists and album
artists from the tracks; artist folders their run time and genres;
seasons their premiere date and year; series the date media was last
added; collections their premiere date, genres, studios and rating, and
playlists their run time, genres, studios and rating, from their linked
items (`foxden_library::build::children_values`, `scan::refresh_linked_folders`).
A locked item keeps all but run time and last added date; a locked field
keeps that field.
- Our scans apply the rules on every scan rather than only when the
  folder changed, so a value edited by hand on an unlocked field of such
  a folder returns to the children's value at the next scan (lock the
  field to keep it). Values are unchanged otherwise, so an unchanged
  rescan writes nothing.
- A series without real files keeps no date last media added (Jellyfin
  stores `DateTime.MinValue`).

## Item lists (`GET /Items`, `GET /Users/{userId}/Items`)

`ItemsController.GetItems`, ported in `foxden_api::items_routes` (P8.1c):
- No books or photos are kept (ADR 0068): `Book`, `AudioBook`, `Photo`
  and `PhotoAlbum` queries (by type or by the `Book`/`Photo` media
  types, here and in resume rows) answer empty lists, never errors. A
  books library made by another client or the importer stays empty;
  `EnablePhotos` is stored and ignored.
- User: `userId` (or the route's), else the caller; another user needs
  an administrator or API key (`SecurityException` 403); an unknown user
  404; no user and no API key → 400 `"userId is required"`. An API key
  without `userId` has no user and no restrictions.
- `includeItemTypes=BoxSet` alone drops `parentId`. An unknown `parentId`
  is 400 (`ArgumentException`). No `parentId`: the user root folder
  (user) or the root folder (API key).
- A parent other than the user root that the user may not see → 401 with
  the negotiated string `"{user} is not permitted to access Library
  {name}."`.
- Not recursive, no `ids`, parent the user root: the user's libraries,
  unfiltered and unpaged (`StartIndex` still echoes `startIndex`).
  Otherwise one query: recursive → descendants of `parentId` (or
  everything the user may see); not recursive → children of the parent
  (a non-folder parent lists the user root's children); `ids` without a
  sort keep the request's order.
- `studios`, `artists` and `albums` (names) replace `studioIds`,
  `artistIds` and `albumIds` when given: Jellyfin overwrites the id
  list with the names' items, so both together do not AND (`/Artists`
  treats `studios` the same way).
- `QueryResult`: `StartIndex` = `startIndex` or 0; `TotalRecordCount` =
  the total, or the page's length with `enableTotalRecordCount=false`.
- DTO (until P8.2): `Id`, `ServerId`, `Name`, `Type`, `IsFolder` (true
  for folders, false for playable kinds, else absent), `MediaType`,
  `LocationType`, dates, numbers, ratings (`CommunityRating` only when
  > 0), `CollectionType` (libraries; none for mixed), `Container`,
  `ImageBlurHashes` `{}`, `ImageTags` `{}` when images are on,
  `BackdropImageTags` `[]` when backdrops are allowed.
- Requested fields (P8.2a1, `foxden_api::dto_fields`): list fields come as
  `[]` when empty (`People`, `Genres`/`GenreItems`, `Studios`, `Tags`,
  `Taglines`, `LockedFields`; `ProductionLocations` only for movies or
  when set; `AirDays` always on series). `GenreItems`/`Studios` ids are
  the by-name ids (`<data>/metadata/Genre|MusicGenre|Studio/<name>`,
  music genres for audio, albums, artists and music videos); empty names
  are skipped. `People` order: sort order (unset last), then Actor,
  GuestStar, Director, Writer, Producer = Composer, the rest; ties keep
  list order. `ParentId` is the display parent (episode → season,
  season → series). `Path` after the first matching `PathSubstitutions`
  entry. `DisplayPreferencesId`: the id for folders and libraries, else
  MD5 of the .NET type name. Width/Height only when > 0, `IsHD` only
  `true` (height >= 720). Videos always have `VideoType` `VideoFile`
  (DVD/Blu-ray folders not detected yet), and `AspectRatio` when one is
  stored (P35: the NFO's `<aspectratio>` or an edit; free text, not the
  video stream's).
- From related items (P8.2a2, `foxden_api::RelatedItems`, at most three
  queries per page): `SeriesName` for episodes and seasons and
  `SeasonName` for episodes (the season item's name, else "Season N"
  from the episode's season number, else "Season Unknown"), computed
  from the linked items rather than stored copies; `SeriesStudio` (field)
  is the series' first studio; songs' `AlbumId` is the parent album;
  `ArtistItems` (songs, albums, music videos) and `AlbumArtists` (songs,
  albums) list each distinct name (exact case) that has a `MusicArtist`
  item, always present, possibly `[]`; `SpecialFeatureCount` counts
  extras of the display types (Unknown, BehindTheScenes, Clip,
  DeletedScene, Interview, Sample, Scene, Featurette, Short),
  `LocalTrailerCount` trailers.
- Per user (P8.2a3, `foxden_api::UserDataBatch`, at most three queries per
  page; none for API keys, which get no `UserData`): `UserData` unless
  `enableUserData=false`; for series, seasons and plain folders
  `UnplayedItemCount` and `Played` from their visible, non-virtual,
  non-folder descendants, and with `RecursiveItemCount` requested also
  `PlayedPercentage` (100 - unplayed share); albums, artists and photo
  albums get `RecursiveItemCount` only; libraries, views and roots
  neither. `RecursiveItemCount` exists only with user data on (as in
  Jellyfin). `ChildCount` (field): seasons and albums count their
  descendants (as their recursive count), series count seasons, other
  folders their visible direct children. Jellyfin sends a random 1-9 for
  libraries and views ("too slow"); we send the real count (ADR 0012).
  `PlayAccess` Full with `EnableMediaPlayback`; `CanDelete` for files and
  folders on disk (never roots, libraries, views, by-name items) with
  `EnableContentDeletion` or the item's library in
  `EnableContentDeletionFromFolders`; `CanDownload` for media files with
  `EnableContentDownloading`; an API key passes the user checks.
  `CumulativeRunTimeTicks`, `DateLastMediaAdded` on folders.
- Jellyfin writes `"ParentId": null`, `"SeasonId": null`, ... for an
  empty GUID (`JsonNullableGuidConverter`); we leave the property out.
  Clients treat both as absent.
- Sort keys follow `OrderMapper`: `OfficialRating` sorts by the
  inherited score, `PremiereDate` falls back to January 1 of the
  production year, keys without a column (`Default`, `AirTime`,
  `AiredEpisodeOrder`, `SeriesDatePlayed`, ...) sort by sort name.
- Video filters (P23.1b), on the file's first video stream size as
  Jellyfin's `BaseItemRepository` reads `Width`/`Height`: `isHd=false`
  is SD (width under 1200), `isHd=true` HD (width 1200 or more, not
  4K), `is4K=true` 4K (width 3800 or height 2100 or more); given
  together, either definition matches, and `is4K=false` alone matches
  nothing (Jellyfin chooses no definition then). `minWidth`,
  `maxWidth`, `minHeight`, `maxHeight` compare the same size; items
  without one match none of these. `hasSubtitles`: a subtitle stream,
  embedded or a sidecar. `videoTypes`: every video is a `VideoFile`, so
  a list without it matches nothing and non-video items never match.
  `is3D=true` and `isPlaceHolder=true` match nothing (ADR 0003),
  `false` everything.
- `adjacentTo` (the last filter, as `FilterForAdjacency`): only the item
  and its neighbours in the result's sort order, then paging; the total
  counts those. Jellyfin applies it only when a folder filters in
  memory, in that folder's order; collections, playlists and grouped
  (collapsed) listings here ignore it.
- Accepted but not applied: the live TV flags (ADR 0030). ADR 0015
  lists the filters that behave correctly where Jellyfin does not.

## Rust mapping (foxden-model)

- oneOf with a discriminator (`GroupUpdate` by `Type`; inbound/outbound
  websocket messages by `MessageType`) → enum with one variant per mapping
  key. The tag property name and value are matched case-insensitively. Each
  variant struct's tag field has a spec `default` (`readOnly`), so its
  `Default` already carries the right tag and `Serialize` writes the struct
  as-is.
- `WebSocketMessage` (Inbound | Outbound, no discriminator): first match
  wins, so `KeepAlive` reads as inbound.
- Spec property `default`s become a hand-listed `impl Default` (and apply to
  missing fields through `#[serde(default)]`).
- `JfDateTime::default()` is .NET `default(DateTime)`, 0001-01-01T00:00:00Z.

## Converters

| Type | Written as | Read accepts | Source |
|---|---|---|---|
| `Guid` | string, 32 lowercase hex, no dashes (`ToString("N")`) | N, D, B `{D}`, P `(D)`, case-insensitive; null → `Guid.Empty` | `Converters/JsonGuidConverter.cs:16-28` |
| `Guid?` | null or as `Guid`; **`Guid.Empty` is written as `null`** | as `Guid`; **empty string is an error** (`Guid.Parse("")`), not null — this converter wins over the nullable-struct factory | `Converters/JsonNullableGuidConverter.cs:21-28`, `JsonGuidConverter.cs:22` |
| `DateTime` | `yyyy-MM-dd'T'HH:mm:ss.fffffffZ`, always `Z`: 7-digit fraction of 100-ns ticks; full 7 digits if ms==0, else zeros trimmed | RFC 3339, 0–9 fraction digits; no offset → UTC | `Converters/JsonDateTimeConverter.cs:25-33` |
| `Version` | `ToString()` ("1.2.3") | `new Version(string)` | `Converters/JsonVersionConverter.cs:21` |
| string enums | enum name string | enum name, case-insensitive; enums with `[DefaultValue]` read null **and empty string** as that value — only `MediaStreamProtocol` (`http`) | `Converters/JsonStringEnumConverter.cs`, `JsonDefaultStringEnumConverter.cs:22-33`, `Jellyfin.Data/Enums/MediaStreamProtocol.cs:10` |
| `[Flags]` enums | JSON array of name strings (a zero-valued member is always included, `HasFlag(0)`) | not implemented (throws) | `Converters/JsonFlagEnumConverter.cs:25-34`; only `TranscodeReason` reaches the wire |
| nullable struct (`DateTime?`, numbers, `bool?`, enums?) | inner value or null | value; empty string → null | `Converters/JsonNullableStructConverter.cs:12-28` |
| bool (string) | JSON bool | `"true"`/`"false"` (case-insens.) or JSON bool | `Converters/JsonBoolStringConverter.cs:13-32` |
| bool (number) | JSON bool | int 0/1 or JSON bool | `Converters/JsonBoolNumberConverter.cs:11-27` |
| comma/pipe lists | JSON array | comma- or pipe-delimited string, or array | `Converters/JsonCommaDelimitedCollectionConverter.cs:7-73`, `JsonPipeDelimitedCollectionConverter.cs:7-73` |

## IDs, ticks, dates

- Item ID = `new Guid(MD5(UTF-16LE bytes of (Type.FullName + key)))`; `key` is the path, with paths under the program-data root made relative and `\`-separated first. `reference/server/Emby.Server.Implementations/Library/LibraryManager.cs:631-658`, `reference/server/MediaBrowser.Common/Extensions/BaseExtensions.cs:30-34`.
- The key is lowercased **only** when `EnableCaseSensitiveItemIds` is false; the default is **true** (`reference/server/MediaBrowser.Model/Configuration/ServerConfiguration.cs:89`), so by default the path keeps case.
- Byte order: .NET `new Guid(byte[16])` reads the first 4-2-2 bytes little-endian, so `ToString("N")` is not the MD5 hex. In Rust use `Uuid::from_bytes_le(md5)`. Test vector: key `MediaBrowser.Controller.Entities.Movies.Movie/media/movies/x.mkv` → MD5 `e3b04522a3f64af8b38468bde2350d2e` → item ID `2245b0e3f6a3f84ab38468bde2350d2e`.
- Ticks: `i64` of 100 ns (P1.5).

## Password hash

PHC-like string `$<id>[$k=v,...][$<hex salt>[$<hex hash>]]` (upper-case hex
written, any case read; a segment is parameters only if it contains `=`;
Jellyfin's parse test cases are ported in `foxden-auth`) — `reference/server/MediaBrowser.Model/Cryptography/PasswordHash.cs:11,190-210`.
Clients never see hashes, so we choose the algorithm (M1 review, E):
- New and changed passwords: `ARGON2ID` with `m=19456,t=2,p=1` (KiB,
  passes, lanes; version 0x13), 16-byte random salt, 32-byte hash.
- Jellyfin's hashes still verify (for the Phase 18 importer):
  `PBKDF2-SHA512` (210000 iterations by default, 64 bytes) and legacy
  `PBKDF2` (SHA-1, 32 bytes), over the password's UTF-8 bytes. Any hash
  that is not Argon2id with today's costs is rewritten after a successful
  login.

## Device tokens at rest

Device (session) tokens are stored only as SHA-256 (`devices.token_hash`,
migration 0008; M1 review, D) and looked up by hash: no endpoint ever
returns a device token after login. API keys stay readable (`GET
/Auth/Keys` lists them).

## Users (`UserManager`)

- Names: `ValidUsernameRegex` `^(?!\s)[\w\ \-'._@+]+(?<!\s)$` (.NET `\w`
  = `[\p{L}\p{Mn}\p{Nd}\p{Pc}]`); compared by `NormalizedUsername` =
  `ToUpperInvariant` (one-to-one character mapping; `ß` stays). Stored in
  `users.normalized_username` (unique).
- First user (`InitializeAsync`, from `GET /Startup/User`): when no user
  exists, one named after the account the server runs as (`Environment.
  UserName`), or `MyJellyfinUser` if that is blank or invalid; with
  IsAdministrator, EnableContentDeletion and EnableRemoteControlOfOtherUsers.
  Created in one statement only if no user exists. `GetFirstUser` has no
  order (creation order in SQLite); ours orders by `internal_id`.
- Provider ids stored per user: the full type names of
  `DefaultAuthenticationProvider` and `DefaultPasswordResetProvider`.
- `Configuration.EnableNextEpisodeAutoPlay` is false for new users
  (Jellyfin: true; user decision 2026-12-13). The web client then offers
  the next episode near the end of one ("Up next") and waits, and in a
  SyncPlay group a member's player does not move the queue on when the
  entry ends.


## One item and its extras (`UserLibraryController`)

Ported in `foxden_api::user_library_routes` (P8.2b). Every action takes the
user from `userId` (query, or the route in the obsolete
`/Users/{userId}/...` forms; `UserItemTarget` reads both): another user
needs an administrator (403), no user (an API key without `userId`) or an
unknown one is 404, the empty item id means the user root folder, an item
the user may not see is 404.
- `GET /Items/{itemId}`, `/Items/Root`: one `BaseItemDto` with every
  field (`new DtoOptions()`: all but `SeasonUserData` and
  `RefreshState`) plus the client's fields.
- `GET /Items/{itemId}/Intros`: Jellyfin itself has no intro providers
  (plugins add them): always `{"Items":[],"TotalRecordCount":0,
  "StartIndex":0}`.
- `GET /Items/{itemId}/LocalTrailers`: a JSON array of the trailer
  extras by sort name (for movies, series, episodes and collections only
  those the user may see); `/SpecialFeatures`: extras of the display
  kinds (not trailers, theme songs, theme videos), by sort name.
- `POST`/`DELETE /UserFavoriteItems/{itemId}`, `POST /UserItems/{itemId}/
  Rating?likes=` (no `likes` clears the rating), `DELETE .../Rating`: the
  updated `UserItemDataDto`. Unlike `/UserData` these skip
  `AssertCanUpdateUser`.

## Latest items (`GET /Items/Latest`)

`GetLatestMedia` with `UserViewManager.GetLatestItems`, ported in
`foxden_api::latest_routes` (P8.2c); also `/Users/{userId}/Items/Latest`.
- A JSON array. Each entry is an item with `ChildCount` 0, or the
  container of several new items (a photo album; a series or an album
  even for one episode or song) with `ChildCount` = how many. Jellyfin
  shows a series' one new episode as the episode; we show the series
  (user decision 2026-12-16), as Jellyfin's cutoff below leaves the last
  series one episode however many came with it.
  `limit` (default 20) caps the entries, not the items.
- Parents: `parentId` if it is a folder, else the user's libraries minus
  `LatestItemExcludes`. Played items are hidden unless `isPlayed` is
  sent (`HidePlayedInLatest`), except under a music library.
- Without `includeItemTypes`: no folders, and the libraries' media types
  (books: Book+Audio, music: Audio, photos/home videos: Photo+Video, else
  Video). Newest added first (then sort name, then year, descending).
- TV and music libraries (with `groupItems`, by the first parent's
  collection type): the newest `limit` groups (by series, by album)
  decide a cutoff, the oldest of their newest dates, and every item added
  since counts. So a series' `ChildCount` is its episodes added since the
  cutoff (the last group's is often 1), and a group older than the
  cutoff vanishes. Jellyfin groups by the stored series name or
  album name; we group by the linked series or the parent folder. Other
  libraries take `limit` × 5 items.

## User views (`UserViewsController`)

Ported in `foxden_api::user_views_routes` (P8.2d), with the obsolete
`/Users/{userId}/Views` and `/Users/{userId}/GroupingOptions`.
- `GET /UserViews`: the user's libraries as a `BaseItemDtoQueryResult`
  (`StartIndex` 0) with every field; minus `MyMediaExcludes` unless
  `includeHidden=true`; ordered by `OrderedViews`, then sort name
  (ordinal, ignoring case). No user: 404 with the exception body.
- `GET /UserViews/GroupingOptions`: `[{Name, Id}]` of the movie, TV and
  mixed libraries, by name. No user: 404 problem details.
- The playlists folder appears, when the user may see a playlist in it,
  as a `UserView` of the user's own (`UserView.IsUserSpecific`,
  `LibraryManager.GetNamedView`; `foxden_api::playlists_view`): id
  `GetNewItemId("38_namedview_" + name + userIdN + folderIdN +
  "playlists", typeof(UserView))`, so each user has another id and
  clients keep it (home sections); name and sort name the folder's, no
  parent, `CollectionType` `playlists`, no images, counts the folder's.
  It is made on request, never stored: item and image reads resolve it
  for its user, and as `parentId` it stands for the folder (`UserView`'s
  `GetIdsForAncestorQuery`). Routes that write (user data, edits,
  images, refresh) answer 404 for it.
- Not yet: views grouped by `GroupedFolders` (Jellyfin merges those
  libraries into one "Movies"/"TV Shows" view; we list them as they
  are), `presetViews` (Jellyfin wraps the library in a view), channels
  and Live TV (`includeExternalContent`), playlists libraries (the
  "Folders" view, `EnableFolderView`, is in `folders_view`, its
  `ChildCount` the libraries the user may see); `/Items` with a user
  and no parent lists the user root's children, where Jellyfin lists
  `GetUserViews` (so the playlists view is missing there).

## Seasons and episodes (`/Shows/{seriesId}/...`)

`TvShowsController.GetSeasons`/`GetEpisodes`, ported in
`foxden_api::tv_shows_routes` and `foxden_library::series::episode_order` (P8.3a). The user
is `userId` or the caller; an API key or an unknown user means no user
(no restrictions, no user data), not 404.
- Seasons: by sort name (seasons sort as `0000`, `0001`, ...: specials
  first); a user without `DisplayMissingEpisodes` never gets missing
  (virtual) seasons, whatever `isMissing` says; `isSpecialSeason` keeps
  or drops season 0; `adjacentTo` has no effect (as in Jellyfin). A
  series the user may not see: 404 problem details.
- Episodes: `seasonId` (any season; 404 `"No season exists with Id
  {id}"`), else `season` number (no such season: empty), else the whole
  series (404 `"Series not found"`). Missing episodes only for API keys
  and users with `DisplayMissingEpisodes`. With
  `DisplaySpecialsWithinSeasons` (default on) a season shows the
  specials airing in it (`AirsBefore/AfterSeasonNumber`), placed by
  `AiredEpisodeOrderComparer`; the specials season sorts by sort name. The
  whole-series list keeps each special once, in its aired season. Then
  `isMissing`, `startItemId`, `adjacentTo` (the item and its neighbours;
  an unknown id gives the first item), `sortBy=Random`, paging;
  `TotalRecordCount` counts before paging.
- Videos outside season folders (loose in a series folder, or in a
  folder there that is no season) are not scanned at all, where Jellyfin
  makes virtual seasons for them (user decision 2026-12-13: Sonarr always
  uses season folders, so they were put there by hand). The scan logs a
  warning naming the series.

## Next up and upcoming (`/Shows/NextUp`, `/Shows/Upcoming`)

`TvShowsController.GetNextUp` with `TVSeriesManager`, and
`GetUpcomingEpisodes`, ported in `foxden_api::next_up_routes`/`next_up`
(P8.3b).
- NextUp needs a user (404 otherwise). With `seriesId` naming a series:
  that series, watched or not (its first episode). Otherwise the series
  with an episode the user has a play date for under `parentId` (or the
  user's libraries minus `LatestItemExcludes`), at or after
  `nextUpDateCutoff`, most recently played first. Jellyfin only finds
  those under libraries (a series or folder as `parentId` finds nothing);
  we look under any folder (ADR 0012).
- Per series: the last watched episode is the played one with the
  highest season and number (specials season excluded); the next one is
  the first unplayed, non-missing episode after it (after `IndexNumberEnd`
  for multi-episode files). With `DisplaySpecialsWithinSeasons`, specials
  placed by airs-before/after compete in aired order. A started next
  episode is dropped when `enableResumable=false`. `enableRewatching`
  adds, per series, the played episode after the most recently played
  one, and orders everything by when each series was last watched.
- `TotalRecordCount`: all candidates, or 0 with
  `enableTotalRecordCount=false` (Jellyfin's `GetResult`).
- Upcoming: episodes premiering from yesterday (UTC midnight) on, by
  premiere date then sort name, under `parentId` or the user's
  libraries; no user needed; `TotalRecordCount` is the page's length.
- Performance: NextUp runs two or three queries per series (as Jellyfin
  does); P8.x's query-count work will batch it.

## Genres, music genres, studios, people (`/Genres`, ...)

`GenresController`, `MusicGenresController`, `StudiosController`,
`PersonsController`, ported in `foxden_api::by_name_routes` (P8.4b) on the
by-name items of P8.4a. The user is `userId` or the caller; an API key
or unknown user means no restrictions.
- Lists (`GetItemValues`): the by-name items whose clean name a visible
  item uses as a genre (or studio): items in the user's libraries,
  `includeItemTypes`/`excludeItemTypes`, under `parentId` when it is a
  folder (else that one item). `/Genres` under a music or music video
  library lists music genres. Then `isFavorite`, name filters,
  `searchTerm`, `sortBy`/`sortOrder` (default sort name), paging. Never
  user data.
- Corrections (ADR 0012): `TotalRecordCount` is the real total (Jellyfin
  sends 0 without `limit`); with `includeItemTypes` the counts
  (`MovieCount`, `SeriesCount`, `EpisodeCount`, `AlbumCount`,
  `SongCount`, `ArtistCount`, `TrailerCount`, `ProgramCount`, and their
  sum as `ChildCount`) are per entry (Jellyfin's are the same for every
  entry, and `ChildCount` 0).
- `/Persons`: people credited on any item, by name (Jellyfin: database
  order), with `personTypes`, `excludePersonTypes` (people credited only
  as those are left out; Jellyfin's check is broken and excludes
  nothing), `appearsInItemId`, `searchTerm` (contains, ignoring case),
  favourites (`isFavorite` or `filters=IsFavorite`), `limit`; user data
  as asked. `TotalRecordCount` is the list's length.
- `/{name}`: the item with every field; a name not stored yet answers
  with the item it would be (Jellyfin creates it). Genre names with `-`
  are first looked up with `-` as `&`, `/`, `?`; Jellyfin stops there (an
  empty genre, a 404 music genre), we then use the name as written.

## Artists (`/Artists`, `/Artists/AlbumArtists`, `/Artists/{name}`)

`ArtistsController`, in `foxden_api::by_name_routes` (P8.4c), on the same
list machinery as genres: `MusicArtist` items (library folders and
by-name ones) whose clean name the visible items use as `Artist`
(`/Artists`) or `AlbumArtist` (`/Artists/AlbumArtists`) values;
`mediaTypes`, item kinds and `parentId` limit those items. Unlike the
genre lists, user data follows `enableUserData`, and `genres`,
`genreIds`, `studios`, `studioIds`, `tags`, `officialRatings`, `years`
and the user-data `filters` (likes, favourites, played) apply to the
artists themselves, as in Jellyfin; `person*` and `minCommunityRating`
are accepted and unused there too. `/Artists/{name}`: the artist with
exactly that name, a library folder before a by-name one, else the
by-name artist (unsaved if new). Library artists the caller may not see
are skipped (Jellyfin does not check).

## Years (`/Years`, `/Years/{year}`)

`YearsController`, ported in `foxden_api::years_routes` (P8.4d).
- `/Years`: the distinct production years (> 0) of the items under
  `parentId` (a non-folder: that item; default the user root, or the
  root for an API key), recursively unless `recursive=false`, filtered
  by `includeItemTypes`, `excludeItemTypes`, `mediaTypes` and the user's
  restrictions; as `Year` items (stored ones, else unsaved ones with the
  id `GetYear` would give: `<data>/metadata/Year/<year>`), ascending
  (descending with `sortOrder=Descending`; Jellyfin keeps them in item
  order unless sorted), paged. `TotalRecordCount` counts years (Jellyfin
  counts the items when there is a user; ADR 0012).
- `/Years/{year}`: that year with every field; 0 or below is 400 with the
  exception body, a non-number a binding 400.

## Filters (`/Items/Filters`, `/Items/Filters2`)

`FilterController`, ported in `foxden_api::filters_routes` (P8.4e).
- `/Items/Filters` (`QueryFiltersLegacy`): the years (ascending),
  genres, tags and official ratings (each once ignoring case, genres
  also ignoring diacritics; sorted) of the items below the parent
  (default the user root, or the root for an API key) that the user may
  see, of `includeItemTypes`/`mediaTypes`. All four empty arrays when the
  parent is not a folder or the only kind asked for is BoxSet, Playlist,
  Trailer or Program. Of names equal ignoring case Jellyfin keeps the
  first item's spelling; we keep the first in sort order (lower case
  first).
- `/Items/Filters2` (`QueryFilters`): `Genres` as `{Name, Id}` of the
  genre items (music genre items when the only kind asked for is a music
  kind) that the items under `parentId` use (recursive unless
  `recursive=false` under a plain folder; no parent: everything the user
  may see), by sort name; `Tags` always `[]`. The Live TV flags are
  accepted and unused (no Live TV yet).

## Search hints (`/Search/Hints`)

`SearchController` with `SearchEngine`, ported in `foxden_api::search_routes`
(P8.5a).
- `searchTerm` is required (missing: binding 400; blank: 400), trimmed and
  without diacritics; matches rank as `/Items?searchTerm=` (exact, word
  start, prefix, contains), then sort name.
- Kinds: everything but years, folders and libraries, including by-name
  items (people, genres, music genres, studios, artists without a library
  folder) unless `includePeople`/`includeGenres`/`includeStudios`/
  `includeArtists` is false or other kinds are asked for;
  `includeMedia=false` searches only the by-name kinds still wanted
  (Jellyfin's loop then keeps only genres, as each added kind makes the
  next look unasked; we keep all of them, ADR 0012). Asking for kinds
  drops `excludeItemTypes` and `mediaTypes`. By-name items are searched
  only without `parentId`. `includeItemTypes=MusicArtist` alone searches
  the artists credited by visible items.
- Paging: `startIndex`, `limit`; `TotalRecordCount` counts all matches
  (Jellyfin pages after its `limit`, so its total is at most `limit`, and
  a `startIndex` past it is a 500).
- Each hint: `Id` and `ItemId` (same), `Name`, `Type`, `MediaType`,
  numbers, `RunTimeTicks`, `ProductionYear`, `EndDate`, `IsFolder` (true
  only); `Series` for episodes and seasons, `Status` for series, artists
  and album artist for albums and songs, `Album`/`AlbumId` for songs in an
  album folder (else the tagged album name). `PrimaryImageTag` and
  `PrimaryImageAspectRatio` from the item's own poster;
  `ThumbImageTag`/`ThumbImageItemId` from its own thumb, else an
  episode's series', else the nearest ancestor's;
  `BackdropImageTag`/`BackdropImageItemId` from its own backdrop, else
  the nearest ancestor's (item ids in `N` form).

## Trailers, suggestions, movie recommendations

Ported in P8.5b.
- `GET /Trailers` (`foxden_api::items_routes`): `GET /Items` with the kinds
  set to `Trailer` (the request's `includeItemTypes` and `indexNumber` are
  not passed on, as in Jellyfin).
- `GET /Items/Suggestions` and the obsolete `/Users/{userId}/Suggestions`
  (`foxden_api::suggestions_routes`): random non-virtual items of `type` and
  `mediaType`, every field. Jellyfin ignores the caller when no `userId`
  is sent, so a restricted user would see everything; we apply the
  caller's restrictions (ADR 0012). `TotalRecordCount` is the page's
  length unless `enableTotalRecordCount=true`.
- `GET /Movies/Recommendations` (`foxden_api::movies_routes`): sources are
  the 7 most recently played movies, up to 10 random liked or favourite
  movies (and trailers, with `EnableExternalContentInSuggestions`) not
  among them, the directors of the 6 most recent, and all their people
  (Jellyfin's exclusion of directors never applies). Rows are taken in
  turns (recent, recent, liked, liked, director, actor) until
  `categoryLimit` (5) rows, each with up to `itemLimit` (8) items, then
  sorted by `RecommendationType`. "Similar" rows ignore their baseline in
  Jellyfin (the same first movies every time); ours are the first movies
  by sort name. Person rows list the person's movies (directed, for
  directors), once per IMDb id. `CategoryId`: the baseline's id, or the
  MD5 of the person's name.
- `GET /Items/{itemId}/Similar` and its five other paths (`/Movies`,
  `/Shows`, `/Trailers`, `/Albums`, `/Artists`; `foxden_api::
  similar_items_routes`, P15.8a): random items of the item's kind
  (movies and trailers: movies, plus trailers with
  `EnableExternalContentInSuggestions`) other than the item, having one
  of its genres and, when it has tags, one of its tags (Jellyfin 10.11
  matches on genres and tags only; the older people and studio scores
  are gone). An item without genres or tags matches every item of its
  kind. Episodes and by-name items other than artists answer an empty
  result; `excludeArtistIds` leaves out those artists' items;
  `TotalRecordCount` is the number returned. Jellyfin also groups movies
  by metadata key, which only folds versions of one movie together
  (they are one item here, ADR 0080).

## Instant mix (`/Songs/{itemId}/InstantMix`, ...)

Ported in P8.5c (`foxden_api::instant_mix_routes`, `MusicManager`).
- All eight routes follow the item's kind, not the path: a music genre
  gives its songs; a playlist, album or artist the songs sharing one of
  its genres; a song itself first, then the songs sharing its genres; any
  other folder the genres of its songs and its own; anything else an
  empty list. `/MusicGenres/{name}/InstantMix` uses the name as given (no
  slug reading); `/Artists/InstantMix` (obsolete) and
  `/MusicGenres/InstantMix` take the item from `id`.
- Up to 200 random songs the user may see. An item with no genre gets no
  genre filter in Jellyfin (empty `GenreIds`), so its mix is any 200
  songs; we keep that.
- `QueryResult(0, mix length, first limit)`: the total counts the whole
  mix, not the page. No user (API key): the item and songs unrestricted.

## Played marks (`/UserPlayedItems/{itemId}`)

Ported in P8.6a (`foxden_api::played_items_routes`); the obsolete
`/Users/{userId}/PlayedItems/{itemId}` forms are served too.
- `POST` (`BaseItem.MarkPlayed`, position reset): played, position 0,
  play count +1 when `datePlayed` is sent (legacy `yyyyMMddHHmmss` or
  ISO) and at least 1, last played date `datePlayed`, else the stored
  one, else now. `DELETE` (`MarkUnplayed`): count, position and date
  cleared; keys without stored data get no row (they read the same).
- A folder marks every non-folder item below it that the user may see,
  not itself: for `POST`, missing (virtual) episodes only for users with
  `DisplayMissingEpisodes`, and never an unaired one (premiere today or
  later, UTC; Jellyfin uses server local time). Collections and
  playlists follow their linked items in Jellyfin (P8.7).
- The response is `GetUserDataDto(item, user)` (no recursive count).
  404 for no user (an API key without `userId`), an item the user cannot
  see, or the empty id. The session's additional users are not marked
  yet (sessions, P14).

## Display preferences (`/DisplayPreferences/{displayPreferencesId}`)

Ported in P8.6b (`foxden_api::display_preferences_routes`, foxden-core
`DisplayPreferences`, table `display_preferences`).
- The id is a GUID in any .NET format, else the MD5 GUID of the text
  (`usersettings`); `Id` is sent hyphenated (`Guid.ToString()`).
  `client` is required (validation 400). Preferences are per user, id
  and client.
- `GET`: the stored values or the entity defaults (no sidebar, backdrop,
  horizontal, `SortName` ascending; `PrimaryImageHeight` and
  `PrimaryImageWidth` always 250, from the DTO's constructor, never
  stored). `CustomPrefs` holds
  `homesection<n>` (lowercase type), `chromecastVersion` (lowercase),
  `skipForwardLength`, `skipBackLength`, `enableNextVideoInfoOverlay`
  (`True`/`False`, `False` before any update), `tvhome` and
  `dashboardTheme` (null before any update), then the stored custom
  preferences that do not clash. Jellyfin writes empty rows on every
  `GET` (and a new item row each time, as it stores them under the empty
  id); we write nothing.
- `POST` (204): every value comes from the body. Missing named
  preferences take the update defaults (Chromecast stable, overlay on,
  10 s back, 30 s forward, theme and TV home `""`); `homesection<n>`
  keys (any case) whose value names no section take the default for
  position `n`; `landing-*` values naming no view are dropped; the rest
  replace the stored custom preferences. Enum values parse like
  `Enum.TryParse` (any case or a defined number). Malformed numbers,
  booleans, Chromecast versions or section keys are 400 (Jellyfin: 400
  for the Chromecast version, 500 otherwise); a negative section number
  is `None` (Jellyfin: 500). Home sections are replaced; Jellyfin's EF
  update adds the new ones beside the old.
- No user (an API key without `userId`) or an unknown user: `GET` gives
  the defaults and `POST` stores nothing (Jellyfin keeps rows for them).

## Playback reports (`/Sessions/Playing*`, `/PlayingItems/*`)

Ported in P8.6c as far as they change user data
(`foxden_api::playback_report_routes`, `foxden_core::ResumeSettings`), on the
session in P14.2a1 (`foxden_api::session_playback`); all answer 204. The
obsolete `/Users/{userId}/PlayingItems/...` forms are served and, as in
Jellyfin, ignore the route's user (their query parameters fill the
report: `playMethod` defaults to `Transcode`, `repeatMode` to
`RepeatNone`, `canSeek`, `isPaused`, `isMuted` to false).
- Every report finds the caller's session (`GetSession`: started if
  needed), and changes the data of the session's user and its additional
  users (none for an API key), for items each may see. A `Transcode`
  play method without a transcoding job (or open HLS playback) of its
  play session becomes `DirectPlay` (`ValidatePlayMethod`).
- Start and progress (`UpdateNowPlayingItem`): `NowPlayingItem` is the
  item's DTO with every field but `CanDelete`, `CanDownload`,
  `ChildCount`, `CustomRating`, `DateLastMediaAdded`,
  `DateLastRefreshed`, `DateLastSaved`, `DisplayPreferencesId`, `Etag`,
  `ItemCounts`, `MediaSourceCount`, `MediaStreams`, `MediaSources`,
  `People`, `PlayAccess`, `ProductionLocations`, `RecursiveItemCount`,
  `RemoteTrailers`, `SeasonUserData`, `Settings`, `SortName`, `Tags`,
  `ExtraIds`, no user data; when `MediaSourceId` (default: the item id,
  `N`) is the item's own source, its `MediaStreams` and run time are
  the source's. A report of the item already playing keeps the DTO; a
  report carrying `Item` uses that. `PlayState` takes the report's
  values (`MediaSourceId` normalized), `PlaylistItemId` is replaced,
  `NowPlayingQueue` replaced when non-empty and different (with
  `NowPlayingQueueFullItems`: every field, no user data; of the first
  100 distinct items, those the session's user may see, none for a session
  without a user: Jellyfin builds every id sent, unchecked),
  `LastPlaybackCheckIn` and `LastActivityDate` are now,
  `LastPausedDate` is set when a pause begins and cleared when playing,
  `TranscodingInfo` cleared unless transcoding. The session list
  listener gets `PlaybackStart`/`PlaybackProgress` (forced).
- Stop: a negative position is 400 after the session is found;
  `NowPlayingQueue` replaced if sent, `PlaylistItemId` replaced, then
  `NowPlayingItem` and `TranscodingInfo` cleared and `PlayState` reset;
  `PlaybackStopped` (forced) follows.
- Played by end credits (ADR 0027, P14.2c, switch `PlayedByEndCredits`):
  a stop report (not failed) of a video at a position at or past the
  first ending chapter after the middle of the run time sets `Played`
  and a 0 position, as `UpdatePlayState` does past `MaxResumePct`. A
  chapter is an ending when the first word of its name is `ending`,
  `ed`/`ed<number>`, `closing`, `outro` or `credits` (any case,
  punctuation ignored), any word is `credits`, or it contains
  `エンディング` (`foxden_core::is_ending_name`). Progress reports keep
  Jellyfin's rule. No media segments yet; an `Outro` segment will count
  the same way.
- Automatic progress (`SessionInfo.StartAutomaticProgress`, P14.2a2):
  each start or progress report restarts a one-second clock on the
  session; every tick moves the reported position on by one second
  (from 0 if none or negative) unless paused or the new position would
  reach the playing item's run time, and applies it as an automated
  progress report: `NowPlayingItem` (the one the report set),
  `PlayState`, `LastActivityDate` change but not `LastPlaybackCheckIn`,
  no user data is saved, the play session's transcoding job is pinged,
  and session list subscribers get a list only when due. A stop report
  or the session's end stops the clock.
- Idle playback (`CheckForIdlePlayback`): every 5 minutes, sessions
  playing with no check-in for more than 5 minutes are stopped as by a
  stop report (their item, media source and position; user data as for
  a stop at that position).
- `POST /Sessions/Viewing?sessionId=&itemId=` (`ReportViewing`): the named
  session, else the caller's, gets `NowViewingItem` (the `GetItemInfo`
  DTO, no media source). A missing `itemId` is 400; a malformed or
  unknown one is 400 (Jellyfin: 500 and 400); an unknown session 404.
  Any session may be named, as in Jellyfin.

## Scheduled tasks (`/ScheduledTasks`)

P14.3a (`foxden_api::task_manager`, `task_worker`, `task_trigger_dto`,
`scheduled_tasks_routes`; the timing in `foxden_core::TaskTrigger`); administrators only.
- Task ids are Jellyfin's: the MD5 (UTF-16, `N`) of the .NET task type's
  full name, so "Scan Media Library" is `7738148ffcd07979c7ceb148e06b3aed`
  (`RefreshMediaLibraryTask`, key `RefreshLibrary`, category `Library`,
  every 12 hours by default). Names, descriptions and categories are
  localized in the server's `UICulture`.
- Triggers are kept in `<config>/ScheduledTasks/<id D>.js`
  (`TaskTriggerInfo[]`; the task's defaults until saved), the last
  result in `<data>/ScheduledTasks/<id D>.js` (`TaskResult`). Daily and
  weekly times are server local time; an interval trigger fires an hour
  after start for a task never run, else the interval after the latest
  of the last end, its own last firing and a minute from now (at most 7
  days ahead); a startup trigger 3 seconds after start. A trigger fires
  only enabled tasks and queues them: a task asked to run while it runs
  runs once more afterwards.
- `GET ?isHidden=&isEnabled=` lists `TaskInfo` by name; `GET /{taskId}`
  (id in any case, 404 for none). `POST /Running/{taskId}` runs it now
  (204, nothing when it runs already); `DELETE /Running/{taskId}`
  cancels it, 500 when it does not run (Jellyfin's
  `InvalidOperationException`). `POST /{taskId}/Triggers` replaces the
  triggers; one missing what its type needs (`TimeOfDayTicks`,
  `DayOfWeek`, `IntervalTicks`) is 400 and nothing is saved (Jellyfin
  saves first and then fails). `MaxRuntimeTicks` cancels a run after
  that long.
- Over the WebSocket (P14.3b1): `ScheduledTasksInfoStart` (data
  `"<delay ms>,<interval ms>"`, any authenticated socket, as in
  Jellyfin) subscribes to `ScheduledTasksInfo` messages (the tasks that
  are not hidden, by name, `TaskInfo` as `GET /ScheduledTasks` gives
  it, the empty `MessageId`), sent to all subscribers when a task starts
  or ends and on its progress to those whose interval has passed;
  `ScheduledTasksInfoStop` ends it. A run's end sends
  `ScheduledTaskEnded` (its `TaskResult`, a new `MessageId`) to every
  session an administrator is in.
- Maintenance tasks (P14.3c1; category `Maintenance`, Jellyfin's ids):
  "Clean Transcode Directory" (`DeleteTranscodeFiles`, at startup and
  daily: transcode files older than a day), "Clean Cache Directory"
  (`DeleteCacheFiles`, daily: cache files older than 30 days; Jellyfin's
  sweep of `<temp>/jellyfin` is left out, since Foxden never writes there
  and a local user could plant a link by that name), "Clean Log Directory"
  (`CleanLogFiles`, daily: log files older than `LogFileRetentionDays`,
  never the logger's own `log_*`/`log.*` files; its description names
  the days), "Clean Activity Log" (`CleanActivityLog`, no default
  trigger: entries older than `ActivityLogRetentionDays`; fails without
  the setting, as in Jellyfin). Files that cannot be deleted are logged
  and skipped; the transcode and cache cleanups remove empty folders
  below their root afterwards.
- Post-scan tasks (Jellyfin's `ILibraryPostScanTask`, not scheduled tasks
  there) are hidden tasks here, queued each time a full scan finishes
  without error, whatever started it: the splashscreen
  (`SplashscreenPostScanTask`'s id, key `Splashscreen`, name
  `Splashscreen`, category `Library`, no triggers). They show under
  `GET /ScheduledTasks?isHidden=true` (or no filter) and can be run by
  id; the dashboard asks with `isHidden=false` and never sees them.
- "Scan Media Library" runs a full scan through the scan coordinator
  (which no longer has an interval of its own); its progress is the
  share of the scan's libraries done. Cancelling ends the task as
  `Cancelled` while the scan finishes in the background.

## Activity log (`/System/ActivityLog/Entries`)

P14.3b2 (foxden-db `activity_log`, foxden-api `activity_log`,
`activity_log_routes`, `activity_log_listener`).
- Entries as Jellyfin's `ActivityLog`: name, overview, short overview,
  type, user id (the empty id for none; no foreign key, so entries
  outlive their user), item id (text), date (UTC, now), severity (a
  `LogLevel` name).
- `GET ?startIndex=&limit=&minDate=&hasUserId=` (administrators):
  `ActivityLogEntryQueryResult`, newest first (ties: the later entry
  first), 100 by default; `hasUserId` keeps entries with (true) or
  without (false) a user. `StartIndex` echoes the request (0 by
  default). `UserPrimaryImageTag` is never set, as in Jellyfin.
- `ActivityLogEntryStart` (`"<delay ms>,<interval ms>"`): administrators
  and API keys only (others are refused and logged, Jellyfin's
  `AuthenticationException`). Every new entry sends `{"Data":[],
  "MessageId":"000...0","MessageType":"ActivityLogEntry"}` to every
  subscriber: Jellyfin sends an empty list as a cue to read the log
  again. `ActivityLogEntryStop` ends it.
- Entries written (P14.3b3, `foxden_api::activity_entries`; names from the
  `UICulture`'s phrases, `{0}`… filled in):
  - `SessionStarted`/`SessionEnded` ("{user} is online from {device}" /
    "has disconnected from"), short overview "IP address: {address}",
    only for sessions with a user; ends from logouts, revoked devices and
    closed sockets.
  - `AuthenticationSucceeded` ("{user} successfully authenticated", IP
    address) for each login opening a session (by name, by id, Quick
    Connect); `AuthenticationFailed` ("Failed login attempt from
    {name tried}", `Error`, no user, IP address) for a wrong name or
    password at a login (not for a disabled user or a password check);
    `UserLockedOut` (`Error`) when a wrong password disables the account.
  - `VideoPlayback`/`AudioPlayback`/`Playback` ("{user} is playing
    {[artist - ][series - ]name} on {device}", the item id) for starts,
    `VideoPlaybackStopped`/`AudioPlaybackStopped` ("has finished
    playing") for stops of audio and video only; the session's primary
    user only; none without a user, without the item playing, or for
    theme songs and videos. A stop names the reported item or, when it
    is the one playing, the session's.
  - `TaskFailed` ("{task} failed", `Error`, the error as overview,
    "Running time: 1 minute and 5 seconds" as short overview; failures
    only).
  - `UserCreated`, `UserDeleted` (no user id), `UserPasswordChanged`
    (also for a reset and a new user's first password).

## Remote control (`/Sessions/{sessionId}/...`)

P14.2a3a (`foxden_api::session_control_routes`, `remote_control`). Each
route first finds the caller's session (`GetSession`), then the target
by id (ordinal; 404 when gone). `AssertCanControl` checks nothing else:
any authenticated caller may control any session, as in Jellyfin. The
message goes to the target's open socket that received data last; a
session without one gets nothing (still 204). Messages are
`{"Data":...,"MessageId":"<new>","MessageType":...}`.
- `Playing?playCommand=&itemIds=&startPositionTicks=&mediaSourceId=
  &audioStreamIndex=&subtitleStreamIndex=&startIndex=` (P14.2a3b,
  `foxden_api::play_command`): `Play` with a `PlayRequest`. `playCommand` is
  required (400 when missing or unknown); malformed ids in `itemIds`
  drop out, unknown ones too. The ids are expanded for the target
  session's user (none for an API key): genres (non-music kinds), music
  genres (music kinds), studios, people, artists and years to their
  tagged items; folders to the items below; both non-folder,
  non-virtual, by sort name, within the user's access; other items as
  they are, unchecked (as in Jellyfin). `PlayInstantMix` sends each
  item's instant mix and `PlayShuffle` the shuffled items, both as
  `PlayNow`. Any item for a user without `EnableMediaPlayback` is 400.
  A single episode for a user with `EnableNextEpisodeAutoPlay` becomes
  that series' episodes from it on, in `Series.GetEpisodes` order
  (season by season; a series without seasons lists none, so the
  episode stays alone), missing ones left out. `ControllingUserId` is
  the caller's user when it has one.
- `Playing/{command}?seekPositionTicks=&controllingUserId=`:
  `Playstate` with `PlaystateRequest`; `ControllingUserId` is the
  caller's user (`N`) when it has one, else the query's value.
- `Command/{command}` and `System/{command}`: `GeneralCommand`
  `{"Arguments":{},"ControllingUserId":<caller's user or empty>,"Name"}`.
  `Command` (body `GeneralCommand`): the body's command, with the
  caller's user. Unknown command names are 400.
- `Message` (body `MessageCommand`): `Text` is required (400); a blank
  `Header` becomes `Message from Server`. Sent as `GeneralCommand`
  `DisplayMessage` with `Arguments` `Header`, `Text` and `TimeoutMs`
  (text, when given) and the empty `ControllingUserId`.
- `InactiveSessionThreshold` (minutes, 0 = off): every minute, a playing
  session paused for longer gets `Playstate` `Stop` with its position as
  `SeekPositionTicks` and, as controlling user, its own user (`N`) or,
  for an API key, the empty id in `D` form
  (`00000000-0000-0000-0000-000000000000`).
- Start: play count +1, last played now, played only for items with a
  played state and no resume (songs; a video starts unplayed).
- Progress with a position: `UpdatePlayState` (below). Audio and
  subtitle indexes are kept only when the user remembers them, else
  cleared. Reports without a position still save.
- Stopped: `Failed` changes nothing; no position counts a full play
  (play count +1, played, position 0); a negative position is 400
  (`ArgumentOutOfRangeException`).
- `UpdatePlayState` with the server's `MinResumePct` (5),
  `MaxResumePct` (90), `MinResumeDurationSeconds` (300),
  `MinAudiobookResume`/`MaxAudiobookResume` (5 minutes): no runtime →
  played; under the minimum share → position 0; over the maximum share,
  within a second of the end, or shorter than the minimum duration →
  played, position 0; audio books by minutes in and left; books keep
  any position. Items without a played state never become played;
  items without resume (songs, samples, theme videos, trailer extras)
  keep no position. A negative progress position is stored as 0
  (Jellyfin stores it).
- Jellyfin applies reports to any item id; we apply them only to items
  the user may see (others are ignored, still 204).
- `/Sessions/Playing/Ping` needs `playSessionId` (validation 400) and
  otherwise does nothing yet.

## Live TV and channels (`/LiveTv`, `/Channels`, ADR 0030)

P14.5 (`foxden_api::live_tv_routes`, `live_tv_setup_routes`,
`channels_routes`): answers of a Jellyfin with only its built-in service
(`Emby`), no tuner types, no guide providers and no channel plugins. Auth
as Jellyfin's attributes: reads `LiveTvAccess` (a user permission, on by
default), timer and recording changes `LiveTvManagement` (a permission of
its own, off by default even for administrators), tuner and provider
setup administrators, the two stream routes anonymous, Channels any user.
Query parameters other than `startIndex` are accepted and not checked.
- `Info`: `{"EnabledUsers":[],"IsEnabled":true,"Services":[{"Name":"Emby",
  "Status":"Ok","Tuners":[],...}]}` (Jellyfin calls Live TV enabled when a
  service exists, and enables it for no user without a tuner).
- Empty `{"Items":[],"StartIndex":n,"TotalRecordCount":0}` lists:
  `Channels`, `Recordings`, `Programs` (GET, and POST with its
  `StartIndex`), `Programs/Recommended` (with `startIndex`), and
  `Recordings/Series`, `Recordings/Groups`, `Recordings/Folders`, `Timers`,
  `SeriesTimers` (`StartIndex` 0); `TunerHosts/Types`, `Tuners/Discover`
  (and `Discvover`) `[]` (Jellyfin lists HDHomeRun and M3U types; we have
  none).
- Single items: `Channels/{id}` and `Recordings/{id}` 404 (Jellyfin looks
  any library item up through them; we do not), `Recordings/Groups/{id}`
  404, `Programs/{id}` 400 (Jellyfin's DTO service rejects the missing
  program), `Timers/{id}` 204 (a null timer), `SeriesTimers/{id}` 404;
  malformed GUIDs are MVC's 400.
- `Timers/Defaults`: the built-in service's new series timer (paddings
  from the `livetv` configuration, every day, `Daily`, record any time,
  new only, skip episodes in the library, id MD5 of `emby4`); with a
  `programId`, 400. `GuideInfo`: now to now plus `GuideDays` (1–14, 7 by
  default). `ListingProviders/Default`: `new ListingsProviderInfo()`.
- Refused: `POST TunerHosts` and `POST ListingProviders` 404 (no such
  type, `ResourceNotFoundException`), `ListingProviders/Lineups` 404,
  `POST Timers` and `POST SeriesTimers` 400 (no program to record),
  `POST Timers/{id}`, `POST SeriesTimers/{id}`, `DELETE Timers/{id}`,
  `DELETE SeriesTimers/{id}` 404, `DELETE Recordings/{id}` 404 (Jellyfin
  deletes any library item by this id), `ChannelMappingOptions` and `POST
  ChannelMappings` 404 (Jellyfin's `First()` fails, 500),
  `ListingProviders/SchedulesDirect/Countries` 404 (Jellyfin relays
  Schedules Direct; we make no outside call), `LiveRecordings/{id}/stream`
  and `LiveStreamFiles/{id}/stream.{container}` 404 (an invalid container
  400 first).
- `Tuners/{tunerId}/Reset`: 400 unless the id starts with the MD5 of
  `Jellyfin.LiveTv.DefaultLiveTvService` (`ArgumentException`), 500 when
  nothing follows `_`, else 204 (the built-in reset does nothing).
- `DELETE TunerHosts?id=` and `DELETE ListingProviders?id=` remove the
  entries with that `Id` (ignoring case; both missing count as equal)
  from the stored `livetv` configuration, 204.
- `/Channels`, `/Channels/Items/Latest`: empty lists; `/Channels/Features`
  `[]`; `/Channels/{id}/Features` and `/Items` 400 (no channel; Jellyfin's
  provider lookup throws `ArgumentNullException`).

## Media segments (`/MediaSegments/{itemId}`, ADR 0031)

P15.1 (`foxden_api::media_segments_routes`, `foxden_core::chapter_segments`),
extension switch `ChapterSegments` (off: always empty, as Jellyfin
without a segment plugin). `[Authorize]`; 404 for an item the caller
cannot see (MVC 400 for a malformed id). The answer is
`{"Items":[...],"StartIndex":0,"TotalRecordCount":n}` with
`MediaSegmentDto`s (`Id` the MD5 of item id, type and start, so stable;
`ItemId`, `Type`, `StartTicks`, `EndTicks`) in start order.
`includeSegmentTypes` filters (repeated keys or commas; unknown names
ignored). Segments come from chapter names:
- Intro: the first word `opening`, `intro` or `op` with an optional
  number ("Opening Credits" included), or "オープニング".
- Outro: ADR 0027's ending names ("ED", "Ending", "Closing", "Outro",
  "Credits", "End Credits", "エンディング").
- Recap: first word `recap` or `previously`. Preview: first word
  `preview`, "Next Episode"/"Next Time", a name ending in `preview`, or
  "予告".
- Intros and recaps count only when they start in the first half of the
  run time, outros and previews only in the second half; none without a
  run time. A segment ends where the next chapter starts (or at the run
  time); neighbouring chapters of one kind join into one segment.
- A library whose `DisabledMediaSegmentProviders` lists the provider id
  (MD5 of "chapter names", any case) gets none.
- P15.2 (`foxden_api::segment_detection`, `foxden_media::season_segments`),
  extension switch `AudioSegments`: stored rows of the provider "Audio
  Fingerprint" (id the MD5 of "audio fingerprint"; a library listing it
  gets none) add an Intro and an Outro per episode, except for a type
  chapter names already gave. Same ids (MD5 of item, type and start).
- "Media Segment Scan" is Jellyfin's own task (id of
  `MediaSegmentExtractionTask`, key `TaskExtractMediaSegments`, Library,
  every 12 hours), visible, and also queued after every full scan like
  the post-scan tasks. It fingerprints the first and last quarter (at
  most 10 minutes each) of every episode file of a season with an
  episode new or changed (`date_modified`) since the season was last
  analysed (`segment_analysis`; fingerprints kept per episode in
  `episode_fingerprints`, so only new or changed files are decoded),
  compares the season, and rewrites the
  provider's rows of each episode only when they differ. An episode
  without a run time or readable audio gets none; a season of one
  episode gets none until another arrives.

## Admin leftovers (P14.4c)

- `POST /Sessions/{sessionId}/Viewing?itemType=&itemId=&itemName=`
  (`DisplayContent`): a `GeneralCommand` `DisplayContent` with arguments
  `ItemId`, `ItemName` and `ItemType` (the `BaseItemKind` in its own
  spelling, read ignoring case; an unknown kind or a missing argument is
  400), `ControllingUserId` the caller's user.
- `GET /web/ConfigurationPages?enableInMainMenu=` (administrators): `[]`,
  as no plugins run; `GET /web/ConfigurationPage?name=` (anonymous) 404.
  These two match in any case even though `/web/` files do not: the
  path rewrite only ever matches API templates.
- `POST /ClientLog/Document` (`[Authorize]`, any content type): the body
  saved in the log folder as
  `upload_<client>_<version>_<yyyyMMddHHmmss>_<guid N>.log` (client and
  version from the authorization, each cut to the part after its last
  `/`, `unknown-client`/`unknown-version` when missing or `.`/`..`; an API
  key's version is `apikey`), answered `{"FileName": ...}`; 403 (bare)
  when `AllowClientLogUpload` is off, 413 with the negotiated string
  "Payload must be less than 1000000 bytes" above 1 000 000 bytes
  (Jellyfin formats the number with group separators). With the log
  archive these files are archived like any other log. Uploads together
  keep to 100 MiB: past it the oldest are deleted (Jellyfin keeps them
  until the log cleanup task).
- `POST /Users/ForgotPassword` (anonymous, `ForgotPasswordDto`): Jellyfin's
  `DefaultPasswordResetProvider`. For a user found by name (ignoring
  case) and a request from the local network, a PIN is written to
  `<data>/passwordreset<md5 of the upper-cased name, N>.json`, valid 30
  minutes; a remote request is only logged. **Ours (audit, 2026-12-25):**
  the file is mode 0600 on Unix; an address the login throttle holds back
  gets its `429` here too (asking counts as no failure); a name longer
  than 1024 bytes is answered as an unknown name without a lookup (the
  `PinFile` named is that of its first 1024 bytes); the remote request's
  warning is logged at most once a minute per address (by its /64). **Deviation (outside review,
  2026-12-24):** the PIN is 16 random bytes, `A1B2C3D4-...` (four groups
  of eight hex digits); Jellyfin's is four bytes, `A1-B2-C3-D4`. Clients
  take it as typed text. The answer is always
  `{"Action": "PinCode", "PinExpirationDate", "PinFile"}`, so it reveals
  nothing about the name. `PinFile` is the full path for the local
  network, the file name alone for a remote request (Jellyfin names the
  data folder to anyone).
- `POST /Users/ForgotPassword/Pin` (anonymous): every unexpired reset
  file whose PIN matches (dashes and case ignored) sets its user's password to the
  PIN as entered and is deleted; expired files are deleted. No match is
  404. **Deviation (M1 review, C):** wrong PINs count against the address
  like failed logins (429 with `Retry-After` after three); Jellyfin
  allows unlimited guesses of the 32-bit PIN. Ours is 128 random bits,
  so guesses from many addresses get nowhere either (a global count that
  cancelled every reset after 100 wrong PINs was dropped: it only let
  anyone cancel others' resets; audit, 2026-12-25). Unreadable reset files are
  skipped with a warning (Jellyfin fails the request). Ours deletes the
  file before changing the password and fails (500) when it cannot, so
  a PIN works once (Jellyfin ignores a failed delete), and signs the
  user's devices out, as a password change does.

## Backups (`/Backup`, administrators, ADR 0029)

P14.4d1 (`foxden_api::backup_routes`, `backup_archive`; foxden-db `TableExport`).
- `POST /Backup/Create` (`BackupOptionsDto`, body optional: all false):
  `<data>/backups/jellyfin-backup-<local yyyyMMddHHmmss>.zip`, refused
  (500) with less than 5 GiB free there. Entries: `Database/<table>.copy`
  (each table as `COPY ... TO STDOUT` text, all from one repeatable-read
  read-only snapshot; only with `Database`), `Config/...` (the whole
  configuration folder), `Data/...` (the internal data folder without
  `backups/`, and without the subtitle cache unless `Subtitles`),
  `Metadata/...` (with `Metadata`), then `manifest.json`: Jellyfin's
  `ServerVersion`, `BackupEngineVersion` (`rs-1`), `DateCreated`,
  `DatabaseTables` (our table names, none without `Database`), `Options`,
  plus `Migrations` (the applied migration versions). Files ending in
  `.tmp` or `.partial` are skipped. The zip is written beside its name and
  renamed; a failed backup leaves nothing. Answers the
  `BackupManifestDto` with `Path`.
- `GET /Backup`: every `*.zip` in the folder whose manifest reads (ours
  or Jellyfin's); others are logged and skipped.
- `GET /Backup/Manifest?path=`: only the file name of `path` counts
  (inside the backup folder); 404 when there is no such file, 204 when it
  has no readable manifest.
- `POST /Backup/Restore` (`BackupRestoreRequestDto`, P14.4d2): only the
  file name of `ArchiveFileName` counts; 404 when missing; 400 when it has
  no manifest, another `BackupEngineVersion` (Jellyfin's archives) or other
  `Migrations` than this server's (Jellyfin checks at start and fails
  then). Otherwise 204: the name goes to `<data>/backups/.restore-pending`
  and the server restarts. The next start, right after connecting to the
  database and before anything runs, takes the record (removing it, so a
  failing restore is not retried), writes `Config/`, `Data/` and
  `Metadata/` entries over the folders (entries with unsafe names are
  skipped; files not in the archive stay), then, if the archive has the
  database, empties every table and refills each from its `.copy` file
  with referenced tables first, moves identity and serial sequences past
  the restored rows and commits, all in one transaction; the
  configuration is read again afterwards. A failed restore is logged and
  the server starts with what it has.

## Playlists (`/Playlists`, `/Playlists/{playlistId}`, `/Users`)

Ported in P8.7b (`foxden_api::playlist_routes`, `playlist_items`; storage
ADR 0016).
- Playlist files (P23.4f, `PlaylistResolver` and
  `PlaylistItemsProvider`): an `.m3u` or `.m3u8` file in a music or
  mixed library is a `Playlist` named after the file (media type
  Audio), a child of the nearest folder, artist or album item above it
  (else of the library), open to every user and owned by no one
  (`OwnerUserId` empty). After each scan its entries become its
  children in the file's order: lines that are not empty or `#` tags,
  relative ones from the file's folder, kept when the file exists in a
  library of a known type (not collections or untyped libraries, as in
  Jellyfin) and is one of its media items. `.pls`, `.wpl`, `.zpl` and
  `[playlist]` folders are not read. Edits through the API last until
  the next scan; the file is never written.
- A playlist is an item under the playlists folder (Jellyfin's
  `DataPath/playlists`, `<program data>/data/playlists`, made on first
  use, kind `PlaylistsFolder`, named "Playlists"); its path is
  `<folder>/<valid file name>` with `1` appended while taken, so ids
  match Jellyfin's.
- Create (`POST /Playlists`): the query's `name`, `ids`, `userId`,
  `mediaType` win over the body (`CreatePlaylistDto`, may be empty);
  `userId` for another user needs an administrator (403). No name: 400
  (Jellyfin: `GetValidFilename(null)`). Without a media type: the first
  item's, audio for artists, albums and music genres, video for genres,
  a folder's first playable item's; audio otherwise; an unknown id is
  400. Items are added as described under playlist items. Answers
  `{"Id": "<N>"}`.
- Visibility (`GetPlaylistForUser`): open access, the owner or a share;
  else 404 with the JSON string "Playlist not found". Editing (update,
  removing shares) needs the owner or a share with `CanEdit`, listing
  and adding shares the owner; else a bare 403.
- `GET /Playlists/{id}`: `OpenAccess`, `Shares` (in the order added) and
  `ItemIds` of the children that still exist.
- `POST /Playlists/{id}` (204): `Ids` replace the items (added as on
  create), `Name`, `Users`, `IsPublic` replace when sent.
- `GET .../Users/{userId}`: the owner always gets
  `{"UserId": <owner>, "CanEdit": true}` whoever was asked about
  (Jellyfin); others see a share if they may edit or ask about
  themselves, else 403; no share: 404 "User permissions not found".
- `POST .../Users/{userId}` (owner, 204) moves the user's share to the
  end with `CanEdit` (false when not sent). Jellyfin looks the playlist
  up for the target user and fails (500) unless they can already see
  it; we share with any existing user and answer 400 for unknown ones.
  Shares in create and update bodies naming unknown users are dropped.

## Playlist items (`/Playlists/{playlistId}/Items`)

Ported in P8.7c (`foxden_api::playlist_item_routes`).
- `GET`: the children that exist and the user may see, in order, as
  `QueryResult(startIndex, all such children, page)`, each DTO with
  `PlaylistItemId` = the item id (10.11 entry ids are item ids). Jellyfin
  takes any `userId` without checks; another user's view needs an
  administrator here (403), as elsewhere.
- `POST ?ids=&userId=` (owner or editor, 204): each id expands (music
  genre → its songs, music artist → their songs, both by album artist,
  album, sort name; a folder → its songs and videos by sort name;
  otherwise the item), keeping items the user may see that can be in a
  playlist (audio, audio books, videos) and not already in it; appended
  in order; `DateLastMediaAdded` set when any was added.
- `DELETE ?entryIds=` (owner or editor, or an API key without checks;
  204): removes those entries (any GUID form here; Jellyfin compares the
  `N` strings). An API key naming no playlist: bare 404.
- `POST .../Items/{itemId}/Move/{newIndex}` (owner or editor, 204):
  `newIndex` counts the items the caller may see; the entry goes after
  the visible item before that position (index 0: before the first
  visible item, `DetermineAdjustedIndex`), nothing happens when it is
  already there, and an index past the end appends (Jellyfin: 500; a
  negative index counts as 0). A bad `newIndex` is a validation 400.

## Collections (`/Collections`)

Ported in P8.7d (`foxden_api::collection_routes`,
`foxden_library::collections_library`; ADR 0016). All three need the
`CollectionManagement` policy: the `EnableCollectionManagement`
permission (administrators too) or an API key.
- The first collection makes the Collections library: a `boxsets`
  library named "Collections" (numbered if taken) whose media folder is
  `<program data>/data/collections`, realtime monitoring off; it is a
  row with its folder items, never walked by scans, and scans never
  remove `BoxSet` items.
- `POST /Collections?name=&ids=&isLocked=`: a `BoxSet` at
  `<collections>/<valid name> [boxset]` under the library, locked if
  asked, with the items appended; answers `{"Id": ...}`. No name: 400
  (Jellyfin: 500); a malformed id: 400 (Jellyfin: 500). Jellyfin makes
  the collection before it finds an unknown id (400) and replaces an
  existing collection of the same name (losing its items); we check the
  ids first and add to the existing collection.
- `POST`/`DELETE /Collections/{collectionId}/Items?ids=` (204): not a
  box set is 400 (`ArgumentException`); `ids` is required (validation
  400); adding needs every id to name an item (400) and skips items
  already in it; removing ignores ids not in it. Adding gives the
  collection its items' least restrictive rating
  (`UpdateRatingToItems`).
- Automatic collections (P23.4a, `CollectionPostScanTask`): after
  scans, the movies of libraries with `AutomaticallyAddToCollection`
  are grouped by collection name (NFO `<set>`, kept in the item's data
  as Jellyfin's `TmdbCollectionName`; the importer keeps it too). Each
  group is added to the box set of that name, or to a new one when it
  has at least two movies; movies are never taken out.

## Playlists and collections in item lists

P8.7e1 (`foxden_db::ContentRestrictions`, `foxden_api::items_routes`).
- Every query made for a user shows a playlist only when it is open,
  theirs or shared with them, and a collection only when none of its
  items is in a library or one is in a library the user may see
  (`Playlist.IsVisible`, `BoxSet.IsVisible`; users with all libraries
  see every collection). Collections also need the Collections library
  among the user's libraries, as any library item.
- `/Items?parentId=<playlist>` lists the playable items the user may
  see in playlist order (a requested sort wins; paging applies after
  ordering); `parentId=<collection>` lists its items by the
  collection's `DisplayOrder` unless the request sorts (P35:
  `BoxSet.Sort`; an `ItemSortBy` name in exact case, a missing or
  unknown one is `PremiereDate`, `Default` the order they were added
  in). Jellyfin re-sorts a collection by its `DisplayOrder` even when
  the request sorts; we keep the request's.
- A collection's DTO carries its `DisplayOrder` (a new one's is
  `PremiereDate`, Jellyfin's `BoxSet` default; migration 0050 gave
  existing ones that); `POST /Items/{id}` stores the one sent, absent as
  none, as for a series.
- P8.7e2: the playlists folder is among a user's views (`/UserViews`,
  as the user root's virtual child) when the user may see a playlist in
  it; it is sent as `ManualPlaylistsFolder` with collection type
  `playlists`, and `/Items?parentId=` it lists the playlists. Playlist
  and collection DTOs count their linked items the user may see:
  `RecursiveItemCount`, `UnplayedItemCount` and played state (playlists
  only of videos have one; collections always), and `ChildCount` (a
  playlist's always, `LinkedChildren.Length` in Jellyfin, which also
  counts items the user can't see or that are gone). Played marks on a
  playlist or collection mark its linked items; a series inside a
  collection is marked itself, not its episodes (Jellyfin flattens).
- P8.7e3: `collapseBoxSetItems` (`CollapseItemsWithinBoxSets`): only
  with a user (`PostFilterAndSort`), only for the kinds the server
  groups (`EnableGroupingMoviesIntoCollections`,
  `EnableGroupingShowsIntoCollections`, both off by default, so the
  parameter alone changes nothing); never inside collections, seasons,
  albums or artists, for id lists or searches, or with the filters
  `AllowBoxSetCollapsing` refuses (favourite, played, resumable, folder,
  locked, genre, tag, studio, person, year, official rating and the
  has-... filters; filters we accept without storing, such as `isHd`,
  can't refuse it). Movies and series in the user's collections are
  replaced by the collections, each once; then the list is re-sorted by
  sort name when that is the sort (other sorts keep the query's order)
  and paged. Adding items to a collection gives it their least
  restrictive official rating (`UpdateRatingToItems`) and its score.

## Image fields in item DTOs

P9.1b (`foxden_api::image_tags`).
- A tag is the MD5 (UTF-16, as .NET `GetMD5`) of the item's path
  followed by the image file's write time in .NET ticks, `N` format
  (`ImageProcessor.GetImageCacheTag`). File times are kept to
  microseconds (PostgreSQL), so a tag differs from Jellyfin's for the
  same file; tags only need to change when the file does.
- `BackdropImageTags` when backdrops are enabled (up to the type limit),
  `ImageTags` (one per single-image type, those enabled) when images
  are; `ImageBlurHashes` by type then tag. `SeriesPrimaryImageTag`
  (episodes, seasons) and `AlbumPrimaryImageTag` (songs) are sent even
  with images off, as in Jellyfin.
- Inherited (`AddInheritedImages`): when the item may inherit (folders,
  seasons, albums, songs, videos) and lacks a logo or thumb, the display
  parents are walked (an episode's season, a season's series, else the
  parent or an extra's owner) until one may not inherit (series,
  artists, libraries, collections, playlists): the first logo, a thumb
  (never a library's; a series' replaces a nearer one) and backdrops
  when the item has none fill `ParentLogo*`, `ParentThumb*` and
  `ParentBackdrop*`. Art is never inherited (Jellyfin's "Emby apps are
  not using this").
- `PrimaryImageAspectRatio` (with the field): the primary image's width
  over height; for a URL not fetched yet or an unknown size, the kind's
  default (`GetDefaultPrimaryImageAspectRatio`: 2/3 movies, trailers,
  collections, series, seasons, people, years; 16/9 episodes and studios;
  1 music, playlists, genres; else 0). Episodes and seasons without an
  own primary tag (or without image tags at all) always get the series'
  ratio, field asked for or not, as Jellyfin does.
- `ImageBlurHashes` never lists an empty hash (images that could not be
  read store one so scans do not retry them).
- Image sizes ignore nothing: the EXIF orientation is applied (Jellyfin's
  Skia size check reads the raw size, so rotated photos got the wrong
  ratio; ADR 0012).

## Item images (`/Items/{itemId}/Images...`)
- `GET`/`HEAD` of one image need no token, as in Jellyfin (`<img>`
  requests send none), and without one any stored item's images are
  served, the items of a library a user owns (rustpiped subscriptions)
  included: every other lookup without a user hides those, and the
  pictures went missing in every client (user decision 2026-12-28).
  With a token the item must be visible to that user; the image list
  needs a token.
- Generated images (P23.4d, Jellyfin's dynamic image providers), for
  items without a primary image of their own: a locked collection
  shows its first member's picture (source `Child`; unlocked ones get
  none, as `CollectionImageProvider` skips them); a playlist a 600x600
  PNG collage of its items' pictures, a genre of up to four movies' or
  series', a music genre of up to four albums', music videos' or
  tracks' (by sort name; Jellyfin picks at random), source `Collage`.
  A member stands in with its series' (episodes) or album's (tracks)
  picture. The collage is 2x2, filled column by column, pictures
  stretched to their cells and repeated from the first when fewer
  than four (`StripCollageBuilder.BuildSquareCollage`). Remade after
  scans and, in the background, after a playlist's or collection's
  items change, when the list of picture files changed. Library tiles
  get no collage (user decision 2026-12-15).
- A video without a primary image gets one of its frames (P23.4e,
  `VideoImageProvider`, the image fetcher "Screen Grabber"): the
  picture a tenth of the way in (ten seconds without a run time), at
  the video's size, as `frame.jpg` in its metadata folder, taken by the
  picture queue after scans and refreshes. It runs where the library's
  type options for the item type list the fetcher, or, with none, where
  the server's `MetadataOptions` for the type do not disable it. A
  locked item still gets one (the queue does not know the refresh mode;
  Jellyfin would skip it but on a full image refresh).
  `/Libraries/AvailableOptions` offers it for video types, on by default
  for a new library as in Jellyfin. The image counts as extracted from
  the file (source `Embedded`): kept while the file is unchanged and no
  artwork file of the kind appears; a deleted one is hidden and not
  taken again.
- A plain folder or a music album without a primary image shows a
  child's (P23.4c, `FolderImageProvider` and `MusicAlbumImageProvider`;
  the provider interface is invariant, so series, seasons and artists,
  whose metadata services ask for their own type, get none, as the
  imported fixture's answers confirm): the first item below it with a local
  primary image, files before folders, then by sort name; albums look
  at their tracks only (their embedded covers). Jellyfin copies the
  file into the folder's metadata; here the folder's image is the
  child's file (source `Child`), chosen again at every scan, so its tag
  follows the child's. Deleting it hides it like other library
  artwork.
- The `GET`/`HEAD` image routes need no token. With a valid token the
  item must be visible to that user (404 otherwise, as
  `GetItemById(itemId, User.GetUserId())`); the list
  (`GET /Items/{itemId}/Images`) needs a token.
- No image of the type or index: 404 with the string
  `{name} does not have an image of type {type}` (JSON string unless the
  client accepts text). Unknown item: 404 problem details. An unknown
  image type in the path: 400.
- Parameters as `GetImageInternal`: quality defaults to 100; a played
  percentage outside (0, 100) is ignored and hides the unplayed count; a
  count of 0 or less is ignored. The legacy path form takes the tag,
  format, maximum sizes, percentage and count from the path.
- Formats: `format` alone when given; else WebP if `Accept` lists
  `image/webp` (or `?Accept=webp`, or Crosswalk on Android), then JPEG and
  PNG. GIF originals are always sent as they are. `format=Gif`, `Bmp` or
  `Svg` give a processed image in JPEG (Jellyfin would send a BMP or SVG
  original as it is when nothing else changes). JPEG XL only when no
  `format` is given and `Accept` lists `image/jxl` (ADR 0008).
- Headers as `GetImageResult`: `transferMode.dlna.org: Interactive`,
  `realTimeInfo.dlna.org: DLNA.ORG_TLAG=*`, `Age`, `Vary: Accept`,
  `Content-Disposition: attachment`, `Cache-Control: public` (a year with
  a `tag`) and `Last-Modified`, or the no-cache pair when the request says
  `Cache-Control: no-cache`. 304 only in Jellyfin's odd case: a tag, the
  image not newer than `If-Modified-Since`, and that date over a year old.
  Extension (P20.2): a weak `ETag` from the served file's path, size and
  time, and 304 when `If-None-Match` names it (or `*`); not with
  `no-cache`. Jellyfin sends no tag, so its clients' requests are
  answered as before; browsers revalidate untagged images (user
  avatars) without downloading them again. When `If-None-Match` is
  sent it decides alone (RFC 9110 13.2.2). The tag follows the file's
  own time; `Last-Modified` of an original follows the item's date.
- The list (`ImageInfo`): singular kinds first without an index, then
  backdrops and chapters with indexes (`AllowsMultipleImages`: a
  screenshot is singular, as in Jellyfin); `Size` is the file length,
  `Width`/`Height` null while unknown.
- NFO images stored as URLs (`|` may join several) are downloaded on
  their first request into `<cache>/remote-images` (each URL in turn,
  past 404 and 403); their size and blurhash are then stored and sent.
  When every URL answers 404 or 403 the image is removed from the item
  and the request gets the "does not have an image" 404 (Jellyfin throws,
  500); other failures are 500. The image list shows such an image with
  `Size` 0 until it was fetched.

## User images (`/UserImage`, hidden `/Users/{userId}/Images/...`)
- Uploads (`POST`): the body is the image in base64 (white space
  ignored); `Content-Type` must be a raster image type and the bytes a
  raster image (`Incorrect ContentType.` 400 otherwise: no SVG, unlike
  Jellyfin; the extension follows the bytes); stored as
  `<config>/users/<name>/profile.<ext>` (`<id>` for a name that cannot
  be a folder name), replacing the previous file. Only a file below
  `<config>/users` is served or deleted.
  Other users need administrator rights (403 from `GetUserId`); users
  without `EnableUserPreferenceAccess` get 403 `User is not allowed to
  update the image.` (`... delete the image.` for `DELETE`).
- `GET`/`HEAD`: `userId` or the caller (400 `UserId is required if
  unauthenticated` without either), 404 without an image; only `tag` and
  `format` count (quality 90), as Jellyfin; the hidden forms ignore the
  type, index and size parameters.
- `UserDto.PrimaryImageTag`: MD5 of the image path and its upload time in
  ticks.

## By-name images (`/Artists|Genres|MusicGenres|Persons|Studios/{name}/Images/...`)
- No token; the item is found by name as `Get<Kind>(name)` (slugs as for
  the by-name item routes); a name never stored is the unsaved item, so
  the answer is the "does not have an image" 404. Then as item images.
- People in item DTOs (`fields=People`) carry their person item's
  `PrimaryImageTag`; as `AttachPeople` does, that photo's blurhash joins
  the item's `ImageBlurHashes`, and each person gets `ImageBlurHashes` as
  soon as the item has any: every kind so far, keeping only the person's
  own entry (others: empty objects). Photos come from NFO actor
  `<thumb>` URLs (first credit with one, when the person has no primary
  image) and are fetched on first request.

## Item image edits (`POST`/`DELETE /Items/{itemId}/Images/...`, ADR 0018)
- Administrators only. Uploads: base64 body with a raster image
  `Content-Type` and raster bytes, as for user images (else `Incorrect
  ContentType.` 400); a singular kind
  replaces the item's image of that kind, a backdrop is appended (the
  route's index is ignored, as in Jellyfin). Stored under
  `<data>/metadata/library/<2 hex>/<id>/`, never in media folders.
- `DELETE` of a missing image: 204 and nothing changes. Deleting an
  upload deletes its file when it is below the item's metadata folder
  (else the file stays); deleting library artwork hides it from the
  item for good, never deleting the file.
- `.../{imageIndex}/Index?newIndex=`: swaps two backdrops in
  the stored order; a singular kind is 400, a missing
  `newIndex` 400, indexes out of range change nothing. Files are never
  renamed, so the next scan restores folder backdrops' own order.

## Splashscreen (`/Branding/Splashscreen`)
- `GET`: 404 unless `SplashscreenEnabled` or the caller is an
  administrator; the upload (`SplashscreenLocation`) else
  `<data>/splashscreen.png` (drawn after scans, below), else 404. `tag` and
  `format` count, quality 90, no DLNA headers. The file's write time is
  its date (Jellyfin gives none, so a tagged request got 304 without a
  cached copy; ADR 0012).
- `POST` (administrators): base64 image as for other uploads, stored as
  `<data>/data/splashscreen-upload.<ext>` (Jellyfin's `DataPath`, which
  backups hold; uploads made before 2026-12-27 sat in `<data>` and are
  moved there at start); `DELETE` removes it and the setting.
  Only that file is served or deleted: of `SplashscreenLocation` only the
  file name counts, and `POST /System/Configuration/branding` keeps the
  stored location whatever the body says.
- The drawn file (P14.3c2, `foxden_images::SplashscreenBuilder`): after each
  full library scan, the first Primary image of 30 random movies and
  series rated at most 10 (unrated included), and the first Thumb of 30
  more (Backdrops when no item has a Thumb). Six rows of tiles 360 high
  on a black 5760×2160 wall, 20 apart, each row 75 further right and
  starting at a random place in the pattern poster, backdrop, poster,
  poster, backdrop; unreadable files are skipped and reused images cycle.
  The wall goes through Jellyfin's `Transform3D` perspective matrix into
  a 1920×1080 PNG. Same layout as Jellyfin; the pixels differ: tiles are
  scaled with Lanczos (Skia: linear with mipmaps down, Mitchell up), the
  tilt samples a 2×2-averaged mip chain bilinearly (Skia's
  `DrawBitmap` samples the nearest pixel, which aliases), and
  transparent images are drawn over black. The file is replaced only
  once complete. Too few usable images leave the old file and log a line
  (Jellyfin logs an error).

## Media sources in item DTOs (`MediaSources`, `MediaStreams`, `Chapters`)

`DtoService` with `MediaSourceManager.GetStaticMediaSources`,
`BaseItem.GetVersionInfo`, `MediaStreamRepository.Map` and
`MediaStream`'s computed properties (`foxden_api::media_source_dto`,
`media_batch`, `stream_display_title`; `foxden_media::static_media_source`).

- A library's `AllowEmbeddedSubtitles` (P23.1c1) leaves the file's own
  text subtitles out (`AllowImage`), its picture subtitles (`AllowText`)
  or both (`AllowNone`) when a video is probed, as `FFProbeVideoInfo`
  does; sidecars always stay, the remaining streams keep their indexes,
  and `HasSubtitles` follows what is left. A changed option applies as
  files are probed again: a changed file, a refresh that replaces images
  (the one that probes again here), or a subtitle upload or delete.
- `ChapterImageResolution` (P23.1c1): chapter pictures larger than the
  setting's box (`P144` 256x144 up to `P2160` 3840x2160) are scaled down
  into it keeping their shape; `MatchSource` keeps the display size.
  Jellyfin's `-s WxH` stretches every picture to the box and enlarges
  smaller videos.
- `DisabledLocalMetadataReaders` is stored and ignored: Jellyfin never
  reads it either (`LocalMetadataReaderOrder` decides).
- A probed video's own tags (P23.1c2, `FetchEmbeddedInfo` and
  `FetchPeople`) fill what is still empty and not locked: official
  rating, genres and studios (trimmed), a music video's album and
  artists, production year, premiere date (and the year from it),
  index numbers, sort title, overview and people. The title replaces the
  file name only under `EnableEmbeddedTitles` (extras also need
  `EnableEmbeddedExtrasTitles`), and an MP4 episode's season and episode
  tags beat the file name's numbers only under
  `EnableEmbeddedEpisodeInfos`; neither applies to a video with an NFO.
  Jellyfin probes before reading the NFO and lets the NFO win; a scan
  here reads the NFO first, so tags only fill. Like the subtitle option,
  a changed switch applies as files are probed again; the one-item
  refresh after a subtitle change leaves the title and numbers alone.

- Playable files (media type Video or Audio) have one source each: the
  item's own, then its other versions' (ADR 0080), the widest first,
  then by path. `Id` = the item id in `N` form (a version's: its own
  `Video` item's); `Name` = the file name without its extension (a
  version's: its name, the ending after ` - `); `MediaSourceCount` is
  sent only when it is not 1; `ETag` (files only) = `md5_guid` of the modification ticks
  in `N` form; `Type` `Placeholder` without a path; `SupportsProbing`
  true; `Formats` `[]`; `RequiredHttpHeaders` `{}`; `Bitrate` the stored
  total or the embedded streams' sum. A container list becomes the
  file's extension when listed, else the first entry.
- With a user, the default audio and subtitle streams follow their
  preferences and remembered tracks (`MediaStreamSelector`); subtitle
  streams the mode considers get a `Score`. Transcoding and remuxing
  follow the user's playback permissions. Without a user neither index
  is set.
- Stream languages are ISO 639-2/T (`ger` reads as `deu`). Audio and
  subtitle streams carry the `Localized*` labels in the server's UI
  culture. `DisplayTitle` names languages from Jellyfin's ISO 639-2
  table (the part before `;`) instead of .NET's ICU cultures: the same
  English names for common languages, possibly different for rare ones.
  `ColorRange` is returned (Jellyfin's stored streams lose it).
- `Chapters` (videos): `StartPositionTicks`, `Name`, `ImageDateModified`
  .NET's minimum date until chapter images exist.
- `GET /Items/{id}` gives every field (`GetItem` ignores `fields`); lists
  load the page's media with one query, and the user's track memory with
  one more.

## Playback info (`/Items/{itemId}/PlaybackInfo`)

`MediaInfoController.GetPlaybackInfo`/`GetPostedPlaybackInfo` and
`MediaInfoHelper` (`foxden_api::media_info_routes`, `playback_info`).

`PlaybackInfo`, the static and transcoded streams (progressive, HLS and
their segments, universal audio) and `/Items/{itemId}/File` need
`EnableMediaPlayback` (policy `Playback`, 403 without; API keys pass).
Stricter than Jellyfin, which only hides the play buttons. A non-
administrator's transcode jobs carry the caller's own device id whatever
`deviceId` says, since a seek's restart stops the device's other jobs.

- `GET`: the item's sources as in item DTOs (placeholders left out) and
  a new `PlaySessionId` (`N` form). No source, or none with the asked
  `mediaSourceId` (case ignored): `ErrorCode` `NoCompatibleStream`,
  `MediaSources` `[]`, no session id. An item the user cannot see: 404.
- `POST`: the obsolete query parameters win over the body's
  (`PlaybackInfoDto`). The profile is the body's `DeviceProfile`, else
  the one the device reported with its capabilities. Without a profile
  the answer is the `GET` one. With one, each source carries the
  decision (`SetDeviceSpecificData`): `SupportsDirectPlay`,
  `SupportsDirectStream` (true only for direct play: Jellyfin turns
  direct streaming off), `SupportsTranscoding` (also off without the
  user's transcoding or remuxing rights), `TranscodingUrl` (plus
  `&allowVideoStreamCopy=false`, `&allowAudioStreamCopy=false`,
  `&alwaysBurnInSubtitleWhenTranscoding=true` as asked),
  `TranscodingContainer`, `TranscodingSubProtocol`, the target audio
  stream's `Channels` capped to the profile's limit, subtitle
  `DeliveryMethod`/`DeliveryUrl`/`IsExternalUrl`,
  `DefaultAudioStreamIndex`/`DefaultSubtitleStreamIndex`, and attachment
  `DeliveryUrl`s. `enableDirectPlay`/`enableDirectStream`/
  `enableTranscoding` = false show on the source even when no decision
  follows. Stream indexes count only with a `mediaSourceId` naming the
  source. Sources are sorted as `SortMediaSources` does.
- Bitrates: the asked limit, else the profile's; a client outside the
  LAN is held to the user's (else the server's) remote limit. A source
  without a bitrate counts as 40 Mbps, as in Jellyfin, so it transcodes
  under the 8 Mbps profile default. HLS URLs carry no `StartTimeTicks`.
- Transcoding targets assume jellyfin-ffmpeg's audio encoders
  (`foxden_media::assumed_encoders`) until Phase 12 reports the installed
  ones.
- A profile with no user (an API key naming none): 404, as Jellyfin's
  `ResourceNotFoundException`. A condition Jellyfin cannot evaluate:
  400. A non-blank `liveStreamId`: 404 through the exception path (no
  live streams open; Jellyfin fails with a 500);
  `autoOpenLiveStream` is read and ignored (library files never need
  opening).
- The user policy's `ForceRemoteSourceTranscoding` is stored and shown
  but not applied: the only remote sources are Renard videos, played
  from Renard or through the relay, and Jellyfin's forced transcode
  would re-encode every one of them (owner decision, 2026-12-29).

## Live streams and the bitrate test

- `POST /LiveStreams/Open`: no `openToken` (query or body) is a 400;
  any token is unknown (404 through the exception path; Jellyfin fails
  with a 500), since library files never need opening.
  `POST /LiveStreams/Close?liveStreamId=`: required (400 without),
  then 204.
- `GET /Playback/BitrateTest?size=`: 1 to 100,000,000 (default 102,400;
  outside the range a validation problem, 400), `application/octet-stream`.
  Exactly `size` random bytes (correction: Jellyfin sends its whole pooled
  buffer, often larger than asked, which skews the client's measurement).

## Video versions (`/Videos/{itemId}/AdditionalParts`, `AlternateSources`, `MergeVersions`)

ADR 0080 (`foxden_api::video_version_routes`): versions come from file
names only (a video's other versions are files named as it with
` - {name}` at the end), and there are no multi-part files.
- `GET /Videos/{itemId}/AdditionalParts`: `{"Items":[],
  "TotalRecordCount":0,"StartIndex":0}` for any item the user can see
  (the empty id: the root folder, also empty); otherwise 404
  (ProblemDetails).
- `DELETE /Videos/{itemId}/AlternateSources` (elevated): 204 for a
  video the caller can see, nothing changes (it unlinks merged versions,
  which never exist; versions found by name stay, as in Jellyfin); anything else 404
  (correction: Jellyfin fails with a 500 on a video that was never
  merged).
- `POST /Videos/MergeVersions?ids=` (elevated): `ids` required (the
  validation problem); otherwise 400 with the text "Merging versions is
  not supported: name a version's file as the main file with " - name"
  at the end, beside it, and rescan." Nothing is merged.

## Static streams (`/Videos|Audio/{itemId}/stream[.{container}]`, GET and HEAD)

`GetVideoStream`, `AudioHelper.GetAudioStream`, `StreamingHelpers.
GetStreamingState` and ASP.NET's `PhysicalFileResult`
(`foxden_api::stream_routes`, `static_stream`, `file_response`,
`StreamRequest`; `foxden_core::mime_types`).
- ADR 0020: a token is required (Jellyfin needs none), from any usual
  place (`api_key`/`ApiKey` in the URL included), and the item must be
  visible to its user (404 otherwise; API keys see all).
- Video streams the file only with `static=true`; audio also with the
  legacy `Params`' fourth value. Anything else asks for a transcode: 500
  through the exception path until Phase 12 (what Jellyfin answers when
  ffmpeg cannot start).
- The source: the first, the one whose id equals `mediaSourceId` (case
  counts), or the first when that id is the item's own in any GUID form;
  another id or a non-blank `liveStreamId`: 404 (Jellyfin fails with a
  500); no source (a folder): 400 (Jellyfin's `ArgumentOutOfRange`).
  A source that is not a local file: 400 text "Input protocol Http
  cannot be streamed statically" (Jellyfin proxies HTTP sources; not
  yet).
- `Content-Type`: the type of the route's or `container` query's
  container, else the source container's, else the file's
  (`MimeTypes`: e.g. `video/x-matroska`, `audio/mpeg` for mp3,
  `video/m2ts`), but only an `audio/` or `video/` type: anything else is
  `application/octet-stream` (`file_response::served_type`). Jellyfin
  sends any type, so `stream.html?static=true` served a media file as
  a page of the server's origin (a script in a tag could read the
  token the web client keeps). Of real containers only `.mts`
  (`model/vnd.mts`) and RealMedia change; players do not read the type.
- Every physical file (streams, segments, item files, fonts, trickplay
  tiles), progressive transcodes and the uploaded logs of
  `/System/Logs/Log` carry `X-Content-Type-Options: nosniff` and
  `Content-Security-Policy: sandbox` (`file_response::make_inert`;
  players and `<img>` ignore both).
- The file as `PhysicalFileResult` sends it: `Last-Modified` (whole
  seconds), no `ETag`, `Accept-Ranges: bytes`, `If-Modified-Since` (304)
  and `If-Unmodified-Since` (412; future dates ignored), one byte range
  (`bytes=a-b`, `a-`, `-n`; any unit token; several ranges or an invalid
  one send the whole file; unsatisfiable: 416 with `Content-Range:
  bytes */<length>`), `If-Range` dates. A missing file: 404.

## Item files (`/Items/{itemId}/File`, `/Items/{itemId}/Download`)

`LibraryController.GetFile`/`GetDownload` (`foxden_api::item_file_routes`),
answered like static streams (ranges, conditional requests).
- `File`: any item the caller can see (404 otherwise); the type by the
  path's extension (`application/octet-stream` when unknown, and for
  anything but audio, video and images other than SVG: the file is sent
  inline, and a `.html` or `.mpp` (`application/dash-patch+xml`) file
  would open as a page); no path: 400; a folder or a missing file: 404.
- `Download` (policy `Download`): the item must be downloadable
  (`CanDownload`: a video, audio, book or photo file, and the user's
  download right), else 400. `Content-Disposition` as ASP.NET's
  `SetHttpFileName`: `attachment; filename=<name>; filename*=UTF-8''<name>`,
  with the file's name minus `"`, non-ASCII as `_` in `filename` (quoted
  unless a token) and percent-encoded UTF-8 in `filename*`. A symbolic
  link is followed: the target's extension gives the type, the link's
  name the file name. Jellyfin's "UserDownloadingContent" activity entry
  is not written yet (no activity log).

## Universal audio (`/Audio/{itemId}/universal`, GET and HEAD)

`UniversalAudioController` (`foxden_api::universal_audio_routes`): the
playback decision for a profile built from the query (`container` list
with `container|codec|codec` entries, `transcodingContainer`/`audioCodec`
default mp3, `transcodingProtocol`, sample rate, bit depth and channel
limits as one audio codec profile, `new DeviceProfile()`'s 8 Mbps
limits), then the first source:
- direct play (`SupportsDirectStream`, which Jellyfin sets for direct
  play only): the file as a static audio stream (type by the source's
  container);
- otherwise HLS or a progressive transcode: 500 until Phases 11 and 12.
- The requested user (`userId` or the caller) must see the item (404);
  without a user (an API key naming none) the decision fails: 404, as in
  Jellyfin. No source at all: 500 (Jellyfin indexes the first source).

## HLS main playlist (`.../hls1/main/...`, P11.1c)

- The text of `DynamicHlsPlaylistGenerator.CreateMainPlaylist`
  (`foxden_media::MainPlaylistRequest::to_playlist`): `#EXTM3U`,
  `#EXT-X-PLAYLIST-TYPE:VOD`, version 7 for fMP4 segments (the segment
  container "mp4", any case) else 3, `#EXT-X-TARGETDURATION` the longest
  segment rounded up, `#EXT-X-MEDIA-SEQUENCE:0`, an fMP4 init segment
  `-1.mp4` as `#EXT-X-MAP`, then per segment `#EXTINF:<seconds, six
  decimals>, nodesc` and `<prefix><n>.<container><query>&runtimeTicks=<start
  ticks>&actualSegmentLengthTicks=<length ticks>`, then `#EXT-X-ENDLIST`.
  Lines end in `\n` (Jellyfin on Linux).
- The query string is the request's, with its `?`, so segment URLs
  repeat every parameter. Without one Jellyfin writes `0.ts&runtimeTicks=`
  (no `?`); kept, as no client asks without parameters.
- Segments: with copied video and keyframes, cut at the first keyframe at
  or after each multiple of the segment length (the grid does not follow
  the cuts), the last to the end of the file; otherwise equal lengths, the
  last shorter. An encoded video at a fractional frame rate stretches the
  segment length by `ceil(fps) / fps` (6 s at 23.976 becomes 6007 ms).
- Jellyfin cuts at keyframes only for files whose extension is in
  `AllowOnDemandMetadataBasedKeyframeExtractionForExtensions` (default
  `mkv`), reading Matroska Cues on demand. Keyframes are read at scan time
  here (ADR 0019) for MP4 and Matroska, so any such file with copied video
  is cut at keyframes; the option is kept in the configuration and not
  read.

## HLS master playlist (`/Videos/{itemId}/master.m3u8`, GET and HEAD, P11.4b)

- The request binds as `DynamicHlsController` binds it
  (`foxden_api` `encoding_query`): `mediaSourceId` is required (400 when
  missing or blank), numbers, bools and the `[RegularExpression]` strings
  (`audioCodec`, `videoCodec`, `subtitleCodec`, `segmentContainer`:
  `^[a-zA-Z0-9\-\._,|]{0,40}$`; `level`: `-?[0-9]+(?:\.[0-9]+)?` over the
  whole value) fail validation together in one 400. Nullable enums
  (`subtitleMethod`, `context`) that do not name a value are absent.
  Then the legacy `Params` value (34 `;`-separated positions,
  `StreamingHelpers.ParseParams`) overrides; a number there that does not
  parse is Jellyfin's `FormatException`, a 500. Every query key starting
  with a lower-case letter is also a stream option (`h264-profile=high`),
  under its first spelling (the query collection merges keys that differ
  in case).
- 401 without a token (ADR 0020), 404 for an item the caller cannot see
  or an unknown source id, 400 for an item without sources.
- Answer: `Expires: 0`, `Content-Type: application/vnd.apple.mpegurl`
  (`MimeTypes.GetMimeType("playlist.m3u8")` resolves through the MimeTypes
  package, not Jellyfin's `application/x-mpegURL` reverse entry). HEAD
  sends the same headers and no body.
- Text: `#EXTM3U`, the subtitle renditions, then
  `#EXT-X-STREAM-INF:BANDWIDTH=<b>,AVERAGE-BANDWIDTH=<b>` (audio plus
  video output bit rate), `VIDEO-RANGE` (copies: SDR, HLG for HLG and DV
  with HLG, else PQ), `CODECS` (RFC 6381, `foxden_media::hls_codec_string`;
  for copies the source's profile and level, the level as stored, whole
  numbers only; for H.264, HEVC and AV1 transcodes the first requested
  profile and the requested level or 41/120/19, capped at 51/150/15 as
  `NormalizeTranscodingLevel`), `SUPPLEMENTAL-CODECS` (DV 8.1/8.4 and DV with HDR10+:
  `dvh1|dav1.PP.LL/db1p|db4h`; HDR10+: `<codec>/cdm4`), `RESOLUTION`,
  `FRAME-RATE` (three decimals, ties to even), `SUBTITLES="subs"`, a line
  break and the variant URL. SDR HEVC above level 5.0 gets a second entry
  claiming `L150` (Apple A10 devices).
- Corrected value (ADR 0012): H.264 High 10, High 4:2:2 and High 4:4:4
  Predictive get their RFC 6381 profile codes (`6E00`, `7A00`, `F400`);
  Jellyfin writes constrained baseline (`4240`) for every profile but
  High, Main and Baseline, which makes players refuse a variant they can
  play.
- Variant URL: `main.m3u8` (`live.m3u8` for a source without a runtime)
  and the request's query as received. When the output audio codec
  differs from the query's `AudioCodec` (always for a copy, which is
  "copy") the query is parsed and rebuilt with `AudioCodec=<output>`:
  keys merged ignoring case under the first spelling, `+` read as a space,
  every key and value encoded by `UrlEncoder.Default` (letters, digits and
  `-._~!$()*,;@` kept, all else percent-encoded as UTF-8; the safe set is
  from `DefaultUrlEncoder`'s documented RFC 3987 subset). Then
  `&SegmentContainer=` and `&TranscodeReasons=` are appended when set and
  not in the query, and `&AllowVideoStreamCopy=false` for rotated copied
  video in non-fMP4 segments. `main.m3u8` with `AudioCodec=copy` copies
  again: its output codec starts as "copy".
- Subtitles: with text subtitle streams and delivery `Hls` (or
  `EnableSubtitlesInManifest`, only settable through `Params`), unless a
  selected subtitle is burnt in (`Encode`, or `Embed` of DVB subtitles),
  each text stream gets `#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",
  NAME="<display title>",DEFAULT=<YES for the selected stream under Hls>,
  FORCED=<YES|NO>,AUTOSELECT=YES,URI="<sourceId>/Subtitles/<index>/subtitles.m3u8?SegmentLength=30&ApiKey=<token>",
  LANGUAGE="<language or Unknown>"`. Delivery `Drop` writes no lines but
  entries still name the group.
- After the main entry, as Jellyfin orders them (P23.1a):
  - Copied HDR video (`VIDEO-RANGE` not SDR, a video request) gets SDR
    fallback entries at the main entry's bandwidth: first AV1 or HEVC,
    when that is the copied codec and `AllowAv1Encoding` /
    `AllowHevcEncoding` is on (query `VideoCodec=<codec>`,
    `<codec>-profile=main`, `AllowVideoStreamCopy=false`), then always
    H.264 (`VideoCodec=h264`, `AllowVideoStreamCopy=false`). Each entry
    describes the transcode (`VIDEO-RANGE=SDR`, the encoded codec's
    `CODECS`). Jellyfin amends one shared query, so its H.264 URL after
    an HEVC entry also carries `hevc-profile=main`; ours carries only
    its own keys.
  - The HEVC level 5.0 entry (above).
  - Adaptive bit rates: for a client outside the local network that
    asked `EnableAdaptiveBitrateStreaming`, transcoding both video and
    audio of a source with a runtime and a path, with a `VideoBitrate`:
    two entries claiming the total minus once and twice
    `GetBitrateVariation(total)` (2 M from 10 Mbit/s, 1.5 M from 5,
    1 M from 3, 500 k from 2, 300 k from 1, 200 k from 0.6, 100 k from
    0.4, else 50 k), their URLs asking `VideoBitrate` minus the same.
- `AllowHevcEncoding` and `AllowAv1Encoding` (default off) also decide
  whether a transcode may pick HEVC or AV1 from the client's list
  (`ShiftVideoCodecsIfNeeded` moves them last while off).
  Trickplay sets of the source (`MediaSourceId`) follow the variants as
  `AddTrickplay` writes them, for video with `enableTrickplay` (default
  true) whose source has a runtime (Jellyfin skips live streams): `#EXT-X-IMAGE-STREAM-INF:BANDWIDTH=..,RESOLUTION=WxH,CODECS="jpeg",URI="Trickplay/{w}/tiles.m3u8?MediaSourceId={as requested}&ApiKey={token}"`. A request the
  native remuxer cannot serve (`RemuxSource::serves`: anything but copies
  from Matroska or MP4 of H.264 or HEVC video and AAC, MP3, MP2, AC-3 or
  E-AC-3 audio in MPEG-TS segments, the default, or also AV1 and VP9
  video and ALAC, Opus and FLAC audio in fMP4 segments) answers 500 until
  Phase 12, where Jellyfin would transcode.

## HLS variant playlist and segments (`/Videos/{itemId}/main.m3u8`, `/Videos/{itemId}/hls1/{playlistId}/{segmentId}.{container}`, P11.4c)

- `main.m3u8` (GET only, no `Expires`) binds as `master.m3u8` but needs
  no `mediaSourceId` (the first source then). Its text is the main
  playlist above (`foxden_media::HlsVariant::main_playlist`): segment length
  the request's `SegmentLength` clamped into 1 to 30 s
  (`foxden_media::hls_variant::SEGMENT_LENGTHS`; Jellyfin takes any, and
  fails dividing by 0; jellyfin-web asks 1 with "limit segment length"),
  else 6 s for copied video (3 for a
  source without a runtime unless the `User-Agent` names an Apple
  device), else 3; cut at the stored keyframes when the video is copied.
- Segments require `runtimeTicks` and `actualSegmentLengthTicks` (400
  when missing or not numbers), a numeric `segmentId` (400) and a
  `container` matching the container pattern (400); a last segment
  without a dot does not route (404). `StartTimeTicks` above 0 is
  Jellyfin's `ArgumentException`, 400. `playlistId` is ignored.
- The segment format comes from the query's `SegmentContainer` (fMP4 for
  "mp4" in any case, else MPEG-TS), not from the route's `{container}`;
  `Content-Type` is that of the segment file (`video/mp4`,
  `video/mp2t`), with `Accept-Ranges`, ranges and `Last-Modified` (the
  source file's) as for a static file. Segment `-1` is the fMP4 init
  segment; `-1` in MPEG-TS and a segment past the plan are 404 (Jellyfin
  finds no file). Segments are cut by the plan of the playlist's inputs,
  not by `runtimeTicks`.
- Jellyfin starts ffmpeg and waits for its files; here each segment is
  cut on request from the playback's open source (`foxden_api::HlsJobs`,
  keyed by item, source, device, play session, segment format, streams
  and segment length; idle for 5 minutes, replaced when the same device
  and play session start another playback, at most 64). A source that
  fails to package answers 500 and is dropped.
- Routing: `{segmentId}.{container}` is mounted as one parameter
  (`ApiRoute::mount_path`; axum cannot match a parameter followed by a
  suffix) and split at the last dot, as ASP.NET matches complex segments.

## Audio HLS, `live.m3u8` and `HlsSegmentController` (P11.4d)

- `/Audio/{itemId}/master.m3u8` (GET, HEAD), `/Audio/{itemId}/main.m3u8`
  and `/Audio/{itemId}/hls1/{playlistId}/{segmentId}.{container}` answer
  as their video forms with Jellyfin's audio bindings: no `maxWidth`/
  `maxHeight`, `trickplay` or burn-in parameters; `maxStreamingBitrate`
  fills `audioBitRate` when that is absent; legacy `Params` skip the
  video positions. The master entry has only `BANDWIDTH`,
  `AVERAGE-BANDWIDTH` and `CODECS` (the audio codec). Segment length 3 s
  (no copied video), equal segments.
- Corrected decision (ADR 0019 notes): audio that fits the request is
  copied for audio requests; Jellyfin re-encodes it.
- `/Videos/{itemId}/live.m3u8` checks the request (with `container` and
  `enableSubtitlesInManifest`, default true) and then answers 500: it is
  always an ffmpeg event playlist in Jellyfin (Phase 12).
- `HlsSegmentController`: `/Videos/{itemId}/hls/{playlistId}/stream.m3u8`
  is always 400 `Invalid segment.` (Jellyfin refuses the `.m3u8` file it
  would send); the legacy segment routes find no transcode files (404,
  the video form with `Hls segment not found.`) and require a token (ADR
  0020 notes); `DELETE /Videos/ActiveEncodings` (both `deviceId` and
  `playSessionId` required, 400) closes the open playbacks of the play
  session, or of the device when the session is blank, and answers 204.

## Trickplay (`TrickplayController`, P19.1a)

Sets are `trickplay_infos` rows (item, width: height, tiles across and
down, thumbnail count, interval in ms, bandwidth); sheets `0.jpg`,
`1.jpg`... in `<data>/trickplay/<xx>/<id "D">/<width> - <W>x<H>/`, or in
`<media file>.trickplay/...` when the library saves them with the media.
- `GET /Videos/{itemId}/Trickplay/{width}/tiles.m3u8?mediaSourceId=`: the
  set of `mediaSourceId`, else the item, if the caller may see it (404
  otherwise; Jellyfin does not check). Content type `application/vnd.apple.mpegurl; charset=utf-8`; 404
  problem details without the set or with 0 thumbnails. Text with `\n`:
  `#EXTM3U`, `#EXT-X-TARGETDURATION:{sheet count}` (Jellyfin's, not a
  duration), `#EXT-X-VERSION:7`, `#EXT-X-MEDIA-SEQUENCE:1`,
  `#EXT-X-PLAYLIST-TYPE:VOD`, `#EXT-X-IMAGES-ONLY`, then per sheet
  `#EXTINF:{seconds},` (interval times the sheet's thumbnails; all
  sheets but the last are full), `#EXT-X-TILES:RESOLUTION=WxH,LAYOUT=
  {across}x{down},DURATION={interval seconds}` and
  `{i}.jpg?MediaSourceId={source id "N"}&ApiKey={token}`; then
  `#EXT-X-ENDLIST`. Numbers as .NET `{0:0.###}`.
- `GET .../{index}.jpg?mediaSourceId=`: the sheet of an item the user may
  see, `image/jpeg` with `Content-Disposition: attachment`; 404 for an
  unknown item, width or missing file. The route segment `{index}.jpg` is
  mounted as one parameter (`ApiRoute::mount_path`).
- `BaseItemDto.Trickplay` (field `Trickplay`, videos only):
  `{source id: {"width": TrickplayInfoDto}}`, `{}` without sets.
- jellyfin-web only fetches sheets (width: the largest at most 20% of
  the screen, else the smallest), never `tiles.m3u8`.

## Subtitle conversion (`SubtitleEncoder.ConvertSubtitles`, P11.5a)

- Jellyfin parses with libse 4.0.12 (SubtitleEdit) and writes with its
  own writers; `foxden_media::subtitles` ports both (the libse loaders are
  LGPL-3.0, ported into this GPL-3.0 project). Text is read as
  `StreamReader` reads it (UTF-8 unless a byte order mark says UTF-16 or
  UTF-32; invalid bytes become U+FFFD), events keep the paragraph number
  as their id and lines joined by `\n`.
- The SRT, WebVTT, ASS, SSA and TTML writers start with a UTF-8 byte
  order mark and end lines in `\n`; JSON has no mark and escapes as
  `JavaScriptEncoder.Default` (`'`, `"`, `&`, `+`, `<`, `>`, `` ` `` and
  non-ASCII as `\uXXXX`). Times print as `TimeSpan` custom formats do:
  absolute values, hours within a day (a 25 hour time prints `01`),
  milliseconds and hundredths truncated. SRT and WebVTT replace a written
  `\n`/`\N` with a space, TTML with `<br/>`, and ASS/SSA write line
  breaks as `\n`; WebVTT moves an end that is not after its start to one
  millisecond after it. TTML times are raw ticks. Jellyfin's TTML writer
  puts the cue text in as it is, so a subtitle file's markup became the
  answer's (a browser runs XHTML scripts in it on the server's origin);
  ours escapes the text and turns `<i>`/`</i>` into balanced
  `<span style="italic">` spans. Converted subtitles, like attachments,
  are sent with `X-Content-Type-Options: nosniff` and
  `Content-Security-Policy: sandbox`.
- `FilterEvents` drops only the leading events that start or end before
  the start position (an earlier event further on stays, with a negative
  time after the shift) and stops at the first event starting after the
  end position.
- A file whose times all have two-digit milliseconds up to 30 is read as
  frames at 23.976 fps (libse's guess), capped at 999 ms.
- ASS keeps override tags and turns `\N`/`\n` into line breaks; every
  non-empty line of `[Events]` is an event, `Comment:` lines included
  (a `;` line there is an error, not a comment). SSA converts `{\i1}`,
  `{\b1}`, `{\u1}` to `<i>`, `<b>`, `<u>` and, unless a tag such as
  `\pos` or `\k` is present, font, size and colour tags to `<font>`.
  WebVTT puts an ASS `{\anN}` tag for `position:`/`line:` in front of
  the cue text, decodes `&gt; &lt; &amp;`, applies `X-TIMESTAMP-MAP`
  (90 kHz) and squeezes repeated spaces; "WEBVTT FILE" files with
  numbered cues go to libse's numbered loader, which adds to what the
  first read (`SubtitleEditParser` keeps one subtitle across loaders).

## Subtitle extraction (`SubtitleEncoder.ExtractAllExtractableSubtitles`, P11.5b)

- PGS tracks are copied to `.sup` as ffmpeg's `sup` muxer writes them:
  each segment of a packet (Matroska blocks hold a whole display set)
  with a `PG` header and the packet's time twice (pts and dts) in 90 kHz
  units, the low 32 bits; times move back by the file's start and never
  go back (the CLI's non-monotonic DTS fix). `Stream.pgssub` sends the
  file as it is.
- Cache files: `<data>/subtitles/<id[0..2]>/<id>/<index>.<ext>`, the media
  source id hyphenated; `ass` and `ssa` tracks keep their codec, PGS is
  `.sup`, every other text codec becomes `.srt` (`-c:s srt`).
- Copies (SubRip, ASS, SSA) are written natively as jellyfin-ffmpeg's
  muxers write them: SRT with a counter, `HH:MM:SS,mmm --> …`, the packet
  as stored and a blank line (`\n` line ends; zero-length cues kept);
  ASS with the track's `CodecPrivate` up to the events' `Format:` line
  (line ends made `\n`), `Dialogue:` lines in read order with
  centisecond times (`H:MM:SS.CC`, clamped to `9:59:59.99`), then the rest
  of `CodecPrivate`. Times move back by the file's start time (ffmpeg runs
  without `-copyts`; Matroska files with AAC priming start below zero),
  rounded to the nearest unit; a track is copied from its first key
  packet on.
- `SetAssFont` then replaces `,Arial,` with `,Arial Unicode MS,` in an
  `.ass` file; a changed file is written back as UTF-8 with a byte order
  mark.

## Subtitle streams (`SubtitleController.GetSubtitle`, `GetSubtitlePlaylist`, P11.5c1)

- `GET /Videos/{routeItemId}/{routeMediaSourceId}/Subtitles/{routeIndex}/Stream.{routeFormat}`
  and the form with `/{routeStartPositionTicks}/` before `Stream.` are
  anonymous (no `[Authorize]`; ADR 0020 notes). The obsolete query values
  `itemId`, `mediaSourceId`, `index`, `format` (and `startPositionTicks`
  in the ticks form) win over the route's; `js` means `json`.
- The answer is `File(bytes, MimeTypes.GetMimeType("file." + format))`:
  no range handling, no `Last-Modified`. `srt` is
  `application/x-subrip`, `vtt` `text/vtt`, `json` `application/json`.
- A readable file already in the requested format (by name, any case) is
  sent as it is, without filtering: an embedded SubRip track asked as
  `srt` is ffmpeg's extraction, with no byte order mark. Anything else is
  parsed, filtered (`FilterEvents`: only leading events are dropped, so an
  out-of-order ASS event before the start stays) and written by
  Jellyfin's writers (with a byte order mark).
- Sidecars (P11.5c3): `.mks` tracks come from a cache of their own
  (extracted natively, like embedded tracks); a PGS file (extension
  containing `pgs`, or `sup`) is sent as it is with format `pgssub`, so
  `Stream.pgssub` returns the file; other sidecars in a format the
  parser reads (`srt`, `ass`, `ssa`, `vtt`) are re-encoded to UTF-8
  without a byte order mark (ADR 0022) and their format is the
  extension, so `Stream.srt` of an `.srt` sidecar is the file in UTF-8.
  Formats only ffmpeg reads (`.sub`, `.smi`, ...) answer 500 until
  Phase 12. A missing sidecar file is 404.
- `vtt` with `AddVttTimeMap=true`: the text read back (mark dropped),
  every `WEBVTT` replaced by
  `WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:900000,LOCAL:00:00:00.000`, sent as
  UTF-8 without a mark.
- Errors: an unknown item 400 (`ArgumentNullException`); an unknown
  source 404 (Jellyfin 500); an unknown stream index 404 (Jellyfin 500,
  `First`); a format without a writer or a file that does not parse 400.
- `subtitles.m3u8` (`[Authorize]`, `segmentLength` required): 404 unless
  the user sees the item and it is a video; 400 for no run time or a
  segment length under one second. Text: `#EXTM3U`,
  `#EXT-X-TARGETDURATION:<segmentLength>`, `#EXT-X-VERSION:3`,
  `#EXT-X-MEDIA-SEQUENCE:0`, `#EXT-X-PLAYLIST-TYPE:VOD`, then per segment
  `#EXTINF:<seconds>,` (`TimeSpan.TotalSeconds`, shortest round-trip
  double: `10`, `1.2345678`) and
  `stream.vtt?CopyTimestamps=true&AddVttTimeMap=true&StartPositionTicks=<start>&EndPositionTicks=<end>&ApiKey=<token>`,
  then `#EXT-X-ENDLIST`; `application/vnd.apple.mpegurl`.

## Fallback fonts and remote subtitles (`SubtitleController`, P11.5e1)

- `GET /FallbackFont/Fonts` (`[Authorize]`): the files of
  `EncodingOptions.FallbackFontPath` (not subfolders) ending in `.woff`,
  `.woff2`, `.ttf` or `.otf` (any case) as `FontFile` (`Name`, `Size`,
  `DateCreated`, `DateModified`), by size, then name, then newest
  modified and created first; the list stops before the running total
  reaches 20 MiB. No folder set: `[]`.
- `GET /FallbackFont/Fonts/{name}`: the folder's file of that name
  (ignoring case, any extension) as a physical file; no folder or an
  empty file: 200 with no body (a 204 breaks the web client); a name not
  in the folder: 500 (`First`).
- With no subtitle provider: `GET /Items/{itemId}/RemoteSearch/Subtitles/{language}`
  (`SubtitleManagement`) `[]`, 404 unless the user sees a video of that
  id; `POST .../RemoteSearch/Subtitles/{subtitleId}` 204 (the provider
  lookup fails and is logged), same 404; `GET
  /Providers/Subtitles/Subtitles/{subtitleId}` 500.

## Subtitle upload and delete (P11.5e2, ADR 0023)

- `POST /Videos/{itemId}/Subtitles` (`SubtitleManagement`, body
  `UploadSubtitleDto`): 404 unless the user sees a video of that id; 400
  for a format that is not a subtitle extension (`ass`, `mks`, `sami`,
  `smi`, `srt`, `ssa`, `sub`, `sup`, `vtt`, any case) or a language with
  a `/` or `\`; the base64 `Data` (whitespace ignored) saved as
  `<video stem>.<language lowercased>[.forced][.sdh].<format lowercased>`
  in the item's metadata folder; 204.
- `DELETE /Videos/{itemId}/Subtitles/{index}` (`RequiresElevation`): 404
  unless the user sees the item; 400 for no subtitle stream at that index
  or one without a file (embedded); 204.
## Lyrics (`LyricsController`, Phase 22)

- Lyrics are a track's `Lyric` media stream (`AudioFileProber`): only
  its first lyrics file (`.lrc`, `.elrc`, `.txt` named like the track,
  optionally `.<language>` and flags after the name, in the track's
  folder, then its metadata folder), numbered after the file's own
  streams, with `Path` and `Language` (the culture's three-letter code,
  `deu` for `de`), not `IsExternal`. It shows in the source's
  `MediaStreams`.
- Without a lyrics file, a scan writes the lyrics of the tags to
  `<track name>.lrc`: the first synchronized lyrics as ATL formats
  them (a leading and a trailing newline), else the plain text, in the
  track's metadata folder (Jellyfin writes beside the track with
  `SaveLyricsWithMedia`; media folders stay read-only here, ADR 0023).
  A locked track is skipped.
- `HasLyrics`: on every `Audio` item, `true` or `false`, whatever the
  `Fields` (`DtoService`); absent on other kinds.
- `GET /Audio/{itemId}/Lyrics` (any user): 404 unless the user sees a
  track of that id and one of its lyrics files parses (a file gone since
  the scan is skipped; Jellyfin answers 500). The file is read as UTF-8
  (a BOM dropped). `Metadata` is always `{}`. `.lrc`/`.elrc` read as
  LRC (LrcParser 2025.623.0): `[m:ss.xx]` or `[m:ss.xxx]` tags anywhere
  in a line are its start times (one line each, sorted by time, stable);
  untimed lines (`[ar:...]` and other metadata) are dropped and
  `[offset:]` is ignored; `Start` in ticks. A line with one start time
  reads its `<m:ss.xx>` word tags: `Cues` hold each non-blank part
  (`Position`/`EndPosition` in UTF-16 units of `Text`, the last ending at
  the next line's `Start`, or with no `End` on the last line); a timed
  line without word tags has `"Cues": []`. A file with no timed line (or
  minutes past `int`) is read as text: every line trimmed (blank ones
  kept), no `Start`, no `Cues` (jellyfin-web treats lyrics as synced
  when the first line has `Start`).
- `POST /Audio/{itemId}/Lyrics?fileName=` (`LyricManagement`; an
  administrator needs it too, API keys pass; any body type, read as
  UTF-8): 400 validation without `fileName`; 404 unless the user sees a
  track of that id; 400 `"No lyrics uploaded"` for an empty body, 400
  `"Extension is required on filename"` for a name without extension
  (both JSON strings by default), bare 400 when the lyrics do not parse
  as that extension; else 200 with the parsed `LyricDto`. Saved as
  `<track stem>.<extension lowercased>` in the track's metadata folder
  (ADR 0023), replacing the track's lyrics.
- `DELETE /Audio/{itemId}/Lyrics` (`LyricManagement`): 404 unless the
  user sees the track; 204, with or without lyrics. Lyrics files in the
  metadata folder are deleted, others hidden; all stay out of scans,
  and the tags' lyrics are not written again (Jellyfin's refresh would
  extract them again).
- Remote lyrics (ADR 0067): `GET /Audio/{itemId}/RemoteSearch/Lyrics`
  (`LyricManagement`) answers `[]` unless the track's library enabled
  LRCLIB (`LrcLib Lyrics` not in `DisabledLyricFetchers`); else each
  LRCLIB record like the track as `RemoteLyricInfoDto`s: synced results
  first, then plain ones, `Id` `<provider id>_<record>_<synced|plain>`
  (provider id: `GetMD5` of `lrclib lyrics`, 32 lowercase hex),
  `ProviderName` `LrcLib Lyrics`, `Lyrics.Metadata` with `Artist`,
  `Album`, `Title`, `Length` (ticks) and `IsSynced`. A failed search is
  `[]`. `POST /Audio/{itemId}/RemoteSearch/Lyrics/{lyricId}` saves and
  answers the parsed lyrics (no metadata), 404 for an unknown id or
  text; `GET /Providers/Lyrics/{lyricId}` answers them without saving.
- "Download missing lyrics" (`LyricScheduledTask`, key `DownloadLyrics`,
  Library, every 24 hours) looks up each track without a `Lyric`
  stream, in libraries that enabled LRCLIB, with LRCLIB's exact match
  (`/api/get` with title, first artist (else first album artist), album
  and length in seconds; tracks lacking one are not looked up) and saves
  the synced lyrics, else the plain ones. Ours, not Jellyfin's: a track
  LRCLIB had nothing for (or refused with a 4xx) is left for 30 days
  (`lyrics_misses`), a track whose lyrics were deleted is left alone,
  and a run fails at once when LRCLIB cannot be reached.
- `/Libraries/AvailableOptions` lists `LyricFetchers`
  `[{"Name": "LrcLib Lyrics", "DefaultEnabled": false}]` for types with
  `Audio` (music, and no content type); library options default to
  `"DisabledLyricFetchers": ["LrcLib Lyrics"]`.

## Library operations (`LibraryController`)

- Theme songs and videos are an item's extras of those types, by sort
  name then the requested order; `inheritFromParent` walks up the
  parents until one has some, and `OwnerId` names it. `ThemeMedia`'s
  soundtrack result is always empty, as in Jellyfin.
- `/Items/{id}/Ancestors`: for a user, the parents up to their library
  (Jellyfin's `TranslateParentItem` finds no library for the user root,
  so the walk ends there); for an API key, up to the root folder.
- `/Items/Counts` fills Jellyfin's eight counts (albums, episodes,
  movies, series, songs, music videos, collections, books) for what the
  user sees, virtual items left out; the others stay 0.
- `/Libraries/AvailableOptions` lists this server's providers, not
  Jellyfin's plugins: the reader `Nfo`, the image fetchers `Embedded
  Image Extractor` (videos) and `Image Extractor` (audio), the segment
  providers `Chapter Names` and `Audio Fingerprint` (episodes); no
  savers, remote fetchers, subtitle or lyric fetchers. A new library
  starts with Jellyfin's defaults (only `Image Extractor` of these on).
  Scans honour the two extractors as Jellyfin's `IsImageFetcherEnabled`
  does: a file's embedded pictures become its images only when the
  library's `TypeOptions` for the item's type list the extractor, or,
  with no `TypeOptions` for that type, when the server's
  `MetadataOptions` for it do not disable it. A file probed with the
  extractor off keeps the embedded images it had (only "Replace all
  images" drops them). A locked item (`LockData`) runs neither but on a
  full image refresh (`ImageRefreshMode=FullRefresh`, or "Replace all
  images"), as Jellyfin's `ProviderManager.CanRefreshImages`.
- Update reports (`/Library/Series|Movies/Added|Updated`,
  `/Library/Media/Updated`) ask for the incremental scan the realtime
  monitor asks for, when a series has the TheTVDB id, a movie the IMDb
  id (or else the TMDB id), or a reported path is in a library folder;
  reports before the scan starts make one scan. A media update without
  a path is a 400.
- Deleting (`DELETE /Items/{id}`, `DELETE /Items?ids=`): a folder item
  takes its folder; a movie, music video or video that no other item
  shares its folder with takes that folder; everything else (episodes,
  tracks, shared folders) takes the file and the pictures, NFOs and
  subtitles beside it named after it. Unlike Jellyfin, nothing outside
  the item's library folders (or the data folder, for collections and
  playlists) and no library folder is ever deleted: such an item only
  leaves the library. Children, extras and metadata folders go with it;
  clients get `LibraryChanged` and plugins `ItemDeleted`. Administrators
  need `EnableContentDeletion` too, as in Jellyfin.

## SyncPlay (`SyncPlayController`, `TimeSyncController`, ADR 0064)

- Permissions (Jellyfin's `SyncPlayAccessHandler`): every route needs
  `SyncPlayAccess` `CreateAndJoinGroups` or `JoinGroups`, or the user
  already in a group; `New` needs `CreateAndJoinGroups`, `Join`, `List`
  and `{id}` either of the two, the requests within a group the user in
  one (by any of their sessions). Refusals are a bare 403; a token
  without a user is a 404. The permission is checked before the body
  (a bad body of a refused request is still a 403). `GET /GetUtcTime`
  is anonymous.
- Group messages travel as `SyncPlayGroupUpdate` (`{GroupId, Type,
  Data}`) and commands as `SyncPlayCommand` (`{GroupId, PlaylistItemId,
  When, PositionTicks, Command, EmittedAt}`). `GroupLeft`'s data is the
  group id with dashes; `NotInGroup` and `GroupDoesNotExist` carry the
  empty id and text. They go to every open socket of the session
  (Jellyfin: only the one active last).
- A request from a session in no group answers 204 and sends it
  `NotInGroup`; joining an unknown group sends `GroupDoesNotExist`, a
  group whose queue the joiner may not see `LibraryAccessDenied`. A new
  queue or items to queue that some member may not see are ignored as
  in Jellyfin, but the requester hears `LibraryAccessDenied` (Jellyfin
  says nothing).
- `PlayQueueUpdate.LastUpdate` is the time it is sent and
  `StartPositionTicks` the position then. jellyfin-web adds
  `now - LastUpdate` to the position even while paused, and ignores an
  update not later than the last one, so each update is stamped later
  than the one before.
- jellyfin-web ignores a command emitted before it joined
  (`EmittedAt` < the `LastUpdatedAt` of its `GroupJoined`) or for
  another playlist entry (but `Stop`). An `Unpause` timed ahead seeks
  only when the player is more than 400 ms ahead; one timed in the past
  unpauses and seeks to the position plus the time since. A `Seek`
  makes it seek, wait to be ready, pause and send `Ready` with
  `IsPlaying: false`, which the catch-up relies on. Its own sync
  correction has been off by default since 10.9.
- A group's queue holds at most 10 000 entries (`MAX_QUEUE_LENGTH`;
  Jellyfin has no limit): `SetNewQueue` keeps the first ones, `Queue`
  adds what fits, and `RemoveFromPlaylist` reads that many ids.
- `GET /foxden/SyncPlay/GuestLinks` lists the caller's own links (an
  administrator: all of the group's): a code lets anyone in with its
  creator's access.
- `List` and `{id}` show only groups whose queue the caller may see
  (`{id}` answers 404 otherwise). An unknown item in a queue counts as
  unseen (Jellyfin throws).
- `/foxden/SyncPlay/Settings` (administrators) holds `WaitForEveryone` in
  `syncplay.toml`.
- `Join` for the group the session is already in (Jellyfin: "restore")
  sends that session `GroupJoined` and where the group is. The others
  hear nothing, and what was learned about the member stays.
- `List` leaves out groups whose members have all disconnected (they
  wait for them for a minute). Jellyfin lists them.
- A member that catches up slightly late (within its tolerance) is
  started with the group's position at the start time, not its own.
- `New` keeps the first 256 characters of `GroupName`
  (`MAX_GROUP_NAME_CHARACTERS`; Jellyfin keeps any length): the name
  goes to every member and is listed to others. `Ping` is clamped as the
  group uses it (Jellyfin keeps any value); `i64::MIN`, which no
  `TimeDelta` holds, counts as no delay.

## Extensions (`/foxden/`, ADR 0005)

Our own routes, outside Jellyfin's spec and `api-coverage`
(`foxden_api::FOXDEN_ROUTE_TABLES`). Each extension has a switch in
`extensions.toml` (`foxden_api::ExtensionOptions`, every switch on by
default, read at start); a switched-off extension's routes answer 404 and
stored choices are ignored.

### Log archive (ADR 0028)

P14.3c3, switch `LogArchive` (off: logs are deleted as in Jellyfin). No
routes of its own: "Clean Log Directory" compresses `.log`/`.txt` files
directly in the log folder that are older than `LogFileRetentionDays`
(at least a day) into `<log>/archive.log.zst`, oldest first, and deletes
other old files there; the logger keeps all its daily files for it. The
archive is never deleted by age. `LogArchiveMaxMegabytes` (MiB, 0 = no
limit) drops the oldest archived logs after each run, rewriting the
archive beside itself. Format: per log, a skippable frame (magic
`0x184D2A5A`, little-endian length, JSON `{"Name", "DateCreated",
"DateModified", "Size", "CompressedSize"}`), then the log as one zstd
frame with its size recorded; `zstdcat archive.log.zst` prints every log.
Archived logs appear in `/System/Logs` (above).

### Library scan settings (`/foxden/Library/Settings`)

P23.8q, administrators only, kept in `library.toml`. `GET` gives
`{"DiscFolders": true}`; `POST` with the same body saves it (204) for
the next scans. `DiscFolders` (on by default): where every track of an
album sits in disc folders (`Disc N`, `CD N`, `Disk N`, as
`AlbumParser.IsMultiPart` reads them), two or more, and the tags do not
give each folder a disc number of its own (all disc 1, or none), the
tracks' `ParentIndexNumber` is their folder's number; where the
tracks' album tags differ only by a disc suffix ("(Disc 2)", "[CD 2]",
"- Disc 2", "Disc 2"), their `Album`, and so the album's `Name`, drop
it. Applied as albums are scanned. Turned off, the tags' values return
when the albums' metadata is refreshed with "replace all metadata",
which now reads the files' tags again (as Jellyfin's `ProbeProvider`
runs again on a full refresh).

### Equalizer profiles (`/foxden/Users/{userId}/EqualizerProfiles`)

P23.8p, switch `Equalizer` (off: every route 404). The route's
user must exist (404) and be the caller or the caller must be an
administrator (403). A profile is `{"Id": "<N>", "Name", "Preamp",
"Filters": [{"Type", "Frequency", "Gain", "Q"}]}`: `Preamp` and `Gain`
in decibels (-30 to 30), `Frequency` in hertz (10 to 22000), `Q` 0.025
to 40, at most 64 filters applied in order; `Type` is `Peak`,
`LowShelf`, `HighShelf`, `LowPass` or `HighPass` (the RBJ audio EQ
cookbook's biquads; the shelves take the Q, the passes ignore the gain,
which is stored as 0). Which profile is active is each device's choice,
kept by the client (foxden-web: local storage).
- `GET .../EqualizerProfiles`: the user's profiles, by name.
- `POST .../EqualizerProfiles`, body `{"Name", "Preamp", "Filters"}`:
  200 with the profile added. `POST .../EqualizerProfiles/{profileId}`
  with the same body replaces one (204); `DELETE` deletes it (204); a
  profile of another user is 404.
- `POST .../EqualizerProfiles/Import`, body `{"Name", "Text"}`: reads
  AutoEQ's `ParametricEq.txt` (EqualizerAPO's format: `Preamp: -6.2
  dB`, `Filter 1: ON PK Fc 180 Hz Gain -3.1 dB Q 0.53`; `LS`/`LSC`,
  `HS`/`HSC`, `LP`, `HP` too; `OFF` filters, blank lines and `#`
  comments skipped; a shelf or pass without a Q gets 0.71), 200 with
  the profile added.
- A 400 is MVC's validation answer, its `errors` naming the field
  (`Name`, `Filters`, `Text`) with the reason, for an import the line:
  `"line 2: filter type not supported: BP"`.

### Library track defaults (`/foxden/Users/{userId}/LibraryTrackDefaults`)

P23.8n, switch `LibraryTrackDefaults` (off: every route 404 and
tracks chosen as in Jellyfin). The route's user must exist (404) and be
the caller or the caller must be an administrator (403).
- `POST /foxden/Users/{userId}/LibraryTrackDefaults/{libraryId}` (204),
  body `{"AudioLanguage", "SubtitleLanguage", "SubtitleMode"}`, each
  optional; one left out, null or empty follows the user's own
  setting, and with none set the library follows them all. The library
  must be one the user sees (404) and a library (`CollectionFolder`,
  400 otherwise); languages are letters and dashes up to 16 (400), the
  mode a `SubtitlePlaybackMode` name (400).
- `GET /foxden/Users/{userId}/LibraryTrackDefaults`: `[{"LibraryId":
  "<N>", ...}]`, the libraries with any set, the unset ones left out.
- Every media source built for the user (item DTOs, `PlaybackInfo`)
  picks `DefaultAudioStreamIndex` and `DefaultSubtitleStreamIndex` with
  the item's library's values (its `TopParentId`) in place of the
  user's `AudioLanguagePreference`, `SubtitleLanguagePreference` and
  `SubtitleMode`; remembered selections (`RememberAudioSelections`,
  `RememberSubtitleSelections`) still win, and `PlayDefaultAudioTrack`
  stays the user's.

### Hidden from Continue Watching (`/foxden/Users/{userId}/Items/.../Hidden`, ADR 0026)

P14.2b, switch `HiddenResumeItems` (off: every route 404 and the
lists as in Jellyfin). The route's user must exist (404) and be the
caller or the caller must be an administrator (403).
- `POST /foxden/Users/{userId}/Items/{itemId}/Hidden` (204): marks the item,
  which the user must see (404). An episode or season marks its series;
  a series or any non-folder item marks itself; other folders are 400.
  Marking again moves the date on.
- `DELETE` the same path (204, marked or not) removes the mark.
- `GET /foxden/Users/{userId}/Items/Hidden`: `[{"ItemId":"<N>","HiddenDate":
  "..."}]`, latest first.
- `GET /UserItems/Resume` (both forms) leaves out marked items and the
  episodes of marked series (in the query, so paging and totals match);
  `GET /Shows/NextUp` leaves out marked series unless `seriesId` names
  one. A playback start of an item clears the marks on it and its series
  for every user of the session (whether the extension is on or not).
- `GET /UserItems/Resume` without `parentId` (the home screen's row)
  takes at most two videos from the caller's own libraries (rustpiped
  subscriptions), the two played last; the rest are left out in the
  query, so totals match. A feed leaves many videos half watched, which
  pushed out everything else (user decision 2026-12-29). With
  `parentId` (a library's own row) they all stay.
- `GET /Shows/NextUp` without `parentId` or `seriesId` takes from the
  caller's own libraries only the channels (series) they track (ADR
  0083), and of those at most their `HomeNextUpLimit` next episodes (2
  by default), of the series played last: each subscribed channel is a
  series with a next video (user decision 2026-12-29). The cap applies
  after the next episodes are found (a series with none takes no
  place), before the page and the total. With `parentId` (the
  library's own row) every channel stays.

### Unmatched items (`/foxden/Library/Unmatched`, P13.4)

- `GET ?parentId=&startIndex=&limit=` (administrators): movies and
  series without any provider id (no id from an NFO or the path), by
  sort name, 100 by default (1 to 1000, else a 400 validation problem);
  `parentId` keeps those below a library or folder. `{"Items": [{"Id",
  "Name", "Type", "Path", "ProductionYear", "LibraryId",
  "DateCreated"}], "TotalRecordCount", "StartIndex"}`. The scan's
  unmatched count uses the same rule. Switch: `UnmatchedReport`.

### Stereo downmix (`/foxden/Playback/StereoDownmix`, ADR 0011)

- `GET ?deviceId=`: `{"DeviceId": "<id>", "Enabled": false}` for the
  caller's user on the named device, else the calling device.
- `POST` with `{"DeviceId": "<id>", "Enabled": true}` (`DeviceId`
  optional, as above): 204. No body: 415, as ASP.NET answers.
- API keys (no user): 403. No device known: 400 (validation problem).
- When on for the calling device, `PlaybackInfo` and universal audio
  decide for a stereo-only device (`foxden_media::stereo_downmix`): an
  `AudioChannels <= 2` codec condition for audio in videos and audio
  files (not required, so unknown channel counts pass), and the request's
  and transcoding profiles' channel limits capped at 2. A 5.1 track then
  does not play directly; the video stays copyable
  (`TranscodeReasons=AudioChannelsNotSupported` alone) and the target
  stream's `Channels` reads 2. Devices without the preference see
  Jellyfin's decisions.

### Decision records (`/foxden/Playback/Decisions`, ADR 0019)

- Every PlaybackInfo POST with a device profile and every universal audio
  request stores one row per source decided (table `playback_decisions`,
  kept 30 days): play session, user, device, item, source, `PlayMethod`
  (`DirectPlay`, `DirectStream` or `Transcode`), Jellyfin's
  `TranscodeReasons` names, and our layers applied (`StereoDownmix`; the
  ADR 0019 layers as they land). Switch: `DecisionRecords` in
  `extensions.toml`; off, the route answers 404, and decisions are
  stored only for the safe retry, which learns from them: while
  `SafeRetry` is on, the decisions of a request with a device (the same
  rows, kept 30 days); with both off, nothing is stored.
- `GET ?userId=&deviceId=&itemId=&playSessionId=&limit=`
  (administrators): `{"Items": [{"Id", "PlaySessionId", "UserId",
  "DeviceId", "ItemId", "MediaSourceId", "PlayMethod",
  "TranscodeReasons", "Layers", "DecidedAt"}], "TotalRecordCount"}`,
  newest first; ids in `N` form; `limit` 1 to 1000 (default 100, else
  400).

### Compatible audio track (ADR 0019 layer 1)

`foxden_media::compatible_audio`, switch `CompatibleAudioTrack`. In
PlaybackInfo (and universal audio, which has no video) for a video, when
neither the client (`audioStreamIndex`) nor the user's remembered choice
picked a track, and the faithful decision would not play directly only
because of the audio (no reason outside `AUDIO`), the first other track
in the same language (both unknown counts as the same) with which the
file plays directly becomes `DefaultAudioStreamIndex`, and the source
plays directly. Recorded as layer `CompatibleAudioTrack`. Clients that
play a file directly must switch to that track themselves; one that
cannot (a browser playing the file's own default) fails, which the safe
retry (P10.6c) takes back.

### Video copy (ADR 0019 layer 3)

`foxden_media::video_copy`, switch `VideoCopy`. Jellyfin's transcode asks
only for the transcoding profile's video codecs, and its transcoder
copies the video only when the source codec is among them
(`EncodingHelper.CanStreamCopyVideo`). So a device that direct-plays
HEVC but transcodes to H.264 gets its HEVC re-encoded because of a TrueHD
track. When a PlaybackInfo transcode names no video reason (nor
`ContainerBitrateExceedsLimit`) and the source codec is not listed, it is
put first in `VideoCodec` (`hevc,h264`) if the output container carries
it (MPEG-TS: h264, hevc; fMP4: h264, hevc, vp9, av1). Recorded as layer
`VideoCopy`, bolder `VideoCopy:<container>:<codec>`.

### Peak bitrate (ADR 0019 layer 4)

Switch `PeakBitrate`. Bitrate limits in PlaybackInfo and universal audio
decisions (`IsBitrateLimitExceeded`) compare against the higher of the
file's average and its peak over 5 seconds (`item_files.peak_bitrate`,
measured by the probe for MP4 and Matroska; docs/pitfalls.md). The peak
is never used below the average, so the layer is only ever stricter: no
bolder decision, no safe retry. When it changes the outcome (the average
fits, the peak does not) the decision records layer `PeakBitrate`. The
DTO's `Bitrate` stays the average.

### Device overrides (`/foxden/Playback/DeviceOverrides`, ADR 0019 item 8)

`foxden_api::device_override`, switch `DeviceOverrides`, table
`device_overrides` (one JSON document per device id). Settings:
`DirectPlay` (extra entries: `Container`, `Type` `Video` or `Audio`,
`VideoCodec`, `AudioCodec`), `MaxStreamingBitrate` (replaces the
requested and profile limit; the remote limit still applies),
`MaxAudioChannels` (the stereo downmix's condition with that limit), and
`DisabledLayers` (`CompatibleAudioTrack`, `VideoCopy`, `PeakBitrate` for
this device). Tightenings always apply; the relaxations (`DirectPlay`,
`MaxStreamingBitrate`) are skipped when the device learned
`DeviceOverride:<container>:<video>:<audio>` for the file, and recorded
as that bolder key when the decision plays directly. Layer
`DeviceOverride` is recorded whenever the device has settings.
Administrators: `GET ?deviceId=` lists `{"Items": [settings with
DeviceId], "TotalRecordCount"}`; `POST` the settings with `DeviceId`
(required; invalid settings: 400 validation problem), 204; `DELETE
?deviceId=` 204, or 404 without settings.

### Safe retry (`/foxden/Playback/LearnedLimits`, ADR 0019)

`foxden_api::safe_retry`, switch `SafeRetry`. A bolder layer records what it
acted on in the decision's `Bolder` (`Layer:characteristic`, e.g.
`CompatibleAudioTrack:mkv:truehd>ac3`: container, default codec, chosen
codec). A device learns the limit (table `learned_device_limits`, per
device, layer and characteristic) when:
- it asks PlaybackInfo again for the item with `enableDirectPlay` or
  `enableDirectStream` false within 30 minutes of the bolder decision
  (its latest decision for the item);
- a stop report says `Failed` (the session named by `PlaySessionId`,
  else the device's latest decision for the item);
- a stop report comes before 10 s of playback within 60 s of the
  decision.
Later decisions on that device skip the layer for that characteristic
(the faithful decision); other media still get it. Admin routes: `GET
?deviceId=` lists `{"Items": [{"DeviceId", "Layer", "Characteristic",
"PlaySessionId", "LearnedAt"}], "TotalRecordCount"}`; `DELETE
?deviceId=&layer=&characteristic=` forgets (all, a layer, or one
characteristic; `deviceId` required), 204. It learns from the stored
decisions, so while it is on a device's decisions are stored even with
`DecisionRecords` off (before P35 they were not, and nothing was ever
learned then). Switched off: nothing is learned, learned limits are
ignored, the routes answer 404. Which clients
send which signal is checked per client at M3; a client that turns direct
stream off on every request would teach its device too early.

### Remote channels (`/foxden/Rustpiped/...`, `/foxden/Users/{userId}/Rustpiped`, ADR 0010)

P20.9b. Not an extension switch: linking is off while no address
is set.
- `GET /foxden/Rustpiped/Settings` (administrators): `{"Address": "..."}`,
  empty by default (`rustpiped.toml`). `POST` the same (204) saves it
  trimmed; 400 for an address that is not http(s) or carries a user
  name or password (the message never repeats the address).
- `GET /foxden/Users/{userId}/Rustpiped` (the user or an administrator,
  403 otherwise; 404 for an unknown user): `{"Available": <address
  set>, "Linked": bool, "LibraryId": "<N>"|null, "LinkedAt": date|null,
  "LastSync": date|null}`. The key is never sent back.
- `POST` the same with `{"ApiKey": "..."}`: asks rustpiped for the key
  owner's subscriptions first. 400 (`ApiKey` problem) for a blank key,
  no address, or a key rustpiped refuses (401) or another rustpiped
  refusal; 502 when rustpiped is rate-limited, failing or unreachable.
  Then makes the user's "Subscriptions" TV-shows library, or keeps the
  one there is, and answers 200 with the status above. A new key starts
  the feed over (it may belong to another rustpiped user).
- `DELETE` the same (204; 404 when not linked) unlinks and deletes the
  library with its items.
- The "Sync rustpiped subscriptions" task (ours, key `RustpipedSync`,
  every 15 minutes; also run once when a user links) fills each linked
  user's library: a YouTube channel is a `Series`, each year of its
  videos a `Season` (name and `IndexNumber` the year), a video an
  `Episode` (`ParentIndexNumber` the year, `IndexNumber` its place in
  the year by upload, `PremiereDate` the upload time, `RunTimeTicks`
  from `duration`, `Overview` the short description, `DateCreated` when
  rustpiped first saw it). Paths are `rustpiped://<owner>/youtube/...`
  addresses (`LocationType` `Remote`); ids ignore
  `EnableCaseSensitiveItemIds` (YouTube ids are case-sensitive). An
  episode's user data key is its path, so played state stays with the
  video when a late, older video renumbers its year. A scheduled
  premiere or stream is an unaired (virtual) episode dated its start
  until that time passes (the feed does not send it again); a season of
  only such episodes is virtual too. Not synced: Shorts, members-only
  videos, live broadcasts, Twitch (P20.9f). The first sync reads 90
  days of the feed; later ones go on from the stored cursor (or, when
  rustpiped refuses it, from an hour before the last sync); a page
  failing after the first keeps the pages read. A channel no longer
  subscribed loses its series and episodes, unless rustpiped lists no
  channel at all (nothing is synced then). Names, overviews and
  pictures follow rustpiped unless locked; only the sync's own pictures
  (`ImageSource::Remote`) are replaced, uploaded ones stay. Pictures
  are downloaded into `<metadata>/rustpiped/` during the sync (up to
  1000 a run; a failed one keeps its address and is tried again), as
  rustpiped's addresses do not last. Clients hear of changes through
  `LibraryChanged` (the owner's only); no server events are published
  for these items, so plugins and webhooks do not see them.
- Playback of these episodes (P20.9d): `PlaybackInfo` reads the
  video's master playlist (`/x/hls/{id}.m3u8`, kept 5 minutes) and
  answers a remote source (`Protocol` `Http`, `IsRemote`, `Container`
  `hls`, `Path` the master with `maxHeight` set to the tallest variant
  within the client's bitrate limit), whose streams are that variant's
  video (index 0) and its audio (index 1). Clients whose profile takes
  `hls` direct play it (jellyfin-web's does); others get a
  `TranscodingUrl`, and the transcoder reads one variant's playlist
  plus the audio rendition as a second input (`-map 0:0 -map 1:0`),
  never the master, whose streams ffmpeg numbers across all variants.
  `/Videos/{id}/stream?static=true` redirects (307) to the master
  where Jellyfin would proxy. When rustpiped fails, `PlaybackInfo`
  answers `ErrorCode` `NoCompatibleStream` (`RateLimitExceeded` on
  429) and rustpiped's message goes to the log: Jellyfin's answer has
  no field for a message. Item lists' `MediaSources` keep the stored
  `rustpiped://` path (no playlist is read for a list).
- Opening one (`GET /Items/{id}`, P20.9e) reads rustpiped's detail
  (`/x/streams/youtube/{id}`, with the owner's key; kept 30 minutes),
  waiting 2 seconds at most (a slower answer is saved for the next
  opening): the description, HTML turned to text, becomes the
  `Overview` unless locked (the sync's short description only fills an
  empty one); the chapters replace the stored ones, their pictures kept
  as addresses and fetched through the remote image cache when asked
  for (the chapter image task leaves these items alone). Subtitles are
  never stored: at play time they follow the video and audio streams
  (index 2 on) as external `webvtt` tracks whose path is rustpiped's
  address; clients get this server's subtitle URL, which fetches the
  track. The transcoder gets no subtitle streams (no burn-in).
- Live broadcasts (P20.9f): Twitch channels are series too (empty
  while offline). Each sync also reads `/x/live`; a Twitch broadcast
  live now is an episode at `rustpiped://<owner>/twitch/live/<channel
  id>/<broadcast id>` (rustpiped's `live-<startedMs>`), dated its
  start, without run time, until the channel leaves the live list; then
  it is removed (today rustpiped has nothing to play afterwards; VODs
  are P20.9h). "Check rustpiped live broadcasts" (`RustpipedLive`,
  every 2 minutes, rustpiped's own pace) reads each user's `/x/live`
  and runs a sync only when it differs from the last sync's. Playback
  finds the channel's current login in the owner's `/x/live` (logins
  change) and plays `/x/hls/twitch/{login}.m3u8` as an infinite source
  without `maxHeight`. Feed items of Twitch are ignored.
- rustpiped's OpenAPI document (`spec/rustpiped-openapi-2026-12-11.json`)
  allows a null or missing channel `name`, feed item `title` and live
  entry `name` and `title`. We read them as empty and show a stand-in
  (the channel's handle or id, the item's id; a live entry's channel
  name). rustpiped, 2026-12-12: a newly subscribed YouTube channel has
  no name until its first channel fetch (minutes), which the next sync
  picks up. A deleted channel keeps none (`available: false`). Titles
  are null only in theory, except in history.
- History entries: from 2026-12-12 rustpiped sends `service` (always
  `youtube`) and `id`; older instances send only `url` (`/watch?v=<id>`).
  We read `id`, else the `v=` of `url`. An entry is not a feed item:
  its details are those stored when it was first recorded (`title` may
  be null), and `views` and `uploaded` are -1.
- Watch state (P20.9g) is shared with the owner's rustpiped history,
  YouTube only. Pushed in the background: playback progress (every 30
  seconds at most per video) and stops, but not starts (they would
  overwrite rustpiped's resume point); marking played sends the end,
  unplayed forgets the video. Pulled: at each sync, the history down to
  the newest entry read before (`rustpiped_accounts.history_pulled_at`,
  at most 5 pages of 200); and its first 50 entries when the owner
  opens an episode, within the same 2 second wait. An entry wins when
  it is newer than the item's `LastPlayedDate` and moves the position
  by 5 seconds or more; past `MaxResumePct` of the run time it marks the
  video played. Jellyfin's own rules still apply to reports here, so
  stopping early in a video under `MinResumeDurationSeconds` marks it
  played and rustpiped hears the end.
- A user's own library (`libraries.owner_id`) is seen by its owner
  alone, whatever their folder access, and by no one else, administrators
  with every folder included (the owner's libraries join the enabled
  folders; others' are left out of every user query, and every owned
  library out of queries made for no user: API keys, the public
  splashscreen). It is not listed
  by `/Library/VirtualFolders`, never scanned or given trickplay,
  chapter pictures or audio segments, and goes with its owner
  (deleting the user deletes its items in the same statement).

### Stream limit (`/foxden/Streaming/Settings`)

No switch (a safeguard). `streaming.toml`'s `MaxStreamsPerUser` (default
5, 0 = no limit) caps the play sessions one user has transcoded or
remuxed by the server at once: ffmpeg jobs and natively made HLS
playbacks, counted by play session (else device). API keys and direct
plays are not counted. A request that would start one more is 429;
`PlaybackInfo` answers `ErrorCode: RateLimitExceeded` (no sources) when
no source can be played or streamed directly and the user is at the
limit, which jellyfin-web shows as too many streams. A stop report
closes the session's native HLS playback at once, so it stops counting.

## Playback decision corrections

- Audio candidates (`BuildVideoItem`): when the user's "play default
  track" preference narrows the candidates to default-flagged tracks and
  no track is flagged, Jellyfin's list is empty and direct play never
  checks the audio (codec, channels, profile). The selected track is
  checked instead (`video_decision::audio_candidates`). All of
  Jellyfin's StreamBuilder fixtures still pass.

## Response compression (P15.6c, from P20.3)

Jellyfin calls ASP.NET's `AddResponseCompression()` with its defaults:
Brotli and gzip for text, JSON, XML, JavaScript and WebAssembly, and not
over HTTPS (`EnableForHttps` is false). Here (`foxden_server::compression`)
zstd, Brotli and gzip are offered (tower-http prefers zstd, then Brotli,
then gzip, by the client's `Accept-Encoding`) for `text/*`, JSON (and
`+json`), XML, JavaScript, WebAssembly, SVG and HLS playlists of at least
512 bytes; never media, never `206` partial answers. The server has no
TLS of its own (a proxy terminates it), so there is no HTTPS exception.
Web client pages also carry a weak `ETag` and answer `304` to a matching
`If-None-Match`; images already have `Cache-Control: public,
max-age=31536000`, `Last-Modified` and `Vary: Accept`.
