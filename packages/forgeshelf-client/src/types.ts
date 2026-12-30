/** `GET /health` response. The server answers 503 with `degraded` when
 *  the database does not respond. */
export interface Health {
  status: 'ok' | 'degraded';
  version: string;
  database: 'up' | 'down';
}

export type Role = 'admin' | 'user';

/** A user account, as returned by `/api/v1/auth/me`. */
export type GrantLevel = 'read' | 'maintain' | 'admin';

/** What a user may do; the UI shows only these actions (the server still
 *  checks every request). */
export interface Permissions {
  /** Highest level on the whole instance (`admin` for administrators). */
  instance: GrantLevel | null;
  shelves: Record<string, GrantLevel>;
  sources: Record<string, GrantLevel>;
}

export interface User {
  id: string;
  username: string;
  displayName: string;
  role: Role;
  permissions: Permissions;
  /** Identity provider of an external account; null for local ones. */
  provider: string | null;
  /** Read tokens this user creates must expire within this many days; null: no limit. */
  tokenMaxDays: number | null;
}

/** A sign-in button (`/api/v1/auth/providers`). */
export interface AuthProvider {
  id: string;
  /** Button label. */
  name: string;
  /** Where the browser goes to sign in; takes `?redirect=/path`. */
  startUrl: string;
}

export interface AuthProviders {
  providers: AuthProvider[];
  /** `admins`: only administrators sign in with a password (local accounts). */
  localLogin: 'all' | 'admins';
  /** Name of the LDAP directory whose accounts use the password form; null without one. */
  directory: string | null;
}

/** `apk` is Android; Alpine packages are `alpine`. */
export type PackageFormat = 'deb' | 'rpm' | 'apk' | 'alpine' | 'arch' | 'appimage';

/** Editable fields of a source (`POST` and `PUT /api/v1/sources`). */
export interface SourceInput {
  /** Forge name, at creation only; GitHub by default. */
  forge?: string;
  owner: string;
  repo: string;
  /** Default true. */
  enabled?: boolean;
  /** Published only by the shelves that list it. Omitted: whether the
   *  forge reports the repository private at creation, unchanged on
   *  update. Changing it needs `maintain` on the instance. */
  private?: boolean;
  /** At least one. */
  formats: PackageFormat[];
  /** Empty or omitted: every architecture. */
  architectures?: string[];
  /** Regex an asset name must match. */
  includePattern?: string | null;
  /** Regex excluding matching asset names. */
  excludePattern?: string | null;
  /** Keep only the N newest releases (1-1000). */
  keepReleases?: number | null;
  /** Default false. */
  includePrereleases?: boolean;
  /** 300 to 604800, default 3600. */
  pollIntervalSecs?: number;
  /** On update: the `updatedAt` edited; the server answers 409 when the
   *  source changed since. */
  updatedAt?: string;
}

/** A watched repository. */
/** A configured forge (`/api/v1/forges`), GitHub first. */
export interface ForgeInfo {
  id: string;
  name: string;
  kind: 'github' | 'forgejo' | 'gitlab';
  /** Where repositories are browsed: `{webUrl}/{owner}/{repo}`. */
  webUrl: string;
}

export interface Source {
  id: string;
  forgeId: string;
  owner: string;
  repo: string;
  enabled: boolean;
  private: boolean;
  formats: PackageFormat[];
  architectures: string[];
  includePattern: string | null;
  excludePattern: string | null;
  keepReleases: number | null;
  includePrereleases: boolean;
  pollIntervalSecs: number;
  lastPolledAt: string | null;
  lastError: string | null;
  createdAt: string;
  updatedAt: string;
}

/** Format of a stored asset: a package, or a raw asset (bare binary or
 *  archive) kept as the input of a recipe. */
export type AssetFormat = PackageFormat | 'raw';

/** A package file of a release. */
export interface Asset {
  id: string;
  name: string;
  format: AssetFormat;
  size: number;
  /** Lowercase hex SHA-256 published by the forge. */
  sha256: string;
  /** On the forge; a store address (`built:…`) for a built package. */
  downloadUrl: string;
  /** Built by Forgeshelf from the source's recipe. */
  built: boolean;
  /** Where the package header stands in indexing. */
  index: IndexStatus;
}

/**
 * Indexing state of a package header: `pending` until parsed, `indexed`
 * with what the package declares, `failed` with the error (`retryAt` null
 * when retrying cannot help), `unsupported` while the format has no parser.
 */
export type IndexStatus =
  | { status: 'pending' }
  | { status: 'indexed'; package: string; version: string; arch: string }
  | { status: 'failed'; error: string; retryAt: string | null }
  | { status: 'unsupported' };

/** A release stored for a source (`/api/v1/sources/{id}/releases`). */
export interface Release {
  id: string;
  tag: string;
  name: string | null;
  prerelease: boolean;
  publishedAt: string;
  assets: Asset[];
}

/** A new release on a source that was already synchronized. */
export interface ReleasePublishedEvent {
  id: string;
  kind: 'release_published';
  /** Null once the source is deleted. */
  sourceId: string | null;
  createdAt: string;
  owner: string;
  repo: string;
  tag: string;
  name: string | null;
  prerelease: boolean;
  publishedAt: string;
  /** Package assets stored for the release. */
  packages: number;
}

/** An entry of the activity feed (`/api/v1/events`). */
export type ActivityEvent = ReleasePublishedEvent;

/** `POST /api/v1/auth/login` response. The session itself is an httpOnly
 *  cookie: scripts never see it. */
export interface LoginResponse {
  /** RFC 3339 expiry of the session. */
  expiresAt: string;
  user: User;
}

/** Activity counts over the last days (`/api/v1/events/summary`). */
export interface EventsSummary {
  days: number;
  since: string;
  /** New releases detected over the period. */
  releasesPublished: number;
}

/** Packages of a shelf channel, and what keeps it from being published. */
export interface ShelfChannel {
  packages: number;
  /** Headers not indexed yet: the channel is published once they are. */
  pending: number;
  /** Selected files that are not valid packages, left out. */
  invalid: number;
  /** The snapshot clients get now; null until the first publication. */
  published: { publishedAt: string; packages: number } | null;
}

export type ShelfFormat = 'apt' | 'rpm' | 'fdroid' | 'alpine' | 'arch' | 'appimage';

/** A published repository (`/api/v1/shelves`). */
export interface Shelf {
  id: string;
  format: ShelfFormat;
  packageFormat: PackageFormat;
  slug: string;
  name: string;
  visibility: 'public' | 'private';
  /** Aggregates every source that ticked the package format. */
  autoInclude: boolean;
  /** Set for the repository managed for one source (`/gh/{owner}/{repo}`). */
  sourceId: string | null;
  /** Its own signing key, when it does not use the instance's. */
  ownKey: { fingerprint: string; algorithm: string; createdAt: string } | null;
  sources: { id: string; forgeId: string; owner: string; repo: string; enabled: boolean }[];
  channels: { stable: ShelfChannel; prerelease: ShelfChannel };
}

/** The OpenPGP key signing the repositories (`/api/v1/signing-key`). */
export interface SigningKey {
  fingerprint: string;
  algorithm: string;
  createdAt: string;
  /** The RSA key signing F-Droid and Alpine indexes: F-Droid clients pin
   *  its fingerprint; Alpine names it after it (`alpineKeyName`). */
  fdroid: {
    /** SHA-256 of the certificate, lowercase hex. */
    fingerprint: string;
    algorithm: string;
    createdAt: string;
    certificate: string;
  };
  /** ASCII-armored public key. */
  publicKey: string;
}

/** A read token for private repositories (`/api/v1/read-tokens`). */
export interface ReadToken {
  id: string;
  name: string;
  createdAt: string;
  lastUsedAt: string | null;
  /** Null: never expires. */
  expiresAt: string | null;
  revokedAt: string | null;
  active: boolean;
  /** Repositories it reads, with `scope` `shelves`. */
  shelfIds: string[];
  /** `all`: every repository; `none`: the repositories it was given were
   *  deleted since. */
  scope: 'all' | 'shelves' | 'none';
}

/** A new token, with its secret: shown this once. */
export interface CreatedReadToken extends ReadToken {
  secret: string;
}

/** One grant of an API token's scope: a level on the instance, a shelf or
 *  a source. */
export interface ApiTokenScope {
  object: GrantObject;
  /** The shelf or source; absent for `instance`. */
  id?: string;
  level: GrantLevel;
}

/** An API token for automation (`/api/v1/api-tokens`), sent as
 *  `Authorization: Bearer fsa_…`. */
export interface ApiToken {
  id: string;
  name: string;
  scopes: ApiTokenScope[];
  createdBy: { id: string; username: string };
  createdAt: string;
  /** Null: never expires. */
  expiresAt: string | null;
  lastUsedAt: string | null;
  revokedAt: string | null;
  active: boolean;
}

/** A new API token, with its secret: shown this once. */
export interface CreatedApiToken extends ApiToken {
  secret: string;
}

export type GrantObject = 'instance' | 'shelf' | 'source';

/** A permission grant: a level on the whole instance, a shelf or a source. */
export interface Grant {
  object: GrantObject;
  /** The shelf or source; absent for `instance`. */
  id?: string;
  level: GrantLevel;
  /** `local` (given by hand) or the provider whose group rules gave it. */
  origin?: string;
}

/** An account, as administrators see it (`/api/v1/users`). */
export interface ManagedUser {
  id: string;
  username: string;
  displayName: string;
  role: Role;
  disabledAt: string | null;
  createdAt: string;
  grants: Grant[];
  /** Identity provider of an external account; null for local ones. */
  provider: string | null;
  /** False for external accounts: no password sign-in. */
  hasPassword: boolean;
  /** The role was set by hand: provider rules leave it alone. */
  rolePinned: boolean;
  /** The provider's subject, for an account linked to one. */
  externalSubject: string | null;
}

export interface NewUserInput {
  username: string;
  /** Defaults to the user name. */
  displayName?: string;
  password: string;
  role: Role;
}

export interface UserUpdate {
  displayName: string;
  role: Role;
  disabled: boolean;
  /** A new password; absent keeps the current one. */
  password?: string;
  /** Pins the role against provider rules; absent keeps the current state. */
  rolePinned?: boolean;
}

/** Identity providers group rules may name. */
export type RuleProvider = 'oidc' | 'github' | 'ldap';

/** A rule from a provider's group to the admin role or to a grant. */
export interface GroupRule {
  id: string;
  provider: RuleProvider;
  group: string;
  /** `admin` for a role rule. */
  role?: 'admin';
  /** With a grant rule. */
  object?: GrantObject;
  objectId?: string;
  level?: GrantLevel;
  /** An LDAP rule on a short group name: matches it in any branch. */
  deprecated: boolean;
  createdAt: string;
}

/** Either `role: 'admin'`, or `object` (with `id` but for the instance) and `level`. */
export interface GroupRuleInput {
  provider: RuleProvider;
  group: string;
  role?: 'admin';
  object?: GrantObject;
  id?: string;
  level?: GrantLevel;
}

/** A repository found by `/api/v1/forge/repositories`. */
export interface RepoSearchResult {
  owner: string;
  repo: string;
  description: string | null;
  stars: number;
  private: boolean;
}

/** The latest release of a repository and what its assets would give
 *  (`/api/v1/forge/preview`). */
export interface ReleasePreview {
  tag: string;
  name: string | null;
  prerelease: boolean;
  publishedAt: string;
  assets: {
    name: string;
    size: number;
    /** Null for files that are not packages. */
    format: PackageFormat | null;
    /** Only packages with a SHA-256 published by the forge are served. */
    verifiable: boolean;
  }[];
  /** Null when the forge cannot tell. */
  private?: boolean | null;
}

export type TaskKind = 'poll' | 'build' | 'index' | 'publish' | 'janitor' | 'notify';
export type TaskStatus = 'queued' | 'running' | 'succeeded' | 'failed';

export interface TaskLog {
  at: string;
  level: 'info' | 'warn' | 'error';
  message: string;
}

/** A background task (`/api/v1/tasks`). */
export interface Task {
  id: string;
  kind: TaskKind;
  status: TaskStatus;
  /** The source of a poll on demand. */
  sourceId: string | null;
  startedAt: string;
  finishedAt: string | null;
  summary: string | null;
  error: string | null;
  /** Only in `getTask`. */
  logs?: TaskLog[];
}

export interface TaskList {
  running: Task[];
  /** Finished tasks that did something or failed, newest first. */
  recent: Task[];
}

/** `log` event of the task stream. */
export interface TaskLogEvent extends TaskLog {
  taskId: string;
}

/** Binary cache statistics (`/api/v1/cache`). */
export interface CacheStats {
  files: number;
  bytes: number;
  /** Null: no size limit. */
  maxBytes: number | null;
  /** Null: files are never evicted for being unused. */
  maxIdleDays: number | null;
  downloadsInFlight: number;
  /** Since the server started. */
  sinceStart: {
    hits: number;
    downloads: number;
    joined: number;
    /** Share served from the cache; null before any request. */
    hitRate: number | null;
  };
  /** Most requested first. */
  packages: {
    sha256: string;
    name: string | null;
    source: { id: string; owner: string; repo: string } | null;
    size: number;
    hits: number;
    cachedAt: string;
    lastAccessAt: string;
  }[];
}

/** Where a notification channel delivers, as the API shows it. */
export type NotificationTarget =
  /** `url`: scheme and host only, the path being a credential for many webhooks. */
  | { kind: 'webhook'; url: string; hasSecret: boolean }
  /** No topic: on a public server, it is the only access control. */
  /** `serverNeedsTopic`: the stored server has more than `server` (credentials, path); saving it changes it. */
  | { kind: 'ntfy'; server: string; hasToken: boolean; serverNeedsTopic: boolean }
  | { kind: 'email'; to: string[] };

/** A notification channel (`/api/v1/notifications`). */
export interface NotificationChannel {
  id: string;
  name: string;
  target: NotificationTarget;
  enabled: boolean;
  includePrereleases: boolean;
  /** Empty: every source. */
  sourceIds: string[];
  createdAt: string;
  lastSentAt: string | null;
  /** Error of the last delivery; null after a success. */
  lastError: string | null;
  /** Why the stored settings do not decrypt with the configured keys; null when they do. They must be entered again. */
  unreadable: string | null;
}

/** Secrets: absent keeps the stored one while the destination stays the same, `''` removes it. A webhook `url` or ntfy `topic` absent from an update is kept. */
export type NotificationTargetInput =
  | { kind: 'webhook'; url?: string; secret?: string }
  | { kind: 'ntfy'; server: string; topic?: string; token?: string }
  | { kind: 'email'; to: string[] };

export interface NotificationChannelInput {
  name: string;
  target: NotificationTargetInput;
  enabled: boolean;
  includePrereleases: boolean;
  sourceIds: string[];
}

/** One promotion of an environment. */
export interface EnvironmentVersion {
  id: string;
  /** `snapshot`: a channel snapshot; `rollback`: an earlier version. */
  source: 'snapshot' | 'rollback';
  sourceId: string;
  snapshotPublishedAt: string | null;
  packages: number;
  promotedAt: string;
  promotedBy: string | null;
}

/** A shelf's published state pinned under a name (`prod`…). */
export interface Environment {
  id: string;
  shelfId: string;
  name: string;
  channel: 'stable' | 'prerelease';
  createdAt: string;
  /** Newest first; the first one is served. */
  versions: EnvironmentVersion[];
  /** Whether a promotion before the served one is left to roll back to. */
  canRollBack: boolean;
}

/** What `createShelf` and `updateShelf` take (format and slug at creation only). */
export interface ShelfInput {
  format?: ShelfFormat;
  slug?: string;
  name: string;
  visibility: 'public' | 'private';
  /** Every source of the package format, instead of `sourceIds`. */
  autoInclude: boolean;
  sourceIds: string[];
}

/** Which release asset to package for one architecture. */
export interface RecipeAsset {
  /** Regex on asset names. */
  pattern: string;
  /** Debian architecture: `amd64`, `arm64`… */
  architecture: string;
  /** Formats this pattern is the input of for its architecture, in place of
   *  the architecture's unscoped pattern (e.g. a musl build for `alpine`).
   *  Unset or empty: every format without a scoped pattern. */
  formats?: RecipeFormat[];
}

/** The package formats a recipe builds, which an asset pattern may be scoped to. */
export type RecipeFormat = 'deb' | 'rpm' | 'arch' | 'alpine';

/** How to build a native package from the bare binary a source releases
 *  (`PUT /api/v1/sources/{id}/recipe`). Declarative only: no scripts. */
export interface Recipe {
  packageName: string;
  description?: string | null;
  license?: string | null;
  homepage?: string | null;
  maintainer?: string | null;
  /** Installed as `/usr/bin/<binaryName>`; the package name when unset. */
  binaryName?: string | null;
  /** Path inside an archive (`*`, `**`); unset: the file named like the binary. */
  binaryPath?: string | null;
  assets: RecipeAsset[];
  /** Debian `Depends:` entries. */
  depends?: string[];
  conflicts?: string[];
  /** RPM `Requires:` entries: `name` or `name >= version`. */
  rpmRequires?: string[];
  rpmConflicts?: string[];
  /** Arch Linux `depends` entries: `name` or `name >= version`. */
  archDepends?: string[];
  archConflicts?: string[];
  /** Alpine `depends` entries: `name` or `name >= version`. */
  alpineDepends?: string[];
  /** Written `!name` among the Alpine dependencies. */
  alpineConflicts?: string[];
  /** Checks of the upstream project's own checksums and signatures before building. */
  verify?: RecipeVerify | null;
  /** System user and group the service runs as (`sysusers.d`). */
  user?: { name: string; home?: string | null } | null;
  service?: RecipeService | null;
  /** Created with `tmpfiles.d`, owned by the system user. */
  directories?: { path: string; mode?: string | null }[];
  /** More files from the archive. */
  files?: RecipeFile[];
}

/** What a release must prove before its assets are packaged. With a key,
 *  the signed file is the checksum file when set, else the input asset. */
export interface RecipeVerify {
  /** Regex naming the release's checksum file (`^SHA256SUMS$`): it must list
   *  the input with the same SHA-256. */
  checksums?: string | null;
  /** Minisign public key (`RW…`, 56 characters): `<file>.minisig` must sign the file. */
  minisignKey?: string | null;
  /** The minisign trusted comment must name the release's tag. */
  minisignTag?: boolean;
  /** Cosign public key (PEM): `<file>.sig`, the base64 `cosign sign-blob`
   *  signature, must sign the file. */
  cosignKey?: string | null;
  /** Keyless cosign signature: a Sigstore bundle published with the release. */
  sigstore?: RecipeSigstoreCheck | null;
  /** GitHub artifact attestation (SLSA build provenance) of the input, or of
   *  the checksum file, made by a given workflow. Only for GitHub sources. */
  attestation?: RecipeAttestationCheck | null;
}

/** A keyless cosign signature (`cosign sign-blob --bundle`). */
export interface RecipeSigstoreCheck {
  /** The bundle's asset name, with one `{asset}` or `{stem}` standing for the
   *  signed file's: `{asset}.sigstore.json`. */
  bundle: string;
  /** The certificate's exact identity: a URI
   *  (`https://github.com/o/r/.github/workflows/release.yml@refs/tags/{tag}`)
   *  or an email address, `{tag}` (at most once) standing for the release's
   *  tag. Keyless without an identity proves nothing. */
  identity: string;
  /** The OIDC issuer (https://); GitHub Actions' when unset, required with
   *  an email identity. */
  issuer?: string | null;
}

/** A GitHub artifact attestation. */
export interface RecipeAttestationCheck {
  /** `owner/repo` whose workflow made the attestation; the source's when unset. */
  repository?: string | null;
  /** The workflow file (`.github/workflows/release.yml`), required: any
   *  workflow, on any branch, would prove nothing. */
  workflow: string;
  /** The exact ref the workflow ran on (`refs/heads/main`,
   *  `refs/tags/{tag}`); any when unset. Only a tag ref ties the attestation
   *  to the release; a branch ref only to that branch. */
  ref?: string | null;
}

/** A systemd service running the binary, hardened by default. */
export interface RecipeService {
  arguments?: string[];
  /** Under `/etc`, read if present. */
  environmentFile?: string | null;
  workingDirectory?: string | null;
  restart?: 'no' | 'on-failure' | 'always';
  /** Enable and start it on first install. */
  enable?: boolean;
  /** Restart it on upgrades (default true). */
  restartOnUpgrade?: boolean;
}

/** A file taken from the archive. */
export interface RecipeFile {
  /** Path inside the archive (`*`, `**`). */
  source: string;
  /** Under `/etc`, `/usr/share` or `/usr/lib`. */
  destination: string;
  mode?: string | null;
  /** Under `/etc`: upgrades keep the administrator's changes. */
  config?: boolean;
}

/** A stored recipe: raised revision on every change. */
export interface SourceRecipe extends Recipe {
  revision: number;
  updatedAt: string;
}

/** A recipe as `GET` and `PUT /api/v1/sources/{id}/recipe` answer it. */
export interface RecipeView extends SourceRecipe {
  /** Whether the caller may change it. */
  editable: boolean;
  /** What the recipe may get wrong without being invalid. */
  warnings: RecipeWarning[];
}

/** What a recipe may get wrong without being invalid. */
export type RecipeWarning =
  /** Other sources publish a package of that name. */
  | {
      code: 'otherSources';
      name: string;
      /** `owner/repo` of those the caller may read. */
      sources: string[];
      /** How many others the caller may not read. */
      hidden: number;
    }
  /** The upstream checks do not tie the files to the release's tag. */
  | { code: 'checksNotBoundToTag' };

/** A file the package would install. */
export interface RecipePreviewFile {
  path: string;
  /** Octal, such as `0644`. */
  mode: string;
  config: boolean;
  origin: 'binary' | 'archive' | 'generated';
  /** The path in the archive, for `archive`. */
  source?: string;
  /** The content of a generated file (unit, sysusers, tmpfiles…). */
  content?: string;
}

/** A generated package script (`preinst`, `%post`…). */
export interface RecipeScript {
  name: string;
  body: string;
}

/** What a recipe builds, for its first architecture. */
export interface RecipePreview {
  /** The Debian architecture shown. */
  architecture: string;
  files: RecipePreviewFile[];
  /** The Debian control file. */
  debControl: string;
  debScripts: RecipeScript[];
  rpm: {
    name: string;
    version: string;
    release: string;
    /** Null when RPM has no such architecture. */
    architecture: string | null;
    license: string;
    summary: string;
    packager: string;
    requires: string[];
    conflicts: string[];
  };
  rpmScripts: RecipeScript[];
}

/** `POST /api/v1/sources/{id}/recipe/preview`. */
export interface RecipePreviewResult {
  /** The recipe as it would be stored (trimmed, normalized). */
  recipe: Recipe;
  /** The tag the versions come from: the newest kept release, if any. */
  tag: string | null;
  preview: RecipePreview;
  warnings: RecipeWarning[];
}

/** Where one built package of a source stands. */
export type BuildState = {
  releaseId: string;
  tag: string;
  /** Debian architecture; empty when the whole release is skipped. */
  architecture: string;
  /** Null when the state covers every format; a skipped state carries one
   *  when only that format lacks an input. */
  format: RecipeFormat | null;
  /** The raw asset built from; it may differ per format for one architecture. */
  input: string | null;
} & (
  | { status: 'built'; name: string }
  | { status: 'failed'; error: string; retryAt: string }
  | { status: 'pending' }
  | { status: 'skipped'; reason: BuildSkipReason }
);

/** Why a package is not built. */
export type BuildSkipReason =
  | { code: 'sourceDisabled' }
  /** The source publishes none of the formats a recipe builds. */
  | { code: 'noFormat' }
  /** The source's architectures leave this one out. */
  | { code: 'architectureNotKept' }
  /** No asset of the release matches. */
  | { code: 'noAsset' }
  /** RPM has no such architecture. */
  | { code: 'noRpmArchitecture' }
  /** Arch Linux has no such architecture. */
  | { code: 'noArchArchitecture' }
  /** Alpine has no such architecture. */
  | { code: 'noAlpineArchitecture' }
  /** An older release with the same version as the newer tag `newer`. */
  | { code: 'versionAgain'; version: string; newer: string }
  /** Release `by` built a package of this version first and keeps it. */
  | { code: 'versionPublished'; version: string; by: string }
  /** Release `from`, gone or no longer kept, built this version: its package is published with this release. */
  | { code: 'versionKept'; version: string; from: string }
  /** The recipe breaks a rule set since it was saved (`error`, in English). */
  | { code: 'invalidRecipe'; error: string }
  | { code: 'severalAssets'; assets: string[] };
