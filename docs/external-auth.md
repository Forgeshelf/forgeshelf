# External sign-in: LDAP, OIDC and OAuth2

> **Status**: OIDC, GitHub and direct LDAP sign-in are available (settings in [configuration.md](configuration.md)); `task test:oidc` runs OIDC end to end against Dex, `task test:ldap` LDAP against lldap, both in podman. Group rules are edited on the Users page (API in [reference.md](reference.md)); with GitHub, groups are organizations (`acme`) and teams (`acme/ops`).

Exploration for phase 8b: can Forgeshelf accounts come from an identity provider, and how? This document covers what exists today, the options, how identities would map to roles and grants, the security points, and closes with a recommendation and its tasks.

## Today

- **Local accounts** (`users`): user name, display name, Argon2id password hash, role `admin` or `user`, disabled date.
- **Sessions**: after `POST /api/v1/auth/login`, a JWT in the httpOnly `forgeshelf_session` cookie, valid `JWT_TTL_HOURS`, carrying the user id and the account's session epoch. Every request reloads the user, so a disabled account loses access at once. Signing out, a new password, and disabling or enabling the account bump the epoch, which ends every session issued before: a stolen session does not come back when the account is enabled again.
- **Permissions**: instance administrators pass every check; other users get `grants` (`read`, `maintain`, `admin` on the instance, a shelf or a source), loaded into casbin.
- **Read tokens** for package clients: HTTP Basic, created by a user (`created_by`), invalid once that user is disabled.
- **API tokens** for automation: `Authorization: Bearer fsa_…`, limited to their scope and to their creator's current grants, invalid once that user is disabled.

Package clients (apt, dnf, F-Droid) only speak HTTP Basic: whatever the sign-in method, **read tokens stay** the way clients authenticate. External sign-in concerns the web interface and the API.

## Options

### OIDC (OpenID Connect)

Authorization code flow with PKCE. The user signs in at the provider, comes back with a code, Forgeshelf exchanges it for an ID token, checks its signature (the provider's published keys), issuer, audience, expiry and nonce, and opens its usual session.

- **Covers**: Keycloak, Authentik, Authelia, Zitadel, Dex, Kanidm, Forgejo and Gitea, GitLab, Google, Microsoft Entra ID, Okta. Organizations with an LDAP or Active Directory directory usually expose it through one of these, so OIDC reaches LDAP users too, without Forgeshelf ever seeing a password.
- **Library**: [`openidconnect`](https://crates.io/crates/openidconnect) 4.1.0 (October 2026), on [`oauth2`](https://crates.io/crates/oauth2) 5.0.0. It handles discovery (`/.well-known/openid-configuration`), PKCE, nonce, ID token validation and the JWKS keys (RSA, ECDSA P-256, Ed25519).
- **Integration points**:
  - `oauth2` 5 brings its own HTTP client on reqwest 0.12, while Forgeshelf uses reqwest 0.13. Its `AsyncHttpClient` trait lets Forgeshelf plug in its own reqwest instead, without the default features, so there is no second HTTP stack.
  - `openidconnect` verifies RSA signatures with `rsa` 0.9, which is already in the tree through rPGP. The advisory accepted in `.cargo/audit.toml` (RUSTSEC-2023-0071, Marvin) concerns private-key operations; signature checks only use the public key.
- **Groups**: from a claim of the ID token or of the userinfo endpoint (`groups` with Keycloak, Authentik, Dex, Zitadel; configurable name). Forgejo, Gitea and GitLab send groups or organizations too.

### OAuth2 without OIDC: GitHub

GitHub is not an OIDC provider for user sign-in: an OAuth app gets an access token, then reads `/user` (identity), `/user/orgs` and `/user/teams` (with the `read:org` scope).

- **Why it matters here**: Forgeshelf is built around GitHub repositories; "Sign in with GitHub" with access given by organization or team membership fits its users.
- **Library**: `oauth2` 5.0.0 for the flow (same HTTP client as above), and the existing GitHub client for the API calls.
- **Limits**: a GitHub-specific path, organization access must be approved for the OAuth app in each organization, and team membership is checked at sign-in only.

### LDAP, directly

The user types their directory password in Forgeshelf; Forgeshelf binds with a service account, searches the user (`(&(objectClass=person)(uid=…))`), binds as that user to check the password, then reads their groups (`memberOf`, or a group search).

- **Library**: [`ldap3`](https://crates.io/crates/ldap3) 0.12.1, asynchronous on tokio, TLS with rustls (`tls-rustls-aws-lc-rs`, the provider already in use) or native-tls.
- **For**: sites with a directory and no identity provider in front of it.
- **Against**: passwords go through Forgeshelf; no single sign-on or second factor; one more thing to secure, as listed below. Each sign-in is checked live against the directory, and the directory is the authority for disabling accounts.

| | OIDC | GitHub OAuth | LDAP |
|---|---|---|---|
| Single sign-on, second factor | yes (at the provider) | yes (GitHub) | no |
| Password seen by Forgeshelf | no | no | yes |
| Groups | claim | organizations, teams | `memberOf` / search |
| Directory users | through the provider | no | yes |
| Rust library | `openidconnect` 4.1 | `oauth2` 5.0 | `ldap3` 0.12 |
| Test server in podman | Dex | GitHub test app (not local) | lldap, OpenLDAP |

## Accounts

**Linking.** An external account is identified by the provider and its stable subject: `sub` for OIDC, the numeric id for GitHub, the entry's DN or `entryUUID` for LDAP. Never by user name or email: a provider where users choose their own address would let anyone take over an existing account. An administrator links an existing local account to an external identity explicitly.

**Creation at first sign-in.** Off by default, per provider. When on, an account is created with role `user`, optionally only for members of a given group. The user name comes from `preferred_username` (or the GitHub login, or the LDAP `uid`) and gets a suffix if it is taken.

**Local accounts stay.** The first administrator and break-glass access must not depend on the provider. A setting restricts local password sign-in to administrators, or turns it off for everyone else.

Schema changes:

- `users`: `provider` (null for local accounts) and `external_id`, unique together; `password_hash` nullable (external accounts have none).
- `grants`: `origin` (`local`, or the provider), so that grants from the provider can be replaced at each sign-in without touching those an administrator gave by hand.

## From groups to roles and grants

Mapping rules, kept in the database and edited on the Users page by administrators:

| Group (as the provider sends it) | Gives |
|---|---|
| `forgeshelf-admins` | role `admin` |
| `platform` | `maintain` on the instance |
| `mobile-team` | `admin` on the F-Droid shelf |

At each sign-in, Forgeshelf:

1. reads the user's groups;
2. sets the role from the rules: `admin` if a rule gives it, else `user`, unless an administrator pinned the role by hand;
3. replaces the grants whose origin is that provider by those the rules give;
4. keeps the local grants;
5. reloads the permissions.

With LDAP, a rule names the group's full DN (`cn=ops,ou=groups,dc=example,dc=org`), where case and the spaces around `,` and `=` are ignored (`CN=Ops, OU=Groups, …` is the same group; an escaped space, `\ `, is kept); a short name (`ops`) would match a group of that name in any branch of the directory, so new rules on a short name are refused. Rules created on a short name before keep matching, but are deprecated: the server logs them at startup and the Users page marks them, to be replaced by rules on the DN. Short names will stop matching in a later major version. `FORGESHELF_LDAP_REQUIRED_GROUP` still accepts a short name, with a warning at startup.

Removing a rule takes back at once, from every account of its provider, the grant it gives (on its object, at its level) or the `admin` role (unless pinned by hand, and never from the last active administrator). Accounts that another rule also covers get it back at their next sign-in, or at the daily LDAP check.

Linking an account to an identity removes its local password (unless administrators link their own): the provider's rules may promote the account, and someone else may know that password. Promoting by hand an account whose password others may know gives them the same power, so do not. To unlink later, an administrator sets a new password first.

The provider stays the authority for group-based access; local grants add to it.

## Removal and sessions

Removing someone at the provider does not reach Forgeshelf by itself:

- **Sessions** last until they expire, the user signs out, or an administrator disables the account. External accounts get a shorter lifetime (a setting, 8 hours by default), and a new sign-in is required after it.
- **Read and API tokens** outlive the session, since package clients and automation cannot sign in. Tokens created by external accounts must have an expiry date, at most a configurable number of days.
- **Directories (LDAP)**: a daily check looks up each LDAP account, and disables those that are gone or no longer in the required group. That also invalidates their tokens. It never disables the last active administrator, and changes nothing when more than half of the accounts (and more than one) would go, which is what a service account that lost read access would see.
- **OIDC**: no standard push of removals. Administrators disable accounts on the Users page, and tokens expire on their own. Back-channel logout and SCIM exist, but few providers implement them consistently; leave them for later.

## Security points

- **OIDC**:
  - `state` against CSRF, a nonce against replay, PKCE against code interception;
  - the redirect URI built from `FORGESHELF_PUBLIC_URL` and registered exactly at the provider;
  - the issuer must match the configured one, and the audience must contain the client id;
  - JWKS cached, and fetched again when a new key id shows up;
  - a few seconds of clock leeway;
  - `email_verified` never used to link accounts.
- **GitHub**:
  - `state`;
  - minimal scopes (`read:user`, `read:org`);
  - the access token used once at sign-in, then dropped, never stored.
- **LDAP**:
  - TLS required (LDAPS or StartTLS), certificate checked;
  - user input escaped in filters (`ldap3::ldap_escape`);
  - empty passwords refused before binding, because an empty password makes an unauthenticated bind, which many servers accept;
  - timeouts on every operation;
  - the same sign-in throttling as local accounts.
  - a known leak: with LDAP configured, the time a sign-in takes tells whether a local account of that name exists. A local name is checked against its password hash (argon2) on the server, while any other name is looked up in the directory over the network, which takes a different time. Equalizing would make every local sign-in wait for the directory, including an administrator's when the directory is down, so it is left as is. The sign-in throttling limits how many names one address can try (20 failures per 15 minutes); keep local accounts few (an administrator for when the directory is unavailable) and their names unguessable if that matters.
- **Everywhere**:
  - client secrets and the LDAP service password are secret settings, never logged;
  - a failed external sign-in tells the user nothing more than a local one does.

## Configuration

Providers are configured from the environment, like the other secrets. One OIDC provider is enough for nearly every site; several would share the same settings under a prefix.

```bash
FORGESHELF_OIDC_ISSUER="https://sso.example.org/realms/main"
FORGESHELF_OIDC_CLIENT_ID="forgeshelf"
FORGESHELF_OIDC_CLIENT_SECRET="…"
FORGESHELF_OIDC_NAME="Example SSO"              # button label
FORGESHELF_OIDC_GROUPS_CLAIM="groups"
FORGESHELF_OIDC_AUTO_CREATE="1"
FORGESHELF_OIDC_REQUIRED_GROUP="forgeshelf"     # optional
FORGESHELF_LOCAL_LOGIN="admins"                 # all (default), admins
```

The redirect URI to register at the provider is `${FORGESHELF_PUBLIC_URL}/api/v1/auth/oidc/callback`.

## Recommendation

1. **OIDC first.** One implementation covers the providers most self-hosted sites already run, including directory users behind Keycloak or Authentik, with single sign-on and second factor. Forgeshelf never sees a password.
2. **GitHub sign-in next.** It fits a tool built around GitHub repositories, and needs no identity provider at all. Access is given by organization or team.
3. **Direct LDAP last, on demand.** It is only useful where a directory has no OIDC front, and it costs the most to secure.

Throughout, local accounts remain, read tokens remain the client mechanism, and group mapping is shared by all three.

## Tasks

1. Schema and model: `users.provider` and `external_id`, nullable password, `grants.origin`; local sign-in refused for accounts without a password.
2. OIDC sign-in:
   - discovery, authorization code with PKCE and nonce, ID token checks, then the usual session;
   - creation at first sign-in, with an optional required group;
   - tests against a mock provider in Rust, and against Dex in podman (`task test:oidc`).
3. Group mapping rules: API and Users page; applied at each sign-in with the grant origin; role pinning.
4. Sign-in page and accounts:
   - the provider button;
   - `FORGESHELF_LOCAL_LOGIN`;
   - the provider shown on the account and the Users page;
   - linking a local account to an external identity.
5. Removal:
   - session lifetime for external accounts;
   - required expiry for their read tokens.
6. GitHub sign-in: OAuth app, organization and team rules.
7. Direct LDAP (on demand):
   - bind and search, groups, daily check;
   - tests against lldap in podman (`task test:ldap`).
