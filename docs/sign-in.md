# External sign-in (ADR 0063)

Local accounts sign in with their Jellyfin password, as always. An
administrator may add external sign-in providers: LDAP directories
(the normal name-and-password form, every app) and OpenID Connect
providers (browser sign-in; other apps use Quick Connect). All are off
until enabled. Setup guides for common directories and providers are
at the end ("Setting up").

## Providers: `/rs/AuthProviders` (administrators)

| Request | Does |
|---|---|
| `GET /rs/AuthProviders` | Every provider, oldest first (LDAP providers are tried in this order). |
| `POST /rs/AuthProviders` | Adds one; answers it as stored. |
| `GET /rs/AuthProviders/{id}` | One provider. |
| `POST /rs/AuthProviders/{id}` | Changes the fields given; others are kept. |
| `DELETE /rs/AuthProviders/{id}` | Removes it and its linked identities (204). |

A provider:

```json
{"Id": "...", "Kind": "Ldap", "Name": "Office directory", "Enabled": false,
 "Settings": {...}, "HasSecret": true, "CreatedAt": "..."}
```

- `Kind` (`Ldap` or `Oidc`) is set when adding and cannot change.
- `Enabled` is false for a new provider unless given.
- `Settings` (an object) is replaced whole when given; absent fields
  take their defaults, unknown ones are refused (400 naming the
  problems); text is trimmed. Absent or `null` keeps the stored
  settings.
- `Secret` (the LDAP search account's password, or the OIDC client
  secret) is write-only: absent keeps it, `""` removes it; answers say
  only `HasSecret`.

LDAP settings (defaults in brackets): `Url` (`ldaps://` or `ldap://`),
`StartTls` [false], `AllowPlaintext` [false; an `ldap://` URL needs
StartTLS or this], `BindDn` [empty: search anonymously], `BaseDn`
(required), `UserFilter` [`(uid={username})`], `UsernameAttribute`
[`uid`], `SubjectAttribute` [`entryUUID`; Active Directory:
`objectGUID`], `AllowedGroup`, `AdminGroup` [empty], `CreateUsers`
[false].

LDAP `Url` is a server only: no user, path, query or fragment; a
`UserFilter`'s parentheses must pair up.

OIDC settings: `Issuer` (`https://`; `http://` only for `localhost`,
`127.0.0.1` or `[::1]`; no user information, query or fragment), `ClientId` (required), `Scopes` [`openid`, `profile`;
must include `openid`], `UsernameClaim` [`preferred_username`],
`GroupsClaim` [`groups`], `AllowedGroup`, `AdminGroup` [empty],
`CreateUsers` [false].

`GET /Auth/Providers` (Jellyfin's) lists `Default`, then each enabled
provider by name, its `Id` being the provider's GUID without dashes: the
`AuthenticationProviderId` of the users it signs in.

`POST /rs/AuthProviders/{providerId}/Test` (`{Username}` optional)
tests a provider's saved settings, enabled or not: an LDAP provider
connects, binds its search account and reads its base DN, or looks the
name up and answers the entry (`Dn`, `Subject`, `Username`, `Groups`).
200 for any outcome of the test, `{Success, Message, Entry}` (OIDC
providers answer that they cannot be tested yet); 404 for an unknown
provider.

## The dashboard

Dashboard, Sign-in providers (`/web/dashboard/signin`) lists the
providers with Edit, Enable or Disable and Delete, and adds an LDAP
directory or an OpenID Connect provider. A provider's page edits its
settings and secret (never shown; left blank it is kept, or removed
with its box) and tests the saved settings: for LDAP the connection or
a name looked up; for OpenID Connect the discovery document and keys,
fetched afresh (the issuer, the number of keys and whether there is a
userinfo endpoint are shown). A user's page has a Sign-in
tab: the identities they are linked to, each unlinked with the local
password they get (also offered for a provider the user signs in
through without an identity, such as a deleted one), and a form
linking one by directory name or permanent id. Their Password tab says
the provider keeps the password instead of offering a change.

## Signing in through LDAP

`POST /Users/AuthenticateByName` (every client's sign-in form):

1. A local user of that name with Jellyfin's default provider signs in
   with the local password; the directory is never asked about the name.
2. A local user whose provider is an enabled LDAP provider is checked
   by that directory (search, then a bind as the entry found). The
   first time it vouches for the user with an entry whose user name
   (`UsernameAttribute`) is the user's own, the entry's permanent id is
   linked to them (an administrator chose the provider for them); after
   that only the linked entry signs them in. An entry of another name
   (a filter that also matches mail addresses, say) is never linked by
   itself: an administrator links it.
3. No local user of that name: the enabled LDAP providers are asked,
   oldest first; the first that accepts the name and password decides,
   and the user linked to the entry signs in (if that user still uses
   the provider). Nobody linked: with `CreateUsers`, a new user is made,
   named as the directory names the person (`UsernameAttribute`),
   signing in through the provider and linked to the entry, in one
   transaction (refused when a user of that name exists, so an
   administrator links them, or when the directory's name is not a
   valid user name); without it, refused.

An empty password is refused before the directory is asked (a name with
an empty password is an "unauthenticated bind" directories accept). A
filter that finds several entries refuses. With `AllowedGroup` set, only
entries whose `memberOf` lists it are accepted. A check (connect,
search, bind) gets 15 seconds. In step 2 a wrong password counts towards
the user's lockout as for local passwords; a directory that cannot be
reached, or a link an administrator must sort out, refuses without
counting (and is logged).

With `AdminGroup` set, an LDAP user is made an administrator, or stops
being one, at each sign-in that passes the access checks (disabled,
remote access, schedules), as the group's `memberOf` membership says;
with it go content deletion and remote control of other users, as for
the first administrator. The last administrator is never demoted. A
directory that does not fill `memberOf` demotes every LDAP user of the
provider (but the last administrator): leave `AdminGroup` empty there. A new user is announced (`UserCreated`, the
activity log) like one an administrator adds.

## Users and providers

A user whose `AuthenticationProviderId` is not Jellyfin's default
provider never signs in with a local password. When that provider is
unknown or disabled (for example users imported from a Jellyfin that
used the LDAP plugin, before an administrator sets them up here), the
sign-in is refused, as Jellyfin refuses with its `InvalidAuthProvider`.
Quick Connect still works for them.

Such a user's password is the provider's: changing or resetting it
(`/Users/Password`) is refused with 403 (Jellyfin's `InvalidAuthProvider`
answers 204 and changes nothing; jellyfin-web shows the refusal as an
error, which says more), the forgot-password PIN is not
offered to them (answered as for an unknown name), and `HasPassword` is
true, as Jellyfin answers for other providers.

## Linking: `/rs/Users/{userId}/Identities` (administrators)

- `GET`: the user's identities, `[{ProviderId, ProviderName, Subject,
  LinkedAt}]`, in the providers' order.
- `POST` `{ProviderId, Username}` (an LDAP provider looks the name up
  as its search account sees it, enabled or not) or `{ProviderId,
  Subject}` (the provider's permanent id for the person): links them,
  makes the provider the user's and removes their local password, in
  one transaction; the same link again is a link (the provider is made
  theirs again). 400 for an
  unknown provider or a name the directory does not find once, 409 when
  the identity or the user is linked there already, 502 when the
  directory cannot be asked.
- `DELETE /{providerId}`, body `{NewPw}` (required, not blank):
  unlinks, and a user whose provider that is (named in any case, with
  or without dashes; linked or not, so users of a deleted provider or
  imported from Jellyfin's LDAP plugin are repaired here too) gets
  Jellyfin's default provider with `NewPw` as their local password:
  never none, so no one signs in with an empty password. 204, or 404
  when neither applies.

A linked user signs in by the directory's name: the provider is asked
for the name given, and the entry it finds must be the linked one. A
user linked to an entry of another name (local `erin`, directory
`gina`) signs in as `gina`; signing in as `erin` asks the directory for
`erin`.

## Signing in through OpenID Connect

The server (jf-auth `OidcClient`, `start_oidc_sign_in`,
`finish_oidc_sign_in`) uses the authorization code flow with PKCE
(S256), `state` and `nonce`:

1. Discovery from `{Issuer}/.well-known/openid-configuration`; the
   document's `issuer` must be the configured one (a trailing `/`
   aside), and its endpoints `https://` (or `http://` to this machine).
   Discovery and keys are kept an hour per provider; the keys are
   fetched again once when a token names a key they lack.
2. Beginning: the browser goes to the authorization endpoint with the
   scopes (`openid` always among them), a random `state`, `nonce` and
   PKCE challenge. A sign-in under way is kept in memory for ten
   minutes and ends once (a restart forgets them); past 10 000 (counting
   sign-ins just ended) the oldest is forgotten. Beginning also gives a binding secret for the
   browser to keep in an `HttpOnly` cookie: the callback must bring it
   (or a callback address carried to another browser would sign that
   browser in, login CSRF). A callback `iss` parameter (RFC 9207) must be
   the provider's issuer, and is required when its discovery document
   says it sends one.
3. The callback's code is exchanged at the token endpoint, the client
   authenticated with HTTP Basic (the secret), or as a public client
   with PKCE alone when there is no secret.
4. The ID token's signature is checked against the provider's keys
   (RS256/384/512, PS256/384/512, ES256/384, EdDSA; never `none` or
   HMAC; a key's `alg`, when given, must be the token's; a `crit`
   header is refused), then `iss`, `aud` (the client id among them),
   `azp` (required with several audiences), `exp` and `iat` (both
   required, a minute's leeway, fractions allowed) and `nonce`. When
   the user name or groups claim is missing, userinfo is asked (its
   `sub` must match; it adds claims, never replaces the token's).
5. `AllowedGroup` is checked against the groups claim (names compared
   exactly); the person is the provider's `sub`: the user linked to
   it (whichever provider keeps that user's password: a link is
   enough); else, when no user has the claimed name, a new user with
   `CreateUsers`; else refused. Unlike LDAP, a claimed name never links
   an existing user, not even one an administrator gave the provider:
   `preferred_username` is often the person's to change (OpenID Connect
   Core 5.7), so an administrator links by `Subject`. `AdminGroup` is
   followed, and the access checks (disabled, remote access, schedules)
   apply as for a password.

An administrator links a person by `Subject`: the provider's `sub`.
### Over the API and in the web client

Anonymous routes (`/rs/SignIn`) let a web client drive the flow:

- `GET /rs/SignIn/Providers`: `[{Id, Name}]`, the enabled OIDC
  providers, for buttons.
- `POST /rs/SignIn/Oidc/{providerId}/Start` with `ReturnTo`: `{Url,
  Binding}`. The provider sends people back to the provider's
  `RedirectUri` setting, never to an address taken from the request: a
  forged `Host` would otherwise choose where codes go, and an attacker
  holding the state and binding of a sign-in he began could finish it
  with a victim's code at a provider that accepts loose redirect
  addresses. Register exactly
  `https://<host><BaseUrl>/web/login/oidc/callback` there (never a
  pattern) and give the same value as `RedirectUri`. 404 for no
  enabled OIDC provider, 400 for a `ReturnTo` over 2048 bytes, 429 when
  the login throttle holds the address back, 502 when discovery fails.
  Each client address keeps at most 100 sign-ins under way (its oldest
  is forgotten), so one address cannot push out others'.
- `POST /rs/SignIn/Oidc/Finish` with the callback's `State`, `Code`,
  `Iss` and the `Binding`: `AuthenticateByName`'s answer plus
  `ReturnTo`; the authorization header names the client and device. 401
  when unknown, used, from another browser, refused or matched to no
  user; 502 when the provider cannot be reached. Refusals count for the
  login throttle and are logged as failed logins (`AuthenticationFailed`,
  named as the provider names the person). `ReturnTo` comes back as
  given: a client checks it before following it (the web client keeps
  it to its own `/web/` pages).

The web client's sign-in page shows "Sign in with {name}" per provider;
the button posts to `web/login/oidc/{id}`, which keeps `Binding` in the
`jf_oidc` cookie (`HttpOnly`, `SameSite=Lax`, ten minutes) and the
device id cookie, then sends the browser on. The provider returns to
`web/login/oidc/callback`, which finishes, stores the token cookie as a
password sign-in does and forgets `jf_oidc`. A provider error, a missing
cookie or a refusal shows the sign-in page with a message.

### Linking one's own account

A signed-in user links their account to an OpenID Connect identity by
signing in at the provider once, and keeps their password: either way
signs them in afterwards.

- `POST /rs/SignIn/Oidc/{providerId}/Link` with `ReturnTo` and
  `Password` (signed in): as `Start`. The password must be the caller's
  current one, checked as a sign-in is (throttled, logged): 403
  otherwise, so a stolen session token cannot add a lasting way in. A
  user whose password an OIDC provider keeps has none to give: an
  administrator links them. The sign-in under way remembers the user,
  and asks the provider for `prompt=login`, so the person signs in
  there now rather than riding a provider session someone else left in
  the browser.
- `POST /rs/SignIn/Oidc/Finish` then answers `{Linked: true, ReturnTo}`
  without starting a session, when the request is signed in as that
  same user (403 when signed in as another, 401 when not signed in: a
  callback carried to another browser links no one). The `AllowedGroup` rule applies; 409 when the person is
  linked to another user there, or the user to another person.
- `DELETE /rs/SignIn/Oidc/{providerId}/Link` (signed in): 204, 404 when
  not linked, 409 when that provider keeps the user's password (an
  administrator unlinks those, setting a password).
- `GET /rs/SignIn/Identities` (signed in): `[{ProviderId, ProviderName,
  Subject, LinkedAt, KeepsPassword}]`, the caller's links (disabled
  providers too).

In the web client, Settings, Sign-in (`/web/settings/sign-in`) lists the
enabled providers with Link (and a current-password field) or, when
linked, the permanent id linked and Unlink (not offered when the
provider keeps the password); links to disabled providers are listed
too. Link goes to the provider as a sign-in does (a `jf_oidc_link`
cookie marks it, so a failure returns to this page), and the callback
returns to the page.

Since P19.3g2 an OIDC identity row signs its user in whatever their
`AuthenticationProviderId`: an administrator who wants to stop someone
signing in through a provider unlinks them (the user's Sign-in tab),
rather than only setting their provider back to the default.

## Setting up

Add a provider in Dashboard, Sign-in providers, save it and press Test.
The test runs from the server, with the saved settings, so it shows
what the server reaches. For LDAP it binds and searches; give a user
name to see the entry it finds. For OpenID Connect it reads only the
discovery document and keys. The client id, the secret and the
redirect address are first used at a sign-in, so try one sign-in
before telling people. The values below are starting points: names,
ports and paths differ from one installation to the next.

TLS certificates (`ldaps://`, StartTLS, an `https://` issuer) are
checked against the system's trust store. A directory or provider with
a certificate from a private CA (Active Directory Certificate Services,
a home-lab CA) fails until that CA is added to the trust store of the
host or container the server runs in.

`AllowPlaintext` sends passwords unencrypted. Use it only when the
directory is on the same machine, or reached over a network link
nobody else shares (a container network on the same host).

Group rules (`AllowedGroup`, `AdminGroup`) are optional. With LDAP they
are group DNs, matched against the entry's `memberOf` values (any
case). With OpenID Connect they are group names, matched exactly
against the groups claim.

### LDAP: OpenLDAP

- `Url`: `ldaps://ldap.example.com` (port 636), or `ldap://` with
  `StartTls`.
- `BindDn`: a read-only search account, for example
  `cn=jellyfin,ou=services,dc=example,dc=com`, and its password as the
  secret. Leave it empty if the directory allows anonymous search.
- `BaseDn`: `ou=people,dc=example,dc=com`.
- `UserFilter`: `(&(objectClass=inetOrgPerson)(uid={username}))`.
- `UsernameAttribute`: `uid`. `SubjectAttribute`: `entryUUID`.
- Group rules read `memberOf`, which OpenLDAP fills only with the
  `memberof` overlay (deprecated since 2.5) or `dynlist` with its
  memberOf emulation. Either way only `groupOfNames` and
  `groupOfUniqueNames` groups count. `posixGroup` groups (`memberUid`)
  never appear, so a group rule naming one matches nobody. The overlay
  also does not fill in memberships made before it was enabled.
  Example: `cn=jellyfin-users,ou=groups,dc=example,dc=com`.

### LDAP: Active Directory

- `Url`: `ldaps://dc1.ad.example.com` (636). Domain controllers often
  refuse simple binds without TLS, and serve LDAPS only once they have
  a certificate (none by default; AD CS or an imported one).
- `BindDn`: a service account, as a DN
  (`CN=svc-jellyfin,OU=Service Accounts,DC=ad,DC=example,DC=com`).
- `BaseDn`: `DC=ad,DC=example,DC=com`, or an OU below it.
- `UserFilter`:
  `(&(objectCategory=person)(objectClass=user)(sAMAccountName={username}))`.
  Adding `(!(userAccountControl:1.2.840.113556.1.4.803:=2))` leaves out
  disabled accounts.
- `UsernameAttribute`: `sAMAccountName`. `SubjectAttribute`:
  `objectGUID`. It is binary and kept as hex of its raw bytes. That is
  not the GUID string AD tools show, whose first three parts are byte
  swapped. To link a user by hand, give their name (looked up) rather
  than typing the GUID.
- `memberOf` lists direct groups only, and never the primary group
  (Domain Users), so a group rule naming that matches nobody. For
  nested groups, put the rule
  in the filter instead of `AllowedGroup`:
  `(memberOf:1.2.840.113556.1.4.1941:=CN=Jellyfin,OU=Groups,DC=ad,DC=example,DC=com)`.

### LDAP: LLDAP

- `Url`: `ldaps://lldap.example.com:6360`, or `ldap://lldap:3890`
  with `AllowPlaintext` when LLDAP runs beside the server on the same
  host's container network.
- `BindDn`: a user in the `lldap_strict_readonly` group, for example
  `uid=jellyfin,ou=people,dc=example,dc=com`.
- `BaseDn`: `ou=people,dc=example,dc=com`.
- `UserFilter`: `(uid={username})`. `UsernameAttribute`: `uid`.
  `SubjectAttribute`: `entryUUID`.
- Groups: `cn=jellyfin_users,ou=groups,dc=example,dc=com` (LLDAP fills
  `memberOf`).

### OpenID Connect, on every provider

- Register a confidential web application (client) with the redirect
  URI `https://<host><BaseUrl>/web/login/oidc/callback`, exactly as
  people reach the server. Give the same value as `RedirectUri`.
- `ClientId` and the client secret (the secret field) come from the
  provider. The server authenticates with HTTP Basic
  (`client_secret_basic`) and always uses PKCE with S256.
- `Scopes`: `openid profile`, and `groups` where the provider needs it
  for the groups claim. `UsernameClaim` is usually
  `preferred_username`, and `GroupsClaim` is `groups`. Claims missing
  from the ID token are read from the userinfo endpoint.
- Existing users are not matched by name. Link them on their Sign-in
  tab by `Subject` (the provider's `sub`), or let them link themselves
  in Settings, Sign-in. With `CreateUsers`, new people get an account.

### OpenID Connect: Authentik

- Create an OAuth2/OpenID provider (confidential client, redirect URI
  as above, strict match) and an application using it.
- Choose a Signing Key, for example the self-signed certificate, and
  leave the Encryption Key empty. Without a signing key, Authentik
  signs ID tokens with HS256 and the client secret, and the server
  refuses HMAC-signed tokens.
- `Issuer`: `https://authentik.example.com/application/o/<slug>/`,
  with the application's slug and the trailing slash Authentik
  publishes.
- `Scopes`: `openid profile email`. Authentik's profile scope carries
  `preferred_username` and `groups` (group names).

### OpenID Connect: Keycloak

- In the realm, create an OpenID Connect client with Client
  authentication on and Standard flow on. The valid redirect URI is the
  exact callback address.
- `Issuer`: `https://keycloak.example.com/realms/<realm>`.
- Groups: add a "Group Membership" mapper to the client (or a client
  scope it uses), with token claim name `groups`, "Full group path" off
  (so names, not paths, are compared), and "Add to ID token" on.
- `preferred_username` comes with the `profile` scope.

### OpenID Connect: Authelia

Under `identity_providers.oidc.clients`:

```yaml
- client_id: 'jellyfin'
  client_name: 'Jellyfin'
  # A hash of the secret (authelia crypto hash generate); the plain
  # secret goes in the provider's secret field in the dashboard.
  client_secret: '$pbkdf2-sha512$...'
  public: false
  authorization_policy: 'two_factor'
  require_pkce: true
  pkce_challenge_method: 'S256'
  redirect_uris:
    - 'https://media.example.com/web/login/oidc/callback'
  scopes: ['openid', 'profile', 'groups']
  token_endpoint_auth_method: 'client_secret_basic'
```

- `Issuer`: Authelia's own address, `https://auth.example.com`.
- `Scopes`: `openid profile groups`. Authelia may put these claims in
  userinfo rather than in the ID token. The server reads them from
  there.

### Other apps: Quick Connect

LDAP users sign in to every app with their directory password. People
who sign in only through OpenID Connect have no password for the apps,
so they use Quick Connect (on by default, in Dashboard, General):

1. The app (a TV, a phone app) offers Quick Connect and shows a code.
2. In the web client, signed in, Settings, Quick Connect
   (`/web/settings/quick-connect`): enter the code and Authorize. Only
   the server's own pages may post this form (`Sec-Fetch-Site:
   same-origin`, not merely same-site). Approving someone else's code
   would sign their device in as you.
3. The app is signed in as that user.
