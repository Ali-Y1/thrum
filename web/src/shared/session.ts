// Signed-in state: user, orgs and the chosen org. The board is the one that served the page,
// or `VITE_THRUM_URL`: a browser cannot sign in to another board anyway, its cookie being
// `SameSite=Strict`. The last org and the device's choices live in localStorage under fixed
// names. The session itself never does: on the board's own origin it is a cookie this code
// cannot read, and against another origin a token in memory, gone with the page.

import { ApiError, isSameOrigin, ThrumApi } from '../api/client';
import { isMfaNeeded, type AuthResult, type Json, type Me, type Org, type Space, type User } from '../api/models';

export type ThemeMode = 'system' | 'light' | 'dark';

export const kOrg = 'thrum.org';
export const kTheme = 'thrum.theme';
/** The space staff look at in org [key], on this device. */
export const kSpace = (key: string) => `thrum.space.${key}`;
/** The project the board and the insights of org [key] show, on this device. */
export const kProjectFilter = (key: string) => `thrum.project-filter.${key}`;
/** Whether the board's epics lane is folded to a strip, on this device. */
export const kEpicsFolded = 'thrum.epics-folded';
/** The project the feature map of org [key] last showed, on this device. */
export const kMapProject = (key: string) => `thrum.feature-map.${key}`;

/**
 * The board this app talks to: `VITE_THRUM_URL` when the build names one, else the address the
 * app was served from (the board serves the app itself). Nothing typed or saved changes it; a
 * `thrum.server` an older build saved is ignored.
 */
export function defaultServerUrl(): string {
  const fromEnv = import.meta.env.VITE_THRUM_URL as string | undefined;
  if (fromEnv) return fromEnv;
  return window.location.origin;
}

/** Whether [address] (a host with no scheme) is this computer, the one place plain HTTP is safe. */
function isLoopback(address: string): boolean {
  try {
    // Parsed rather than matched, so `localhost.evil.example` and `localhost@evil.example` are not.
    return ['localhost', '127.0.0.1', '[::1]'].includes(new URL(`http://${address}`).hostname);
  } catch {
    return false;
  }
}

/** `board.example/` → `https://board.example`; `localhost:8080/` → `http://localhost:8080`. */
export function parseServer(server: string): string {
  let s = server.trim();
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(s)) s = `${isLoopback(s) ? 'http' : 'https'}://${s}`;
  return s.replace(/\/+$/, '');
}

/** The org key of an item key: `AC-12` → `AC`, `AC-12.1` → `AC`. */
export function orgOf(itemKey: string): string {
  const dash = itemKey.lastIndexOf('-');
  return dash < 0 ? itemKey : itemKey.slice(0, dash);
}

/** Storage that never throws: a private window or blocked site data reads as empty. */
class SafeStorage {
  constructor(private readonly storage: Storage | null) {}

  get(key: string): string | null {
    try {
      return this.storage?.getItem(key) ?? null;
    } catch {
      return null;
    }
  }

  set(key: string, value: string): void {
    try {
      this.storage?.setItem(key, value);
    } catch {
      // Kept for this visit only.
    }
  }

  remove(key: string): void {
    try {
      this.storage?.removeItem(key);
    } catch {
      // Nothing to forget.
    }
  }

}

/** Builds the API for a server and an optional token; tests pass one that returns a fake. */
export type ApiFactory = (baseUrl: string, token: string | null) => ThrumApi;

const httpApi: ApiFactory = (baseUrl, token) => new ThrumApi({ baseUrl, token });

const cookieDropped =
  'The board signed you in, but this browser did not keep its session cookie. A board on plain HTTP needs THRUM_PUBLIC_URL set to its http:// address.';

/** A sign-in whose password was right, waiting for its second factor. */
export interface PendingSignIn {
  server: string;
  ticket: string;
  /** `passkey`, `totp`, `recovery_code`. */
  methods: string[];
}

export class Session {
  private readonly prefs: SafeStorage;
  private readonly factory: ApiFactory;
  /** The board, as [defaultServerUrl] names it; tests pass another. */
  readonly serverUrl: string;
  private listeners = new Set<() => void>();
  /** Moves on every change; React reads it through useSyncExternalStore. */
  version = 0;

  private currentApi: ThrumApi | null = null;
  user: User | null = null;
  orgs: Org[] = [];
  org: Org | null = null;
  /** True while a saved session or a handoff code is being checked. */
  busy = false;
  /** True once it is known whether a session exists; until then nobody counts as signed out. */
  checked = false;
  /** The board holds this person at enrolment until they have a second factor. */
  mustEnrol = false;
  /** Why the last automatic sign-in failed; shown on the sign-in screen. */
  notice: string | null = null;
  /** A reporter's or tester's space, by org (from `GET /me` and their items). */
  private ownSpaces = new Map<string, Space>();
  /** Called when the session ends, so cached reads of the old user go. */
  onSignedOut: (() => void) | null = null;

  constructor(storage: Storage | null, factory: ApiFactory = httpApi, server: string = defaultServerUrl()) {
    this.prefs = new SafeStorage(storage);
    this.factory = factory;
    this.serverUrl = parseServer(server);
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  private notify(): void {
    this.version++;
    for (const l of this.listeners) l();
  }

  // ---- Appearance ------------------------------------------------------------

  /** System, light or dark, remembered on this device. */
  get themeMode(): ThemeMode {
    const t = this.prefs.get(kTheme);
    return t === 'light' || t === 'dark' ? t : 'system';
  }

  setThemeMode(mode: ThemeMode): void {
    this.prefs.set(kTheme, mode);
    this.notify();
  }

  // ---- Epics lane --------------------------------------------------------------

  /** True or false once chosen on this device; null until then (the screen decides). */
  get epicsFolded(): boolean | null {
    const v = this.prefs.get(kEpicsFolded);
    return v === 'true' ? true : v === 'false' ? false : null;
  }

  setEpicsFolded(folded: boolean): void {
    this.prefs.set(kEpicsFolded, String(folded));
    this.notify();
  }

  // ---- Project filter ----------------------------------------------------------

  /** The project slug the board and the insights show in the chosen org; null is every project. */
  get projectFilter(): string | null {
    return this.org ? this.prefs.get(kProjectFilter(this.org.key)) : null;
  }

  selectProjectFilter(slug: string | null): void {
    if (!this.org) return;
    if (slug == null) this.prefs.remove(kProjectFilter(this.org.key));
    else this.prefs.set(kProjectFilter(this.org.key), slug);
    this.notify();
  }

  /** The project the feature map of the chosen org last showed on this device; null when none is kept or the storage fails. */
  get mapProject(): string | null {
    return this.org ? this.prefs.get(kMapProject(this.org.key)) : null;
  }

  /** The feature map showed [slug]: `#/feature-map` opens it next time. Nothing re-renders for it. */
  rememberMapProject(slug: string): void {
    if (this.org) this.prefs.set(kMapProject(this.org.key), slug);
  }

  // ---- Space ------------------------------------------------------------------

  /**
   * The space the user looks at in the chosen org: staff pick one (null: every
   * space), remembered on this device; a reporter or tester belongs to exactly one.
   */
  get space(): Space | null {
    const key = this.org?.key;
    if (!key) return null;
    if (!this.isStaff) return this.ownSpaces.get(key) ?? null;
    const saved = this.prefs.get(kSpace(key));
    if (!saved) return null;
    try {
      const j = JSON.parse(saved) as { id?: unknown; name?: unknown };
      return typeof j.id === 'string' && typeof j.name === 'string'
        ? { id: j.id, name: j.name, externalId: null }
        : null;
    } catch {
      return null;
    }
  }

  /** Staff choose the space they look at; null is every space. */
  selectSpace(space: Space | null): void {
    const key = this.org?.key;
    if (!key) return;
    if (space == null) this.prefs.remove(kSpace(key));
    else this.prefs.set(kSpace(key), JSON.stringify({ id: space.id, name: space.name }));
    this.notify();
  }

  /** A reporter's or tester's space, as their items show it. */
  noteOwnSpace(orgKey: string, space: Space): void {
    if (this.ownSpaces.get(orgKey)?.id === space.id) return;
    this.ownSpaces.set(orgKey, space);
    this.notify();
  }

  get isSignedIn(): boolean {
    return this.currentApi != null && this.user != null;
  }

  get api(): ThrumApi {
    if (!this.currentApi) throw new ApiError(401, 'unauthenticated', 'Signed out.');
    return this.currentApi;
  }

  /** Staff of the chosen org, or an admin (who acts as staff everywhere). */
  get isStaff(): boolean {
    return (this.user?.isAdmin ?? false) || this.org?.role === 'staff';
  }

  /**
   * Runs [call] against the signed-in API. A 401 signs the user out, so the app
   * goes back to the sign-in screen, and a 403 `enrol_required` sends them to enrol;
   * the error is rethrown either way.
   */
  async request<T>(call: (api: ThrumApi) => Promise<T>): Promise<T> {
    const api = this.currentApi;
    if (!api) throw new ApiError(401, 'unauthenticated', 'Signed out.');
    try {
      return await call(api);
    } catch (e) {
      // After a rotation [api] is the old one, so a late 401 for its token signs nobody out.
      if (e instanceof ApiError && e.isUnauthenticated && api === this.currentApi) {
        this.forget('Your session ended. Sign in again.');
      } else if (e instanceof ApiError && e.isEnrolRequired && api === this.currentApi && !this.mustEnrol) {
        this.mustEnrol = true;
        this.notify();
      }
      throw e;
    } finally {
      if (api.rotatedToken != null && api === this.currentApi) {
        this.currentApi = this.factory(api.baseUrl, api.rotatedToken);
      }
    }
  }

  // ---- Sign in and out ---------------------------------------------------------

  /**
   * Looks for a session at start-up: a cookie, if there is one, goes with `GET /me`. A 401 is
   * just someone signed out, so it says nothing. Against another origin there is nothing to
   * find: its token went with the last page.
   */
  async restore(): Promise<void> {
    const base = this.serverUrl;
    if (!isSameOrigin(base)) {
      this.checked = true;
      this.notify();
      return;
    }
    await this.whileBusy(async () => {
      const api = this.factory(base, null);
      try {
        await this.start(api, await api.me());
      } catch (e) {
        if (!(e instanceof ApiError && e.isUnauthenticated)) {
          this.notice = e instanceof Error ? e.message : String(e);
        }
      }
      this.checked = true;
    });
  }

  /**
   * `POST /auth/login`; throws an ApiError on a refusal. On an account with a second factor
   * nobody is signed in yet: the answer is what `finishSignIn` needs.
   */
  async signIn(email: string, password: string): Promise<PendingSignIn | null> {
    const base = this.serverUrl;
    const answer = await this.factory(base, null).login(email, password);
    if (isMfaNeeded(answer)) return { server: base, ticket: answer.ticket, methods: answer.methods };
    await this.enter(base, answer);
    return null;
  }

  /** The options a passkey signs to finish [pending]. */
  passkeyChallenge(pending: PendingSignIn): Promise<Json> {
    return this.factory(pending.server, null).passkeyChallenge(pending.ticket);
  }

  /** `POST /auth/mfa`; a wrong code is a 401, and [pending] can be tried again until it expires. */
  async finishSignIn(pending: PendingSignIn, proof: { code: string } | { passkey: Json }): Promise<void> {
    const result = await this.factory(pending.server, null).answerMfa(pending.ticket, proof);
    await this.enter(pending.server, result);
  }

  /**
   * Trades a one-time handoff code (`/#/exchange?code=…`) for a session. With
   * [item] (`AC-12`), its org is chosen; true when it was.
   */
  async exchange(code: string, item?: string | null): Promise<boolean> {
    let chosen = false;
    await this.whileBusy(async () => {
      const base = this.serverUrl;
      await this.enter(base, await this.factory(base, null).exchange(code));
      if (item) {
        const match = this.orgs.find((o) => o.key === orgOf(item));
        if (match) {
          this.org = match;
          this.prefs.set(kOrg, match.key);
          chosen = true;
        }
      }
    });
    return chosen;
  }

  /** `POST /auth/logout`. A cookie only the board can clear may outlive a failed call: it says so. */
  async signOut(): Promise<void> {
    const api = this.currentApi;
    let notice: string | null = null;
    if (api) {
      try {
        await api.logout();
      } catch (e) {
        console.warn('thrum: logout failed', e);
        if (api.usesCookie) notice = 'The board could not be reached, so this session may still be open.';
      }
    }
    this.forget(notice);
  }

  /** Whether the board still holds this person at enrolment, after a factor changed. */
  async refreshEnrolment(): Promise<void> {
    const me = await this.request((api) => api.me());
    this.mustEnrol = me.mustEnrolMfa;
    this.notify();
  }

  private forget(why: string | null): void {
    this.ownSpaces.clear();
    this.currentApi = null;
    this.user = null;
    this.orgs = [];
    this.org = null;
    this.mustEnrol = false;
    this.checked = true;
    this.notice = why;
    this.onSignedOut?.();
    this.notify();
  }

  /** A new session: a token is kept, in memory, only where no cookie can reach. */
  private async enter(base: string, result: AuthResult): Promise<void> {
    const api = this.factory(base, isSameOrigin(base) ? null : result.token);
    this.notice = null;
    let me: Me;
    try {
      me = await api.me();
    } catch (e) {
      // Signed in a moment ago and unknown now: the browser dropped the cookie. A board on
      // plain HTTP that was not told so sets a `Secure` one, and nothing else says why.
      if (api.usesCookie && e instanceof ApiError && e.isUnauthenticated) {
        throw new ApiError(401, 'unauthenticated', cookieDropped);
      }
      throw e;
    }
    await this.start(api, me);
  }

  private async start(api: ThrumApi, me: Me): Promise<void> {
    const list = await api.listOrgs();
    for (const m of me.memberships) if (m.space) this.ownSpaces.set(m.org, m.space);
    this.currentApi = api;
    this.user = me.user;
    this.orgs = list;
    this.mustEnrol = me.mustEnrolMfa;
    this.checked = true;
    const last = this.prefs.get(kOrg);
    this.org = list.find((o) => o.key === last) ?? (list.length === 1 ? list[0] : null);
    this.notify();
  }

  // ---- Orgs ------------------------------------------------------------------------

  async reloadOrgs(): Promise<void> {
    const list = await this.request((api) => api.listOrgs());
    this.orgs = list;
    const key = this.org?.key;
    this.org = key ? (list.find((o) => o.key === key) ?? null) : null;
    this.notify();
  }

  selectOrg(org: Org): void {
    this.org = org;
    this.prefs.set(kOrg, org.key);
    this.notify();
  }

  /** Back to the org list. */
  leaveOrg(): void {
    this.org = null;
    this.notify();
  }

  private async whileBusy(step: () => Promise<void>): Promise<void> {
    this.busy = true;
    this.notify();
    try {
      await step();
    } finally {
      this.busy = false;
      this.notify();
    }
  }
}
