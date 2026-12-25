// Staff: the org's secrets. Set one, rotate its value,
// change which stations receive it, or delete it; values are written, never read back. After
// a rotation of the board's key, rekey seals them all under the new one. The org's webhook
// and handoff secrets are rotated (or, for an older org, shown once) here too, and the audit
// log says who set what and which jobs received it.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { EllipsisVertical, KeyRound, Plus, RefreshCw } from 'lucide-react';
import { useState } from 'react';
import { ApiError } from '../../api/client';
import {
  causeLabel,
  humanize,
  secretNamePattern,
  stationKinds,
  type HmacSecret,
  type OrgEvent,
  type OrgSecret,
} from '../../api/models';
import { formatTime, formatUsd } from '../../shared/lib/format';
import { Secret } from '../account/account';
import { IconButton, QueryView, Readable, Section } from '../../shared/ui/common';
import { ConfirmDialog, DialogShell, Field, SelectField } from '../../shared/ui/dialogs';
import { Menu } from '../../shared/ui/menu';
import { useDialog, useSession, useShowError } from '../../shared/providers';
import { ScreenFrame } from '../account/screen-frame';

export function SecretsScreen({ embedded = false }: { embedded?: boolean }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const showError = useShowError();
  const org = session.org!;
  const secrets = useQuery({
    queryKey: ['secrets', org.key],
    queryFn: () => session.request((api) => api.listSecrets(org.key)),
    retry: false,
  });
  const projects = useQuery({
    queryKey: ['projects', org.key],
    queryFn: () => session.request((api) => api.listProjects(org.key)),
  });
  const events = useQuery({
    queryKey: ['org-events', org.key],
    queryFn: () => session.request((api) => api.listOrgEvents(org.key)),
  });
  const reload = () => {
    void queries.invalidateQueries({ queryKey: ['secrets', org.key] });
    void queries.invalidateQueries({ queryKey: ['org-events', org.key] });
  };
  const noKey = secrets.error instanceof ApiError && secrets.error.status === 409;

  const edit = async (existing?: OrgSecret) => {
    const input = await dialog<SecretInput>((close) => (
      <SecretDialog existing={existing} projects={(projects.data ?? []).map((p) => p.slug)} close={close} />
    ));
    if (!input) return;
    try {
      await session.request((api) => api.putSecret(org.key, input.name, input));
      reload();
    } catch (e) {
      await showError(e);
    }
  };

  const remove = async (s: OrgSecret) => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title={`Delete ${s.name}?`}
        body="Its value is gone for good: stations that use it run without it from their next job."
        action="Delete"
        close={close}
        testId="secret.confirm"
      />
    ));
    if (!ok) return;
    try {
      await session.request((api) => api.deleteSecret(org.key, s.name, s.project));
      reload();
    } catch (e) {
      await showError(e);
    }
  };

  const hmac = async (which: HmacSecret, rotate: boolean) => {
    const label = which === 'webhook' ? 'webhook' : 'handoff';
    if (rotate) {
      const ok = await dialog<boolean>((close) => (
        <ConfirmDialog
          title={`New ${label} secret?`}
          body={
            which === 'webhook'
              ? "The current one stops working at once: GitHub's webhooks fail until each is given the new one."
              : 'The current one stops working at once: the product that files reports fails until it is given the new one.'
          }
          action="New secret"
          close={close}
          testId={`${which}.confirm`}
        />
      ));
      if (!ok) return;
    }
    try {
      const value = await session.request((api) =>
        rotate ? api.rotateOrgSecret(org.key, which) : api.revealOrgSecret(org.key, which),
      );
      reload();
      await dialog<void>(
        (close) => (
          <DialogShell
            title={which === 'webhook' ? 'Webhook secret' : 'Handoff secret'}
            width={480}
            onSubmit={close}
            actions={
              <button type="submit" className="btn filled" data-testid={`${which}.done`}>
                Done
              </button>
            }
          >
            <p>
              {which === 'webhook'
                ? 'Copy it now: it is shown this once. Paste it into each GitHub webhook of this organization.'
                : 'Copy it now: it is shown this once. Give it to the product that files reports here (its handoff).'}
            </p>
            <Secret label={which === 'webhook' ? 'Webhook secret' : 'Handoff secret'} value={value} />
          </DialogShell>
        ),
        { dismissible: false },
      );
    } catch (e) {
      await showError(e);
    }
  };

  const rekey = async () => {
    try {
      const done = await session.request((api) => api.rekeySecrets(org.key));
      reload();
      await dialog<void>((close) => (
        <DialogShell
          title="Sealed under the new key"
          onSubmit={close}
          actions={
            <button type="submit" className="btn filled" data-testid="rekey.done">
              Done
            </button>
          }
        >
          <p data-testid="rekey.result">
            {`${done.rekeyed.length} sealed again, ${done.skipped} already under it.`}
            {done.unreadable.length > 0 &&
              ` Under a key the board no longer has: ${done.unreadable.join(', ')}. Set each again.`}
          </p>
        </DialogShell>
      ));
    } catch (e) {
      await showError(e);
    }
  };
  const stale = (secrets.data ?? []).filter((s) => !s.keyMatches && s.opens).length;

  return (
    <ScreenFrame
      embedded={embedded}
      title="Secrets"
      actions={
        <>
          {embedded && !noKey && (
            <button className="btn tonal compact" onClick={() => void edit()} data-testid="secrets.new">
              <Plus size={16} aria-hidden /> New secret
            </button>
          )}
          <IconButton icon={RefreshCw} label="Refresh" onClick={reload} />
        </>
      }
    >
        <Readable>
          <div className="stack">
            {noKey ? (
              <p className="centered-text" data-testid="secrets.noKey">
                This board keeps no secrets: THRUM_SECRETS_KEY is not set on its host.
              </p>
            ) : (
              <QueryView query={secrets}>
                {(list) =>
                  list.length === 0 ? (
                    <p className="centered-text">
                      No secret yet. A secret reaches only the stations you name, as an environment variable of their
                      run: a stage token for verify, for example. Give a station a low-privilege token of a test
                      company: an agent holding a token can leak it.
                    </p>
                  ) : (
                    <div className="stack">
                      {list.map((s) => (
                        <SecretRow key={`${s.project ?? ''}/${s.name}`} secret={s} onEdit={edit} onRemove={remove} />
                      ))}
                    </div>
                  )
                }
              </QueryView>
            )}
            {stale > 0 && (
              <div className="card" data-testid="secrets.stale">
                <p>
                  {stale === 1 ? 'One secret is' : `${stale} secrets are`} still sealed with the board's previous key.
                  Seal them under the new one before the old key is removed from the host.
                </p>
                <button className="btn filled" onClick={() => void rekey()} data-testid="secrets.rekey">
                  Seal under the new key
                </button>
              </div>
            )}
            <Section title="Webhook and handoff secrets">
              <p className="small muted">
                GitHub signs its webhooks with the webhook secret; a product that files reports here signs them with the
                handoff secret. Both were shown when the organization was created; make a new one if it is lost.
              </p>
              {(['webhook', 'handoff'] as const).map((which) => (
                <div key={which} className="wrap">
                  <button className="btn tonal" onClick={() => void hmac(which, true)} data-testid={`${which}.rotate`}>
                    {which === 'webhook' ? 'New webhook secret' : 'New handoff secret'}
                  </button>
                  <button className="btn text" onClick={() => void hmac(which, false)} data-testid={`${which}.reveal`}>
                    Show it once (older organizations)
                  </button>
                </div>
              ))}
            </Section>
            <Section title="Log">
              <QueryView query={events}>
                {(list) =>
                  list.length === 0 ? (
                    <p className="small muted">Nothing yet.</p>
                  ) : (
                    <ul className="stack" data-testid="secrets.log">
                      {list.map((e) => (
                        <li key={e.id} className="small">
                          <span className="muted">{formatTime(e.createdAt)}</span> {eventLine(e)}
                        </li>
                      ))}
                    </ul>
                  )
                }
              </QueryView>
            </Section>
          </div>
        </Readable>
      {!embedded && !noKey && (
        <button className="fab" onClick={() => void edit()} data-testid="secrets.new">
          <Plus size={20} aria-hidden /> New secret
        </button>
      )}
    </ScreenFrame>
  );
}

function SecretRow({
  secret: s,
  onEdit,
  onRemove,
}: {
  secret: OrgSecret;
  onEdit: (s: OrgSecret) => Promise<void>;
  onRemove: (s: OrgSecret) => Promise<void>;
}) {
  const id = `${s.project ?? 'org'}.${s.name}`;
  return (
    <div className="card list-row" data-testid={`secret.${id}`}>
      <KeyRound size={22} aria-hidden />
      <span className="row-card-text">
        <span className="mono">{s.name}</span>
        <span className="small muted">
          {[
            s.project ?? 'every project',
            s.boardOwn ? 'the board’s own' : s.stations.map(humanize).join(', '),
            s.sessions ? 'sessions too' : null,
            s.connections ? 'connections' : null,
            s.keyMatches ? null : s.opens ? 'under the previous key' : 'sealed with a key the board does not have: set it again',
            `set${s.setBy ? ` by ${s.setBy}` : ''} ${formatTime(s.setAt)}`,
          ]
            .filter(Boolean)
            .join(' · ')}
        </span>
      </span>
      <Menu
        icon={EllipsisVertical}
        label="Secret actions"
        testId={`secret.menu.${id}`}
        entries={[
          { label: 'Change', onSelect: () => void onEdit(s), testId: 'secret.edit' },
          { label: 'Delete', onSelect: () => void onRemove(s), testId: 'secret.delete' },
        ]}
      />
    </div>
  );
}

/** One line of the audit log, names only. */
export function eventLine(e: OrgEvent): string {
  const d = e.data as Record<string, unknown>;
  const who = e.actor ?? (e.actorKind === 'system' ? 'the board' : e.actorKind);
  const names = Array.isArray(d['names']) ? (d['names'] as string[]).join(', ') : '';
  const where = d['project'] ? ` in ${String(d['project'])}` : '';
  const to = d['to'] as Record<string, unknown> | undefined;
  const holder = to?.['runner'] ? `runner ${String(to['runner'])}` : 'a session';
  switch (e.kind) {
    case 'secret_set':
      return `${who} set ${String(d['name'])}${where}`;
    case 'secret_rotated':
      return `${who} gave ${String(d['name'])}${where} a new value`;
    case 'secret_scoped':
      return `${who} changed who receives ${String(d['name'])}${where}`;
    case 'secret_deleted':
      return `${who} deleted ${String(d['name'])}${where}`;
    case 'secrets_delivered':
      return `${String(d['item'])} ${String(d['station'])} received ${names} (${holder})`;
    case 'secrets_withheld':
      return `${String(d['item'])} ${String(d['station'])} ran without ${names}: ${String(d['reason'])}`;
    case 'webhook_secret_rotated':
      return `${who} made a new webhook secret`;
    case 'webhook_secret_revealed':
      return `${who} was shown the webhook secret`;
    case 'handoff_secret_rotated':
      return `${who} made a new handoff secret`;
    case 'handoff_secret_revealed':
      return `${who} was shown the handoff secret`;
    case 'secrets_rekeyed': {
      const unreadable = Array.isArray(d['unreadable']) ? (d['unreadable'] as string[]) : [];
      return `${who} sealed ${names || 'no secret'} under the new key${
        unreadable.length > 0 ? `; ${unreadable.join(', ')} could not be opened` : ''
      }`;
    }
    case 'embeddings_failed':
      return `Embedding items started failing: ${String(d['cause'])}`;
    case 'embeddings_recovered':
      return 'Embedding items works again';
    // A runner said it cannot work, or that it can again.
    case 'runner_unhealthy':
      return `Runner ${String(d['runner'])} cannot work: ${causeLabel(String(d['cause']))}${
        d['detail'] ? ` (${String(d['detail'])})` : ''
      }`;
    case 'runner_recovered':
      return `Runner ${String(d['runner'])} works again (it had: ${causeLabel(String(d['cause']))})`;
    // Said once; nothing is rerun until staff grant the app Actions: Read and write.
    case 'ci_rerun_unavailable':
      return (
        `GitHub refused to rerun failed CI jobs in ${String(d['repository'])} (${String(d['reason'])}): ` +
        'the board reruns none until its app has Actions: Read and write'
      );
    case 'context_proposed':
      return d['outcome'] === 'proposed'
        ? `${who} drafted a context proposal (${formatUsd(Number(d['cost_usd_micros'] ?? 0))})`
        : `Drafting a context proposal failed: ${String(d['cause'])}`;
    default:
      return `${humanize(e.kind)} by ${who}`;
  }
}

interface SecretInput {
  name: string;
  project: string | null;
  stations: string[];
  sessions: boolean;
  /** A connection may name it as ${NAME}. */
  connections: boolean;
  /** Left out when changing who receives an existing secret. */
  value?: string;
}

function SecretDialog({
  existing,
  projects,
  close,
}: {
  existing?: OrgSecret;
  projects: string[];
  close: (value?: SecretInput) => void;
}) {
  const [name, setName] = useState(existing?.name ?? '');
  const [project, setProject] = useState(existing?.project ?? '');
  const [value, setValue] = useState('');
  const [stations, setStations] = useState<Set<string>>(new Set(existing?.stations ?? []));
  const [sessions, setSessions] = useState(existing?.sessions ?? false);
  const [connections, setConnections] = useState(existing?.connections ?? false);
  const [errors, setErrors] = useState<{ name?: string; value?: string; stations?: string }>({});
  const boardOwn = name.startsWith('THRUM_');
  const submit = () => {
    const found: typeof errors = {};
    if (!secretNamePattern.test(name)) found.name = 'Capitals, digits and _, starting with a capital: STAGE_TOKEN.';
    if (!existing && !value) found.value = 'A new secret needs a value.';
    if (!boardOwn && stations.size === 0 && !connections) {
      found.stations = 'Choose the stations whose jobs receive it, or let connections name it.';
    }
    setErrors(found);
    if (Object.keys(found).length > 0) return;
    close({
      name,
      project: project || null,
      stations: boardOwn ? [] : stationKinds.filter((k) => stations.has(k)),
      sessions: boardOwn ? false : sessions,
      connections: boardOwn ? false : connections,
      ...(value ? { value } : {}),
    });
  };
  const toggle = (kind: string, on: boolean) =>
    setStations((s) => {
      const next = new Set(s);
      if (on) next.add(kind);
      else next.delete(kind);
      return next;
    });
  return (
    <DialogShell
      title={existing ? `Change ${existing.name}` : 'New secret'}
      width={480}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="secret.save">
            Save
          </button>
        </>
      }
    >
      {!existing && (
        <>
          <Field
            label="Name"
            value={name}
            onChange={(v) => setName(v.toUpperCase())}
            error={errors.name}
            hint="STAGE_TOKEN"
            helper="An environment variable of the run. THRUM_GITHUB_TOKEN is the board's own."
            autoFocus
            testId="secret.name"
          />
          <SelectField
            label="Project"
            value={project}
            onChange={setProject}
            testId="secret.project"
            options={[{ value: '', label: 'Every project' }, ...projects.map((p) => ({ value: p, label: p }))]}
          />
        </>
      )}
      <Field
        label={existing ? 'New value (empty keeps the current one)' : 'Value'}
        value={value}
        onChange={setValue}
        error={errors.value}
        type="password"
        autoComplete="new-password"
        helper="Write-only: nobody can read it back, you included."
        testId="secret.value"
      />
      {boardOwn ? (
        <p className="small muted">The board reads it itself; no station or session receives it.</p>
      ) : (
        <fieldset className="stack">
          <legend>Stations that receive it</legend>
          <div className="wrap">
            {stationKinds.map((k) => (
              <label key={k}>
                <input
                  type="checkbox"
                  checked={stations.has(k)}
                  onChange={(e) => toggle(k, e.target.checked)}
                  data-testid={`secret.station.${k}`}
                />{' '}
                {humanize(k)}
              </label>
            ))}
          </div>
          {errors.stations && <div className="field-error">{errors.stations}</div>}
          <label>
            <input
              type="checkbox"
              checked={sessions}
              onChange={(e) => setSessions(e.target.checked)}
              data-testid="secret.sessions"
            />{' '}
            Also a job claimed into a person's Claude Code session
          </label>
          <label>
            <input
              type="checkbox"
              checked={connections}
              onChange={(e) => setConnections(e.target.checked)}
              data-testid="secret.connections"
            />{' '}
            Connections may name it as {'${'}{name || 'NAME'}{'}'}
          </label>
        </fieldset>
      )}
    </DialogShell>
  );
}
