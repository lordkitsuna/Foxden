# External sign-in (ADR 0063)

Local accounts sign in with their Jellyfin password, as always. An
administrator may add external sign-in providers: LDAP directories
(the normal name-and-password form, every app) and OpenID Connect
providers (browser sign-in; other apps use Quick Connect). All are off
until enabled. The setup guides come with P19.3h.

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
