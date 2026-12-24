// Settings, GitHub: the board's GitHub App, the org's
// installations of it, and how each repository is read (with the app, with
// THRUM_GITHUB_TOKEN, or not at all). Connect opens the app's install page on GitHub, which
// sends the browser back to `/#/settings/github?org=KEY&github=connected` (or `failed`).
// Below them, the workflow the board starts for jobs labelled `github` (a dispatch).

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Bot, Building, CircleAlert, CircleCheck, KeyRound, Plug, RefreshCw, TriangleAlert, User } from 'lucide-react';
import { useEffect, useState } from 'react';
import { useSearchParams } from 'react-router-dom';
import type {
  Dispatch,
  GitHubDisconnected,
  GitHubInstallation,
  GitHubRepository,
  GitHubView,
  HistorySynced,
  Org,
} from '../../api/models';
import { formatTime } from '../../shared/lib/format';
import { QueryView, Readable, Panel, Tag } from '../../shared/ui/common';
import { ConfirmDialog, DialogShell, Field } from '../../shared/ui/dialogs';
import { useBusy, useDialog, useSession } from '../../shared/providers';

/** Where the browser goes; tests replace it, as jsdom does not navigate. */
export const browser = {
  assign: (url: string) => window.location.assign(url),
};

export function GitHubTab({ org }: { org: Org }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const { busy, run } = useBusy();
  const [params, setParams] = useSearchParams();
  // GitHub's return: read once, then the address loses it so a reload does not say it again.
  const [returned] = useState(() => params.get('github'));
  useEffect(() => {
    if (params.has('github') || params.has('org')) setParams({}, { replace: true });
  }, [params, setParams]);

  const key = ['github', org.key];
  const view = useQuery({
    queryKey: key,
    queryFn: () => session.request((api) => api.getGitHub(org.key)),
  });

  const connect = () =>
    run(async () => {
      const { url } = await session.request((api) => api.connectGitHub(org.key));
      browser.assign(url);
    });

  /** Reads every repository from GitHub now, says what came of it, then shows the view again. */
  const readNow = async () => {
    const answer: { synced?: HistorySynced } = {};
    await run(async () => {
      answer.synced = await session.request((api) => api.syncHistory(org.key));
    });
    const synced = answer.synced;
    if (!synced) return;
    void queries.invalidateQueries({ queryKey: key });
    await dialog<void>((close) => <SyncedDialog synced={synced} close={close} />);
  };

  const disconnect = async (i: GitHubInstallation) => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title={`Disconnect ${i.accountLogin}?`}
        body="The board forgets this installation and its tokens: its repositories are read with THRUM_GITHUB_TOKEN, if the board holds one. The app stays installed on GitHub until someone uninstalls it there."
        action="Disconnect"
        close={close}
        testId="github.disconnect.confirm"
      />
    ));
    if (!ok) return;
    const answer: { gone?: GitHubDisconnected } = {};
    await run(async () => {
      answer.gone = await session.request((api) => api.disconnectGitHub(org.key, i.installationId));
    });
    const gone = answer.gone;
    if (!gone) return;
    void queries.invalidateQueries({ queryKey: key });
    await dialog<void>((close) => <DisconnectedDialog gone={gone} close={close} />);
  };

  return (
    <Readable>
      {returned === 'connected' && (
        <div className="callout success" data-testid="github.connected">
          <CircleCheck size={18} aria-hidden />
          <span className="callout-text">
            <span className="strong">GitHub is connected</span>
            <span className="small">The board reads the installation's repositories with the app from now on.</span>
          </span>
        </div>
      )}
      {returned === 'failed' && (
        <div className="callout error" data-testid="github.failed">
          <CircleAlert size={18} aria-hidden />
          <span className="callout-text">
            <span className="strong">GitHub was not connected</span>
            <span className="small">GitHub's page said why. Connect again, signed in to GitHub as someone who can reach the installation.</span>
          </span>
        </div>
      )}
      <QueryView query={view}>
        {(g) => (
          <GitHubBody
            view={g}
            busy={busy}
            onConnect={() => void connect()}
            onDisconnect={(i) => void disconnect(i)}
            onReadNow={() => void readNow()}
          />
        )}
      </QueryView>
      <DispatchPanel org={org} />
    </Readable>
  );
}

const noDispatch: Dispatch = { repo: '', workflow: 'thrum-station.yml', ref: 'main', tokenEnv: 'THRUM_GITHUB_TOKEN' };

/**
 * The workflow the board starts for each queued job labelled `github`, with input `job_id`:
 * the station runs in GitHub Actions instead of on a runner of the org's own.
 */
export function DispatchPanel({ org }: { org: Org }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const { busy, run } = useBusy();
  const key = ['org', org.key];
  const detail = useQuery({
    queryKey: key,
    queryFn: () => session.request((api) => api.getOrg(org.key)),
  });
  const [draft, setDraft] = useState<Dispatch | null>(null);
  const saved = detail.data?.dispatch ?? null;
  const shown = draft ?? saved ?? noDispatch;
  const set = (next: Partial<Dispatch>) => setDraft({ ...shown, ...next });

  const save = (dispatch: Dispatch | null) =>
    run(async () => {
      await session.request((api) => api.setDispatch(org.key, dispatch));
      setDraft(null);
      await queries.invalidateQueries({ queryKey: key });
    });

  const stop = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title="Stop starting the workflow?"
        body="Jobs labelled github then wait for a runner of the org that has the label."
        action="Stop"
        close={close}
        testId="dispatch.stop.confirm"
      />
    ));
    if (ok) await save(null);
  };

  return (
    <Panel title="Stations in GitHub Actions" testId="dispatch">
      <QueryView query={detail}>
        {() => (
          <form
            className="stack"
            onSubmit={(e) => {
              e.preventDefault();
              void save({
                repo: shown.repo.trim(),
                workflow: shown.workflow.trim(),
                ref: shown.ref.trim(),
                tokenEnv: shown.tokenEnv.trim(),
              });
            }}
          >
            <p className="small muted" data-testid="dispatch.status">
              {saved
                ? `Each job labelled github starts ${saved.workflow} on ${saved.repo} at ${saved.ref}, with input job_id.`
                : 'Off: jobs labelled github wait for a runner of the org that has the label.'}
            </p>
            <Field
              label="Repository"
              value={shown.repo}
              onChange={(repo) => set({ repo })}
              hint="owner/name"
              testId="dispatch.repo"
            />
            <Field
              label="Workflow file"
              value={shown.workflow}
              onChange={(workflow) => set({ workflow })}
              hint="thrum-station.yml"
              testId="dispatch.workflow"
            />
            <Field label="Branch or tag" value={shown.ref} onChange={(ref) => set({ ref })} testId="dispatch.ref" />
            <Field
              label="GitHub token"
              value={shown.tokenEnv}
              onChange={(tokenEnv) => set({ tokenEnv })}
              helper="The name of an org secret, else of a variable on the board's host. It needs the actions write permission on the repository."
              testId="dispatch.tokenEnv"
            />
            <div className="row">
              <button type="submit" className="btn filled" disabled={busy} data-testid="dispatch.save">
                {saved ? 'Save' : 'Start the workflow for github jobs'}
              </button>
              {saved && (
                <button type="button" className="btn text" disabled={busy} onClick={() => void stop()} data-testid="dispatch.stop">
                  Stop
                </button>
              )}
            </div>
          </form>
        )}
      </QueryView>
    </Panel>
  );
}

function GitHubBody({
  view: g,
  busy,
  onConnect,
  onDisconnect,
  onReadNow,
}: {
  view: GitHubView;
  busy: boolean;
  onConnect: () => void;
  onDisconnect: (i: GitHubInstallation) => void;
  onReadNow: () => void;
}) {
  return (
    <div className="stack">
      {g.warning && (
        <div className="callout warning" data-testid="github.warning">
          <TriangleAlert size={18} aria-hidden />
          <span className="callout-text">
            <span className="strong">{g.warning}</span>
          </span>
        </div>
      )}
      <Panel title="GitHub App">
        <div className="card list-row" data-testid="github.app">
          <Bot size={22} aria-hidden />
          <span className="row-card-text">
            {g.app.configured ? (
              <>
                <span>
                  Set up{g.app.slug ? <> as <span className="mono">{g.app.slug}</span></> : null}
                </span>
                <span className="small muted">Install it on a GitHub account to read that account's repositories with it.</span>
              </>
            ) : (
              <>
                <span>Not set up on this board</span>
                {g.app.problems.length > 0 && (
                  <ul className="small muted" data-testid="github.problems">
                    {g.app.problems.map((p) => (
                      <li key={p}>{p}</li>
                    ))}
                  </ul>
                )}
              </>
            )}
          </span>
        </div>
        <div className="card list-row" data-testid="github.token">
          <KeyRound size={22} aria-hidden />
          <span className="row-card-text">
            <span className="mono">THRUM_GITHUB_TOKEN</span>
            <span className="small muted">
              {g.token
                ? 'Held: repositories whose owner has no installation are read with it.'
                : 'Not held: a repository whose owner has no installation is not read.'}
            </span>
          </span>
        </div>
        <div>
          <button
            className="btn filled"
            disabled={busy || !g.app.configured}
            title={g.app.configured ? undefined : 'The board has no GitHub App: its host sets one up first.'}
            onClick={onConnect}
            data-testid="github.connect"
          >
            <Plug size={18} aria-hidden /> Connect GitHub
          </button>
          {!g.app.configured && (
            <p className="small muted" data-testid="github.connect.reason">
              Connecting needs the board's GitHub App: its host sets one up first.
            </p>
          )}
        </div>
      </Panel>
      <Panel title="Installations">
        {g.installations.length === 0 ? (
          <p className="small muted">No GitHub account connected yet.</p>
        ) : (
          <div className="stack">
            {g.installations.map((i) => (
              <InstallationRow key={i.installationId} installation={i} busy={busy} onDisconnect={onDisconnect} />
            ))}
          </div>
        )}
      </Panel>
      <Panel
        title="Repositories"
        trailing={
          <button className="btn tonal compact" disabled={busy} onClick={onReadNow} data-testid="github.readNow">
            <RefreshCw size={16} aria-hidden /> Read now
          </button>
        }
      >
        {g.repositories.length === 0 ? (
          <p className="small muted">No repository yet: add one to a project.</p>
        ) : (
          <div className="table-scroll">
            <table className="github-repositories" data-testid="github.repositories">
              <thead>
                <tr>
                  <th>Repository</th>
                  <th>Project</th>
                  <th>Read with</th>
                  <th>Last read</th>
                  <th>Error</th>
                </tr>
              </thead>
              <tbody>
                {g.repositories.map((r) => (
                  <RepositoryLine key={r.id} repository={r} />
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
    </div>
  );
}

function InstallationRow({
  installation: i,
  busy,
  onDisconnect,
}: {
  installation: GitHubInstallation;
  busy: boolean;
  onDisconnect: (i: GitHubInstallation) => void;
}) {
  const reaches = i.repositorySelection === 'all' ? 'all repositories' : i.repositories.join(', ') || 'no repository';
  return (
    <div className="card list-row" data-testid={`github.installation.${i.installationId}`}>
      {i.accountType === 'User' ? <User size={22} aria-hidden /> : <Building size={22} aria-hidden />}
      <span className="row-card-text">
        <span className="wrap tight">
          <span className="mono">{i.accountLogin}</span>
          <span className="small muted">{i.accountType === 'User' ? 'person' : 'organization'}</span>
          {i.suspendedAt && (
            <Tag tone="error" filled testId={`github.suspended.${i.installationId}`}>
              SUSPENDED
            </Tag>
          )}
        </span>
        <span className="small">{reaches}</span>
        <span className="small muted">
          Connected{i.connectedBy ? ` by ${i.connectedBy}` : ''} {formatTime(i.connectedAt)}
          {i.suspendedAt ? ` · suspended ${formatTime(i.suspendedAt)}` : ''}
        </span>
      </span>
      <button
        className="btn text"
        disabled={busy}
        onClick={() => onDisconnect(i)}
        data-testid={`github.disconnect.${i.installationId}`}
      >
        Disconnect
      </button>
    </div>
  );
}

function RepositoryLine({ repository: r }: { repository: GitHubRepository }) {
  return (
    <tr data-testid={`github.repository.${r.name}`}>
      <td className="mono">{r.githubFullName ?? r.name}</td>
      <td>{r.project}</td>
      <td>{r.via === 'app' ? 'the app' : r.via === 'token' ? 'THRUM_GITHUB_TOKEN' : 'nothing: not read'}</td>
      <td>{r.syncedAt ? formatTime(r.syncedAt) : 'never'}</td>
      <td className={r.error ? 'error-text' : 'muted'}>
        {r.error ? `${r.error}${r.errorAt ? ` (${formatTime(r.errorAt)})` : ''}` : '—'}
      </td>
    </tr>
  );
}

/** What the board answered: the app is still installed on GitHub until someone uninstalls it there. */
function DisconnectedDialog({ gone, close }: { gone: GitHubDisconnected; close: () => void }) {
  return (
    <DialogShell
      title={`${gone.accountLogin} disconnected`}
      width={480}
      onSubmit={close}
      actions={
        <button type="submit" className="btn filled" data-testid="github.disconnected.done">
          Done
        </button>
      }
    >
      <p data-testid="github.disconnected.message">{gone.message}</p>
      <p>
        Uninstall the app on GitHub too, or it keeps its access to the account:{' '}
        <a href={gone.uninstallUrl} target="_blank" rel="noopener noreferrer" data-testid="github.uninstall">
          uninstall on GitHub
        </a>
        .
      </p>
    </DialogShell>
  );
}

/** What a read from GitHub did: how many were read, which GitHub refused, which had no credential. */
function SyncedDialog({ synced, close }: { synced: HistorySynced; close: () => void }) {
  return (
    <DialogShell
      title="Read from GitHub"
      width={480}
      onSubmit={close}
      actions={
        <button type="submit" className="btn filled" data-testid="github.synced.done">
          Done
        </button>
      }
    >
      <p data-testid="github.synced.count">
        {synced.repositories === 1 ? '1 repository read.' : `${synced.repositories} repositories read.`}
      </p>
      {synced.failed.length > 0 && (
        <>
          <p>GitHub refused:</p>
          <ul data-testid="github.synced.failed">
            {synced.failed.map((f) => (
              <li key={f.repository}>
                <span className="mono">{f.repository}</span>: {f.error}
              </li>
            ))}
          </ul>
        </>
      )}
      {synced.withoutCredentials.length > 0 && (
        <p data-testid="github.synced.withoutCredentials">
          Not read, no installation and no THRUM_GITHUB_TOKEN: {synced.withoutCredentials.join(', ')}.
        </p>
      )}
    </DialogShell>
  );
}
