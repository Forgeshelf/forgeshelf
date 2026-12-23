import { HttpError } from './errors';
import type { FetchLike } from './fetch';
import type {
  ActivityEvent,
  CacheStats,
  ApiToken,
  ApiTokenScope,
  CreatedApiToken,
  CreatedReadToken,
  Environment,
  AuthProviders,
  Grant,
  GroupRule,
  GroupRuleInput,
  ManagedUser,
  RuleProvider,
  NewUserInput,
  UserUpdate,
  EventsSummary,
  ForgeInfo,
  Health,
  LoginResponse,
  NotificationChannel,
  NotificationChannelInput,
  ReadToken,
  Task,
  TaskList,
  ReleasePreview,
  RepoSearchResult,
  Recipe,
  RecipePreviewResult,
  RecipeView,
  Release,
  Shelf,
  ShelfInput,
  SigningKey,
  Source,
  SourceInput,
  BuildState,
  User,
} from './types';

export interface HttpClientOptions {
  /** Origin of the backend, e.g. `https://forgeshelf.example`. Empty means
   *  same origin (the web front is served behind the same reverse proxy). */
  baseUrl?: string;
  /** Called on any 401, so the app can drop the session and redirect. */
  onUnauthorized?: () => void;
  /** Transport; defaults to the global `fetch`. */
  fetchImpl?: FetchLike;
}

export class ForgeshelfClient {
  private readonly baseUrl: string;
  private readonly onUnauthorized?: () => void;
  private readonly fetchImpl: FetchLike;

  constructor(options: HttpClientOptions = {}) {
    this.baseUrl = (options.baseUrl ?? '').replace(/\/$/, '');
    this.onUnauthorized = options.onUnauthorized;
    this.fetchImpl = options.fetchImpl ?? ((url, init) => fetch(url, init));
  }

  /** Liveness probe; not under `/api/v1`. */
  /** A degraded backend (database down) answers 503 with a body: it is
   *  returned too, so the UI can tell it from an unreachable backend. */
  async health(): Promise<Health> {
    try {
      return await this.request<Health>('/health');
    } catch (e) {
      if (e instanceof HttpError && e.status === 503 && e.body?.status === 'degraded') {
        return e.body as unknown as Health;
      }
      throw e;
    }
  }

  /** Open a session (an httpOnly cookie). 401 on bad credentials, 429 after
   *  too many failures. */
  login(username: string, password: string): Promise<LoginResponse> {
    return this.request<LoginResponse>('/api/v1/auth/login', {
      method: 'POST',
      body: JSON.stringify({ username, password }),
    });
  }

  /** The signed-in user. 401 without a valid session. */
  me(): Promise<User> {
    return this.request<User>('/api/v1/auth/me');
  }

  /** The current session, as `login` returns it: picks up a session opened through a provider. */
  session(): Promise<LoginResponse> {
    return this.request<LoginResponse>('/api/v1/auth/session');
  }

  /** The sign-in buttons to show, and whether everyone may sign in with a password (public). */
  authProviders(): Promise<AuthProviders> {
    return this.request<AuthProviders>('/api/v1/auth/providers');
  }

  /** Close the session: the server clears its cookie. */
  logout(): Promise<void> {
    return this.request<void>('/api/v1/auth/logout', { method: 'POST' });
  }

  listSources(): Promise<Source[]> {
    return this.request<Source[]>('/api/v1/sources');
  }

  getSource(id: string): Promise<Source> {
    return this.request<Source>(`/api/v1/sources/${encodeURIComponent(id)}`);
  }

  /** 409 when the repository is already watched, 400 on invalid input. */
  createSource(input: SourceInput): Promise<Source> {
    return this.request<Source>('/api/v1/sources', {
      method: 'POST',
      body: JSON.stringify(input),
    });
  }

  /** Replace every editable field. */
  updateSource(id: string, input: SourceInput): Promise<Source> {
    return this.request<Source>(`/api/v1/sources/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(input),
    });
  }

  deleteSource(id: string): Promise<void> {
    return this.request<void>(`/api/v1/sources/${encodeURIComponent(id)}`, {
      method: 'DELETE',
    });
  }

  /** Queue a poll of the source now. 503 when background polling is off. */
  pollSource(id: string): Promise<{ queued: boolean }> {
    return this.request<{ queued: boolean }>(`/api/v1/sources/${encodeURIComponent(id)}/poll`, {
      method: 'POST',
    });
  }

  /** The recipe of a source; 404 when it has none. */
  getRecipe(sourceId: string): Promise<RecipeView> {
    return this.request<RecipeView>(`/api/v1/sources/${encodeURIComponent(sourceId)}/recipe`);
  }

  /** Whether the caller may write the recipe of a source, before there is one. */
  getRecipeAccess(sourceId: string): Promise<{ editable: boolean }> {
    return this.request<{ editable: boolean }>(`/api/v1/sources/${encodeURIComponent(sourceId)}/recipe/access`);
  }

  /** What a recipe would build, without saving it. 400 with the reason when it is invalid. */
  previewRecipe(sourceId: string, recipe: Recipe): Promise<RecipePreviewResult> {
    return this.request<RecipePreviewResult>(`/api/v1/sources/${encodeURIComponent(sourceId)}/recipe/preview`, {
      method: 'POST',
      body: JSON.stringify(recipe),
    });
  }

  /** Create or replace the recipe of a source: packages are built in the background. */
  putRecipe(sourceId: string, recipe: Recipe): Promise<RecipeView> {
    return this.request<RecipeView>(`/api/v1/sources/${encodeURIComponent(sourceId)}/recipe`, {
      method: 'PUT',
      body: JSON.stringify(recipe),
    });
  }

  /** Remove the recipe of a source: its packages stop being published. */
  deleteRecipe(sourceId: string): Promise<void> {
    return this.request<void>(`/api/v1/sources/${encodeURIComponent(sourceId)}/recipe`, {
      method: 'DELETE',
    });
  }

  /** Where each package of the recipe stands. 503 when the server builds nothing. */
  listBuilds(sourceId: string): Promise<BuildState[]> {
    return this.request<BuildState[]>(`/api/v1/sources/${encodeURIComponent(sourceId)}/builds`);
  }

  /** Forget the failed builds of a source and build again now. */
  retryBuilds(sourceId: string): Promise<{ retried: number }> {
    return this.request<{ retried: number }>(`/api/v1/sources/${encodeURIComponent(sourceId)}/builds/retry`, {
      method: 'POST',
    });
  }

  /** Stored releases of a source with their package assets, newest first. */
  listReleases(sourceId: string): Promise<Release[]> {
    return this.request<Release[]>(`/api/v1/sources/${encodeURIComponent(sourceId)}/releases`);
  }

  /** Activity feed, newest first (default 50, at most 500). */
  listEvents(limit?: number): Promise<ActivityEvent[]> {
    const query = limit === undefined ? '' : `?limit=${limit}`;
    return this.request<ActivityEvent[]>(`/api/v1/events${query}`);
  }

  /** Activity counts over the last `days` (default 7). */
  eventsSummary(days = 7): Promise<EventsSummary> {
    return this.request<EventsSummary>(`/api/v1/events/summary?days=${days}`);
  }

  /** Published repositories, their sources and channel contents. */
  listShelves(): Promise<Shelf[]> {
    return this.request<Shelf[]>('/api/v1/shelves');
  }

  /** A new repository, published at once (instance administrators). */
  createShelf(input: ShelfInput): Promise<Shelf> {
    return this.request<Shelf>('/api/v1/shelves', { method: 'POST', body: JSON.stringify(input) });
  }

  /** Name, visibility and sources; format and slug never change. */
  updateShelf(id: string, input: ShelfInput): Promise<Shelf> {
    return this.request<Shelf>(`/api/v1/shelves/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(input),
    });
  }

  /** The repository signs with a key of its own from now on. */
  createShelfKey(id: string): Promise<Shelf> {
    return this.request<Shelf>(`/api/v1/shelves/${encodeURIComponent(id)}/signing-key`, { method: 'POST' });
  }

  /** Back to the instance key. */
  deleteShelfKey(id: string): Promise<Shelf> {
    return this.request<Shelf>(`/api/v1/shelves/${encodeURIComponent(id)}/signing-key`, { method: 'DELETE' });
  }

  deleteShelf(id: string): Promise<void> {
    return this.request<void>(`/api/v1/shelves/${encodeURIComponent(id)}`, { method: 'DELETE' });
  }

  /** `public` (anonymous clients) or `private` (read tokens only). */
  setShelfVisibility(id: string, visibility: Shelf['visibility']): Promise<Shelf> {
    return this.request<Shelf>(`/api/v1/shelves/${encodeURIComponent(id)}/visibility`, {
      method: 'PUT',
      body: JSON.stringify({ visibility }),
    });
  }

  /** Environments of a shelf, with their latest promotions. */
  listEnvironments(shelfId: string): Promise<Environment[]> {
    return this.request<Environment[]>(`/api/v1/shelves/${encodeURIComponent(shelfId)}/environments`);
  }

  /** Created and promoted at once when the channel is published. */
  createEnvironment(shelfId: string, name: string, channel: Environment['channel']): Promise<Environment> {
    return this.request<Environment>(`/api/v1/shelves/${encodeURIComponent(shelfId)}/environments`, {
      method: 'POST',
      body: JSON.stringify({ name, channel }),
    });
  }

  promoteEnvironment(id: string): Promise<Environment> {
    return this.request<Environment>(`/api/v1/environments/${encodeURIComponent(id)}/promote`, { method: 'POST' });
  }

  rollbackEnvironment(id: string): Promise<Environment> {
    return this.request<Environment>(`/api/v1/environments/${encodeURIComponent(id)}/rollback`, { method: 'POST' });
  }

  deleteEnvironment(id: string): Promise<void> {
    return this.request<void>(`/api/v1/environments/${encodeURIComponent(id)}`, { method: 'DELETE' });
  }

  listReadTokens(): Promise<ReadToken[]> {
    return this.request<ReadToken[]>('/api/v1/read-tokens');
  }

  /** The secret of the new token is in the answer, and nowhere else. */
  /** `shelfIds`: the repositories it reads; empty for every repository. */
  createReadToken(name: string, expiresInDays: number | null, shelfIds: string[] = []): Promise<CreatedReadToken> {
    return this.request<CreatedReadToken>('/api/v1/read-tokens', {
      method: 'POST',
      body: JSON.stringify({ name, expiresInDays, shelfIds }),
    });
  }

  revokeReadToken(id: string): Promise<void> {
    return this.request<void>(`/api/v1/read-tokens/${encodeURIComponent(id)}`, { method: 'DELETE' });
  }

  /** The caller's API tokens; every token for an instance admin. */
  listApiTokens(): Promise<ApiToken[]> {
    return this.request<ApiToken[]>('/api/v1/api-tokens');
  }

  /** The secret of the new token is in the answer, and nowhere else.
   *  `expiresInDays`: counted on the server's clock; null for no expiry. */
  createApiToken(name: string, scopes: ApiTokenScope[], expiresInDays: number | null): Promise<CreatedApiToken> {
    return this.request<CreatedApiToken>('/api/v1/api-tokens', {
      method: 'POST',
      body: JSON.stringify({ name, scopes, expiresInDays }),
    });
  }

  revokeApiToken(id: string): Promise<void> {
    return this.request<void>(`/api/v1/api-tokens/${encodeURIComponent(id)}`, { method: 'DELETE' });
  }

  /** The configured forges, GitHub first. */
  listForges(): Promise<ForgeInfo[]> {
    return this.request<ForgeInfo[]>('/api/v1/forges');
  }

  /** Repositories matching `query` (`name` or `owner/name`) on `forge` (GitHub by default). */
  searchRepositories(query: string, forge?: string): Promise<RepoSearchResult[]> {
    const on = forge ? `&forge=${encodeURIComponent(forge)}` : '';
    return this.request<RepoSearchResult[]>(`/api/v1/forge/repositories?q=${encodeURIComponent(query)}${on}`);
  }

  /** The latest release of a repository and its package assets. */
  previewRelease(owner: string, repo: string, forge?: string): Promise<ReleasePreview> {
    const on = forge ? `&forge=${encodeURIComponent(forge)}` : '';
    const query = `owner=${encodeURIComponent(owner)}&repo=${encodeURIComponent(repo)}${on}`;
    return this.request<ReleasePreview>(`/api/v1/forge/preview?${query}`);
  }

  /** Binary cache usage and the most requested packages. */
  getCacheStats(): Promise<CacheStats> {
    return this.request<CacheStats>('/api/v1/cache');
  }

  /** Address of the launcher icon of an Android package (for an `<img>`). */
  iconUrl(sha256: string): string {
    return `${this.baseUrl}/api/v1/assets/${encodeURIComponent(sha256)}/icon`;
  }

  /** Running tasks and the recent history. */
  listTasks(): Promise<TaskList> {
    return this.request<TaskList>('/api/v1/tasks');
  }

  /** A task with its logs. */
  getTask(id: string): Promise<Task> {
    return this.request<Task>(`/api/v1/tasks/${encodeURIComponent(id)}`);
  }

  /** Live task events (`task`, `log`, `lagged`), over the session cookie. */
  taskEvents(): EventSource {
    return new EventSource(`${this.baseUrl}/api/v1/tasks/events`, { withCredentials: !!this.baseUrl });
  }

  /** Notification channels, and whether email can be sent. */
  listNotifications(): Promise<{ emailConfigured: boolean; channels: NotificationChannel[] }> {
    return this.request('/api/v1/notifications');
  }

  createNotification(input: NotificationChannelInput): Promise<NotificationChannel> {
    return this.request<NotificationChannel>('/api/v1/notifications', {
      method: 'POST',
      body: JSON.stringify(input),
    });
  }

  updateNotification(id: string, input: NotificationChannelInput): Promise<NotificationChannel> {
    return this.request<NotificationChannel>(`/api/v1/notifications/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(input),
    });
  }

  deleteNotification(id: string): Promise<void> {
    return this.request<void>(`/api/v1/notifications/${encodeURIComponent(id)}`, { method: 'DELETE' });
  }

  /** Sends an example release now. */
  testNotification(id: string): Promise<{ ok: boolean; error: string | null }> {
    return this.request(`/api/v1/notifications/${encodeURIComponent(id)}/test`, { method: 'POST' });
  }

  /** Accounts and their grants (administrators). */
  listUsers(): Promise<ManagedUser[]> {
    return this.request<ManagedUser[]>('/api/v1/users');
  }

  createUser(input: NewUserInput): Promise<ManagedUser> {
    return this.request<ManagedUser>('/api/v1/users', { method: 'POST', body: JSON.stringify(input) });
  }

  updateUser(id: string, update: UserUpdate): Promise<ManagedUser> {
    return this.request<ManagedUser>(`/api/v1/users/${encodeURIComponent(id)}`, {
      method: 'PUT',
      body: JSON.stringify(update),
    });
  }

  /** Rules from identity provider groups to a role or grants (administrators). */
  listGroupRules(): Promise<GroupRule[]> {
    return this.request<GroupRule[]>('/api/v1/group-rules');
  }

  createGroupRule(input: GroupRuleInput): Promise<GroupRule> {
    return this.request<GroupRule>('/api/v1/group-rules', { method: 'POST', body: JSON.stringify(input) });
  }

  deleteGroupRule(id: string): Promise<void> {
    return this.request<void>(`/api/v1/group-rules/${encodeURIComponent(id)}`, { method: 'DELETE' });
  }

  /** Links an account to an external identity, which then signs in to it. */
  linkIdentity(id: string, provider: RuleProvider, subject: string): Promise<ManagedUser> {
    return this.request<ManagedUser>(`/api/v1/users/${encodeURIComponent(id)}/identity`, {
      method: 'PUT',
      body: JSON.stringify({ provider, subject }),
    });
  }

  unlinkIdentity(id: string): Promise<ManagedUser> {
    return this.request<ManagedUser>(`/api/v1/users/${encodeURIComponent(id)}/identity`, { method: 'DELETE' });
  }

  /** Forgets the failed sign-ins on the account, from every address. */
  unlockUser(id: string): Promise<void> {
    return this.request<void>(`/api/v1/users/${encodeURIComponent(id)}/unlock`, { method: 'POST' });
  }

  /** Replaces the grants given by hand; those from provider rules stay. */
  setUserGrants(id: string, grants: Grant[]): Promise<ManagedUser> {
    return this.request<ManagedUser>(`/api/v1/users/${encodeURIComponent(id)}/grants`, {
      method: 'PUT',
      body: JSON.stringify(grants),
    });
  }

  /** The key signing the repositories (public, no session needed). */
  getSigningKey(): Promise<SigningKey> {
    return this.request<SigningKey>('/api/v1/signing-key');
  }

  protected async request<T>(path: string, init: RequestInit = {}): Promise<T> {
    const headers = new Headers(init.headers);
    headers.set('Accept', 'application/json');
    if (init.body !== undefined && !headers.has('Content-Type')) {
      headers.set('Content-Type', 'application/json');
    }
    // Required with the session cookie on any change: a cross-site page
    // cannot add it (CSRF).
    headers.set('X-Forgeshelf-Csrf', '1');

    const response = await this.fetchImpl(`${this.baseUrl}${path}`, {
      ...init,
      headers,
      // The session cookie, also when the API is on another allowed origin.
      credentials: this.baseUrl ? 'include' : 'same-origin',
    });
    if (!response.ok) {
      if (response.status === 401) this.onUnauthorized?.();
      const body = await errorBody(response);
      throw new HttpError(response.status, errorText(body, response), body);
    }
    if (response.status === 204) return undefined as T;
    return (await response.json()) as T;
  }
}

async function errorBody(response: Response): Promise<Record<string, unknown> | undefined> {
  try {
    const body: unknown = await response.json();
    return body && typeof body === 'object' ? (body as Record<string, unknown>) : undefined;
  } catch {
    return undefined; // not JSON
  }
}

/** The backend answers `{ "error": "..." }`; fall back to the status text. */
function errorText(body: Record<string, unknown> | undefined, response: Response): string {
  return typeof body?.error === 'string' ? body.error : response.statusText || 'request failed';
}
