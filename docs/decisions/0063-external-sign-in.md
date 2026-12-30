# 0063. External sign-in: LDAP, then OIDC

## Context

Jellyfin signs users in with a local password only; LDAP and single
sign-on come from third-party plugins, which cannot run here (ADR
0061). Both are built in, optional and off by default.
Local accounts, including those imported from Jellyfin with their
password hashes (ADR 0059), stay the default and keep working beside
them.

Every Jellyfin client knows `POST /Users/AuthenticateByName` (a name
and a password). Many also know Quick Connect (the app shows a code; a
signed-in user approves it). Only a browser can follow an OpenID
Connect redirect.

The user decided (2026-12-10): LDAP first, then OIDC (no SAML); an
external identity is tied to an account by the provider's permanent id,
and an existing local account is linked only by an administrator;
accounts may be made on first sign-in; clients with only a
name-and-password form use Quick Connect once a user signs in through
OIDC.

## Decision

**Providers.** An administrator adds sign-in providers (kind `Ldap` or
`Oidc`, a name, enabled, settings), kept in the database. Secrets (the
LDAP search account's password, the OIDC client secret) are write-only:
the API never returns them. `GET /Auth/Providers` lists `Default` and
each enabled provider (its `Id` is the user's
`AuthenticationProviderId`).

**Identities.** A table links `(provider, subject)` to a user, unique
both ways per provider. The subject is permanent: LDAP's
`entryUUID`/`objectGUID` (the attribute is configurable), OIDC's
`sub` (a provider names one issuer, whose `iss` every token must carry;
amended 2026-12-10, P19.3f: `iss` + `sub` before). An OIDC sign-in
never links an existing user by its name claim, even one given the
provider: `preferred_username` may be the person's to change. Never a user name or an email address: those can change
or be chosen by the user at the identity provider.

**Signing in by name and password** (`AuthenticateByName`):
1. A local user of that name whose `AuthenticationProviderId` is
   `Default` signs in with the local password, as now. Its name is
   never looked up in LDAP, so a look-alike directory entry cannot take
   it over.
2. Otherwise, each enabled LDAP provider (in order) searches for the
   name (service account and filter, then a bind as the found entry
   with the password; the directory checks the password). On success
   the subject is looked up in the identity table:
   - linked: that user signs in;
   - not linked and no local user has that name: a new user is made if
     the provider allows it (below);
   - not linked but a local user has that name: refused, and the
     server log says an administrator must link them.
3. Jellyfin's rules apply as before: disabled users, remote access,
   access schedules, failed-attempt throttling and lockout.

A linked user's local password is not used (Jellyfin's
`AuthenticationProviderId` semantics). Users imported from Jellyfin
whose provider was the LDAP plugin are kept as they are and linked by
an administrator like any other account.

**Linking.** An administrator links a user to an identity on the user's
page (it resolves the name to the subject through the provider), or
unlinks it (the user then needs a local password again). Choosing a
provider as a user's authentication provider (our dashboard, or
jellyfin-web's user editor, which offers `/Auth/Providers`) is also an
administrator's link: that user's name is looked up at their next
sign-in, and the subject the directory vouches for is linked to them
then, if the entry's user name is the user's own (amended 2026-12-10,
P19.3b). Signed in,
a user may link their own account to an OIDC identity by signing in
with it once from their profile, and unlink it there. Such a link alone
lets them sign in through that provider, and they keep their password
(amended 2026-12-10, P19.3g2): an LDAP link still needs the directory as
the user's authentication provider, since it checks the password, but an
OIDC sign-in vouches for the person by itself (so an identity left
behind when an administrator set a user's provider back to the default
now signs them in: unlinking is what revokes). Linking one's own account
asks for the current password and sends the provider `prompt=login`. A
user cannot unlink the provider that keeps their password; an
administrator does that.

**New users.** Per provider, off by default: make an account on first
sign-in with the server's default new-user policy, named after the
directory's or token's user name (refused if taken). Optional group
rules per provider: only members of a group may sign in; members of
another become administrators. Group rules are checked at each sign-in,
so removing someone from the group takes effect at their next one
(existing tokens are not revoked; the administrator can sign them out).

**LDAP.** `ldaps://` or StartTLS with certificate checks; plain LDAP
only with an explicit setting. Password changes and resets for LDAP
users are refused (the directory owns the password). Built on `ldap3`
(MIT/Apache-2.0). Tests use an in-process LDAP server built on
`ldap3_proto` (MPL-2.0), so they need no container.

**OIDC.** Authorization code flow with PKCE as a confidential client,
discovery from the issuer URL, ID token checks (signature from JWKS,
`iss`, `aud`, `exp`, nonce). The user name and groups come from
configurable claims. Our web client's sign-in page shows a button per
OIDC provider; the callback issues a normal Jellyfin access token.
(Amended 2026-12-10, P19.3g: no jellyfin-web credentials page. This
server serves its own client at `/web` in jellyfin-web's place (ADR
0032), so a jellyfin-web hosted elsewhere runs on another origin whose
`localStorage` a page here cannot write; it signs in with Quick Connect
like other apps.) A user who
signed in only through OIDC has no password, so other apps sign in with
Quick Connect. Built on `reqwest` and `ring` (both already in the
build), with no OpenID Connect library (decided in P19.3f: the flow,
discovery and JWS checks are small, and `openidconnect` would bring a
second HTTP and crypto stack).

## Consequences

- Nothing changes for servers that add no provider.
- Clients need no change: LDAP users use the normal form, OIDC users
  use the web or Quick Connect.
- A matching name never links accounts by itself; an administrator
  links existing accounts once.
- Tokens issued through a provider are normal Jellyfin tokens: revoking
  them works as for any other token.

## Amendment (2026-12-30, P36.2): a provider that goes leaves no empty password

A provider's users have no local password, and Jellyfin's default
provider lets a user without one in with an empty password. The
seventh audit found two ways a provider's user could end up there:
removing the provider and then giving them the default provider, and
stock jellyfin-web, which lists only enabled providers and so posts the
default provider for a disabled one on any save of the user's page.

- Turning a provider off (`POST /foxden/AuthProviders/{id}` with
  `Enabled: false`) or removing it gives each user whose password it
  keeps the local password instead, and a generated one (four groups of
  five letters and digits, about 98 bits) to those with none stored. The
  answer lists them once (`GivenPasswords`; the removal answers 200 with
  the list instead of 204) and the dashboard's page shows them for the
  administrator to pass on. Turned on again, the provider's former users
  stay local until linked again (the owner chose generated passwords over
  refusing the change).
- `POST /Users/{userId}/Policy` never moves a provider's user without a
  local password to the default provider: their stored provider stays.
  This covers users of providers removed before this change, and the
  LDAP plugin's id imported from Jellyfin.
