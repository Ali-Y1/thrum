import { type Json, bool, int, list, obj, str, strOrNull, strings, time, timeOrNull } from './decode';

// ---- GitHub ----------------------------------------------------------

/** An account the board's GitHub App is installed on, connected to the org. */
export interface GitHubInstallation {
  installationId: number;
  accountLogin: string;
  /** `Organization` or `User`. */
  accountType: string;
  /** `all`: every repository of the account; `selected`: those in [repositories]. */
  repositorySelection: string;
  repositories: string[];
  suspendedAt: Date | null;
  connectedBy: string | null;
  connectedAt: Date;
  uninstallUrl: string;
}

export const decodeGitHubInstallation = (j: Json): GitHubInstallation => ({
  installationId: int(j, 'installation_id', 'Installation'),
  accountLogin: str(j, 'account_login', 'Installation'),
  accountType: str(j, 'account_type', 'Installation'),
  repositorySelection: strOrNull(j, 'repository_selection') ?? 'selected',
  repositories: strings(j, 'repositories'),
  suspendedAt: timeOrNull(j, 'suspended_at'),
  connectedBy: strOrNull(j, 'connected_by'),
  connectedAt: time(j, 'connected_at', 'Installation'),
  uninstallUrl: str(j, 'uninstall_url', 'Installation'),
});

/** How the board reads one repository: with the app, with THRUM_GITHUB_TOKEN, or not at all (null). */
export interface GitHubRepository {
  id: string;
  name: string;
  project: string;
  githubFullName: string | null;
  via: 'app' | 'token' | null;
  syncedAt: Date | null;
  error: string | null;
  errorAt: Date | null;
}

export const decodeGitHubRepository = (j: Json): GitHubRepository => {
  const via = j['via'];
  return {
    id: str(j, 'id', 'GitHub repository'),
    name: str(j, 'name', 'GitHub repository'),
    project: str(j, 'project', 'GitHub repository'),
    githubFullName: strOrNull(j, 'github_full_name'),
    via: via === 'app' || via === 'token' ? via : null,
    syncedAt: timeOrNull(j, 'synced_at'),
    error: strOrNull(j, 'error'),
    errorAt: timeOrNull(j, 'error_at'),
  };
};

/** `GET /orgs/{key}/github`: the board's app, the org's installations, and each repository's credential. */
export interface GitHubView {
  app: { configured: boolean; slug: string | null; problems: string[] };
  /** THRUM_GITHUB_TOKEN is held, as an org secret or on the host. */
  token: boolean;
  installations: GitHubInstallation[];
  repositories: GitHubRepository[];
  /** Set when neither an installation nor a token reads the repositories. */
  warning: string | null;
}

export const decodeGitHubView = (j: Json): GitHubView => {
  const app = obj(j, 'app', 'GitHub');
  return {
    app: { configured: bool(app, 'configured'), slug: strOrNull(app, 'slug'), problems: strings(app, 'problems') },
    token: bool(j, 'token'),
    installations: list(j, 'installations', decodeGitHubInstallation),
    repositories: list(j, 'repositories', decodeGitHubRepository),
    warning: strOrNull(j, 'warning'),
  };
};

/** `POST /orgs/{key}/github/connect`: the app's install page, good for 15 minutes. */
export interface GitHubConnect {
  url: string;
  expiresAt: Date;
}

export const decodeGitHubConnect = (j: Json): GitHubConnect => ({
  url: str(j, 'url', 'GitHub connect'),
  expiresAt: time(j, 'expires_at', 'GitHub connect'),
});

/** `POST /orgs/{key}/history/sync`: how many repositories were read, which GitHub refused, which had no credential. */
export interface HistorySynced {
  repositories: number;
  failed: { repository: string; error: string }[];
  withoutCredentials: string[];
}

export const decodeHistorySynced = (j: Json): HistorySynced => ({
  repositories: int(j, 'repositories', 'History sync'),
  failed: list(j, 'failed', (f) => ({ repository: str(f, 'repository', 'History sync'), error: str(f, 'error', 'History sync') })),
  withoutCredentials: strings(j, 'without_credentials'),
});

/** `DELETE /orgs/{key}/github/installations/{id}`: the app stays installed until uninstalled at [uninstallUrl]. */
export interface GitHubDisconnected {
  installationId: number;
  accountLogin: string;
  uninstallUrl: string;
  message: string;
}

export const decodeGitHubDisconnected = (j: Json): GitHubDisconnected => ({
  installationId: int(j, 'installation_id', 'GitHub disconnect'),
  accountLogin: str(j, 'account_login', 'GitHub disconnect'),
  uninstallUrl: str(j, 'uninstall_url', 'GitHub disconnect'),
  message: str(j, 'message', 'GitHub disconnect'),
});
