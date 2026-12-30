# External sign-in (ADR 0063)

Local accounts sign in with their Jellyfin password, as always. An
administrator may add external sign-in providers: LDAP directories
(the normal name-and-password form, every app) and OpenID Connect
providers (browser sign-in; other apps use Quick Connect). All are off
until enabled. Setup guides for common directories and providers are
at the end ("Setting up").

## Providers: `/foxden/AuthProviders` (administrators)

| Request | Does |
|---|---|
| `GET /foxden/AuthProviders` | Every provider, oldest first (LDAP providers are tried in this order). |
| `POST /foxden/AuthProviders` | Adds one; answers it as stored. |
| `GET /foxden/AuthProviders/{id}` | One provider. |
| `POST /foxden/AuthProviders/{id}` | Changes the fields given; others are kept. |
| `DELETE /foxden/AuthProviders/{id}` | Removes it and its linked identities (204). |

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
  only `HasSecret`. A change that would send a stored secret to another
  server (LDAP `Url` other than in case or a trailing `/`, `StartTls` or
  `AllowPlaintext`; OIDC `Issuer` other than a trailing `/`) must give
  `Secret` again, or `""`: absent, it is refused (400), so a stolen
  administrator token cannot point a provider at its own host and have
  the server send it the secret (through Test or the next sign-in).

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

`POST /foxden/AuthProviders/{providerId}/Test` (`{Username}` optional)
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
with its box; after a change of address or TLS mode it must be entered
again) and tests the saved settings: for LDAP the connection or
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

A provider disabled (`POST /foxden/AuthProviders/{providerId}` with
`Enabled` false) or deleted (`DELETE`, 200) moves its users to the
default provider (P36.2, ADR 0063). Those without a local password get
a generated one (20 letters and digits, four groups of five), answered
once as `GivenPasswords` `[{UserId, UserName, Password}]` and shown on
the sign-in providers page for the administrator to pass on; it is
not stored anywhere else in the clear. A dashboard save that would move
a user without a password to the default provider keeps their external
one instead.

Such a user's password is the provider's: changing or resetting it
(`/Users/Password`) is refused with 403 (Jellyfin's `InvalidAuthProvider`
answers 204 and changes nothing; jellyfin-web shows the refusal as an
error, which says more), the forgot-password PIN is not
offered to them (answered as for an unknown name), and `HasPassword` is
true, as Jellyfin answers for other providers.

## Linking: `/foxden/Users/{userId}/Identities` (administrators)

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

The server (foxden-auth `OidcClient`, `start_oidc_sign_in`,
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

Anonymous routes (`/foxden/SignIn`) let a web client drive the flow:

- `GET /foxden/SignIn/Providers`: `[{Id, Name}]`, the enabled OIDC
  providers, for buttons.
- `POST /foxden/SignIn/Oidc/{providerId}/Start` with `ReturnTo`: `{Url,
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
  Each client address (IPv6 by its /64) keeps at most 100 sign-ins
  under way (its oldest is forgotten), so one address cannot push out
  others'.
- `POST /foxden/SignIn/Oidc/Finish` with the callback's `State`, `Code`,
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
`foxden_oidc` cookie (`HttpOnly`, `SameSite=Lax`, ten minutes) and the
device id cookie, then sends the browser on. The provider returns to
`web/login/oidc/callback`, which finishes, stores the token cookie as a
password sign-in does and forgets `foxden_oidc`. A provider error, a missing
cookie or a refusal shows the sign-in page with a message.

### Linking one's own account

A signed-in user links their account to an OpenID Connect identity by
signing in at the provider once, and keeps their password: either way
signs them in afterwards.

- `POST /foxden/SignIn/Oidc/{providerId}/Link` with `ReturnTo` and
  `Password` (signed in): as `Start`. The password must be the caller's
  current one, checked as a sign-in is (throttled, logged): 403
  otherwise, so a stolen session token cannot add a lasting way in. A
  user whose `AuthenticationProviderId` names an OIDC provider (enabled
  or not; a user made at a first sign-in there) has none to give: 403
  with a text saying so, before any password check, so it never counts
  as a failed sign-in (counted, a few tries would lock the user out);
  an administrator links them. The sign-in under way remembers the user,
  and asks the provider for `prompt=login`, so the person signs in
  there now rather than riding a provider session someone else left in
  the browser.
- `POST /foxden/SignIn/Oidc/Finish` then answers `{Linked: true, ReturnTo}`
  without starting a session, when the request is signed in as that
  same user (403 when signed in as another, 401 when not signed in: a
  callback carried to another browser links no one). The `AllowedGroup` rule applies; 409 when the person is
  linked to another user there, or the user to another person.
- `DELETE /foxden/SignIn/Oidc/{providerId}/Link` (signed in): 204, 404 when
  not linked, 409 when that provider keeps the user's password (an
  administrator unlinks those, setting a password).
- `GET /foxden/SignIn/Identities` (signed in): `[{ProviderId, ProviderName,
  Subject, LinkedAt, KeepsPassword}]`, the caller's links (disabled
  providers too).

In the web client, Settings, Sign-in (`/web/settings/sign-in`) lists the
enabled providers with Link (and a current-password field) or, when
linked, the permanent id linked and Unlink (not offered when the
provider keeps the password); links to disabled providers are listed
too. A user whose password an enabled OIDC provider keeps (their link
to it says `KeepsPassword`) gets no Link forms, only a note to ask an
administrator. Link goes to the provider as a sign-in does (a `foxden_oidc_link`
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
against the groups claim. `AllowedGroup` applies to everyone,
administrators included: put the administrators' group inside it, or
its members in both.

These guides were checked against the providers' documentation in
December 2026: OpenLDAP 2.6.16, Windows Server 2025, LLDAP 0.6.4,
Authentik 2026.11, Keycloak 26.8 and Authelia 4.39.28.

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
  `memberof` overlay or with `dynlist`
  (`dynlist-attrset groupOfURLs memberURL member+memberOf@groupOfNames`).
  By default only `groupOfNames` groups (`member`) count;
  `groupOfUniqueNames` needs the overlay configured for it
  (`memberof-group-oc`, `memberof-member-ad`). `posixGroup` groups
  (`memberUid`) never appear, so a group rule naming one matches
  nobody. The overlay updates `memberOf` when a group changes, so groups
  that existed before it was enabled must be rewritten; `dynlist`
  computes it at each search and has no such gap.
- `memberOf` and `entryUUID` are operational attributes. The server
  asks for them by name, so a directory's access rules must let the
  search account read them.
  Example group: `cn=jellyfin-users,ou=groups,dc=example,dc=com`.

### LDAP: Active Directory

- `Url`: `ldaps://dc1.ad.example.com` (636), or `ldap://` on 389
  with `StartTls`. Both need a certificate on the domain controller
  (Server Authentication usage, the DC's name in it); there is none
  until AD CS issues one or one is imported. Windows Server 2025
  domain controllers require LDAP signing by default, which refuses
  simple binds without TLS whatever `AllowPlaintext` says; older ones
  accept them unless signing was turned on.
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

- `Url`: `ldaps://lldap.example.com:6360` (LDAPS is off until
  `ldaps_options` is enabled in LLDAP with a certificate), or
  `ldap://lldap:3890` with `AllowPlaintext` when LLDAP runs beside the
  server on the same host's container network.
- `BindDn`: a user in the `lldap_strict_readonly` group, for example
  `uid=jellyfin,ou=people,dc=example,dc=com`.
- `BaseDn`: `ou=people,dc=example,dc=com`.
- `UserFilter`: `(uid={username})`. `UsernameAttribute`: `uid`.
  `SubjectAttribute`: `entryUUID`.
- Groups: `cn=jellyfin_users,ou=groups,dc=example,dc=com` (LLDAP fills
  `memberOf`). For administrators, `cn=lldap_admin,ou=groups,...` or a
  group of your own as `AdminGroup`.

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

- Applications, Applications, New Application, with provider type
  OAuth2/OIDC. Client type Confidential (the default). Under Redirect
  URIs, add the callback address with matching mode Strict: always fill
  it in, or Authentik keeps the first address it is sent.
- Choose an Authorization flow (required), for example
  `default-provider-authorization-implicit-consent`. To limit who may
  sign in, bind groups or policies to the application, or use
  `AllowedGroup`.
- Choose a Signing Key, for example the self-signed certificate, and
  leave the Encryption Key empty. Without a signing key, Authentik
  signs ID tokens with HS256 and the client secret, which the server
  refuses. With an encryption key, it sends encrypted tokens (JWE),
  which the server cannot read.
- Subject mode defaults to a hash of the user's id, so `sub` (the
  `Subject` to link by) is that hash, not the user name. Modes based
  on the user name or email make `sub` change when those change; keep
  the default.
- `Issuer`: `https://authentik.example.com/application/o/<slug>/`,
  with the application's slug and the trailing slash Authentik
  publishes.
- `Scopes`: `openid profile`. Authentik's profile scope carries
  `preferred_username` and `groups` (group names), in the ID token by
  default.
- Authentik's own Jellyfin page recommends its LDAP outpost (for
  stock Jellyfin, which lacks OpenID Connect). That also works here,
  with the LDAP settings above.

### OpenID Connect: Keycloak

- In the realm: Clients, Create client, client type OpenID Connect.
  Capability config: Client authentication on, Standard flow checked.
  Login settings: Valid redirect URIs is the exact callback address.
  The secret is on the client's Credentials tab. Optionally set
  Advanced, PKCE method to S256 to require PKCE (the server always
  sends it).
- `Issuer`: `https://keycloak.example.com/realms/<realm>`, without a
  trailing slash. Keycloak before 17, or one started with
  `--http-relative-path=/auth`, has `/auth` before `/realms`.
- Groups: Clients, the client, Client scopes, `<client>-dedicated`,
  Add mapper, By configuration, Group Membership. Token Claim Name
  `groups` (it has no default), Full group path off (it defaults to on,
  which gives `/parent/child` paths, not names), Add to ID token on.
  With full paths off, two nested groups of the same name look alike.
  Do not ask for the `microprofile-jwt` scope: its `groups` claim lists
  realm roles, not groups.
- `preferred_username` comes with the `profile` scope, a default scope
  of every client.

### OpenID Connect: Authelia

The provider itself needs `hmac_secret` and a `jwks` RSA key (2048
bits or more, `RS256`), which signs ID tokens with RS256 as the server
needs. Then a client:

```yaml
identity_providers:
  oidc:
    hmac_secret: 'a-random-string-of-64-or-more-characters'
    jwks:
      - key_id: 'main'
        algorithm: 'RS256'
        use: 'sig'
        key: |
          -----BEGIN PRIVATE KEY-----
          ...
          -----END PRIVATE KEY-----
    clients:
      - client_id: 'jellyfin'
        client_name: 'Jellyfin'
        # The digest from:
        #   authelia crypto hash generate pbkdf2 --variant sha512 --random --random.length 72 --random.charset rfc3986
        # It prints the secret too: that goes in the provider's secret
        # field in the dashboard.
        client_secret: '$pbkdf2-sha512$310000$...'
        public: false
        authorization_policy: 'two_factor'
        require_pkce: true
        pkce_challenge_method: 'S256'
        redirect_uris:
          - 'https://media.example.com/web/login/oidc/callback'
        scopes: ['openid', 'profile', 'groups']
        response_types: ['code']
        grant_types: ['authorization_code']
        token_endpoint_auth_method: 'client_secret_basic'
        id_token_signed_response_alg: 'RS256'
        userinfo_signed_response_alg: 'none'
```

- `Issuer`: Authelia's own address, `https://auth.example.com`, without
  a trailing slash. Its discovery document names the issuer from the
  forwarded headers; behind a proxy, `X-Forwarded-Proto` and
  `X-Forwarded-Host` must match the public address, or the issuer check
  fails.
- `Scopes`: `openid profile groups`. Since 4.39, Authelia puts
  `preferred_username` and `groups` only in userinfo, not in the ID
  token, and the server reads them from there. No claims policy is
  needed.
- Linking an account asks for a fresh sign-in (`prompt=login`); Authelia
  then shows its consent screen as well.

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
