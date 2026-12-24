// Staff: the org's runners. Enrol one (its token is shown
// once), pause or resume one, give one a new token, or remove one. Each says
// whether it is online and, when it reported it cannot work, why and what fixes it.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Cloud, EllipsisVertical, Monitor, Plus, RefreshCw } from 'lucide-react';
import { useState } from 'react';
import { capitalized, causeLabel, humanize, type Runner, type RunnerCreated, type RunnerHealth } from '../../api/models';
import { formatAge, formatTime } from '../../shared/lib/format';
import { Secret } from '../account/account';
import { FixText } from '../items/attention';
import { IconButton, QueryView, Readable } from '../../shared/ui/common';
import { ConfirmDialog, DialogShell, Field, SelectField } from '../../shared/ui/dialogs';
import { Menu } from '../../shared/ui/menu';
import { useDialog, useSession, useShowError } from '../../shared/providers';
import { ScreenFrame } from '../account/screen-frame';

export function RunnersScreen({ embedded = false }: { embedded?: boolean }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const showError = useShowError();
  const org = session.org!;
  const [toggling, setToggling] = useState<Set<string>>(new Set());
  const runners = useQuery({
    queryKey: ['runners', org.key],
    queryFn: () => session.request((api) => api.listRunners(org.key)),
  });
  const reload = () => void queries.invalidateQueries({ queryKey: ['runners', org.key] });

  const showToken = (created: RunnerCreated, rotated: boolean) =>
    dialog<void>((close) => <RunnerTokenDialog created={created} rotated={rotated} close={close} />, {
      dismissible: false,
    });

  const create = async () => {
    const input = await dialog<NewRunner>((close) => <NewRunnerDialog close={close} />);
    if (!input) return;
    try {
      const created = await session.request((api) => api.createRunner(org.key, input.name, input.kind, input.labels));
      reload();
      await showToken(created, false);
    } catch (e) {
      await showError(e);
    }
  };

  const setPaused = async (r: Runner, paused: boolean) => {
    setToggling((s) => new Set(s).add(r.id));
    try {
      await session.request((api) => api.setRunnerPaused(org.key, r.id, paused));
      reload();
    } catch (e) {
      await showError(e);
    } finally {
      setToggling((s) => {
        const next = new Set(s);
        next.delete(r.id);
        return next;
      });
    }
  };

  const confirm = (title: string, body: string, action: string) =>
    dialog<boolean>((close) => <ConfirmDialog title={title} body={body} action={action} close={close} testId="runner.confirm" />);

  const rotate = async (r: Runner) => {
    const ok = await confirm(
      `New token for "${r.name}"?`,
      'Its current token stops working at once: the runner takes no new job until it is started with the new one. A job it is running may finish.',
      'New token',
    );
    if (!ok) return;
    try {
      const rotated = await session.request((api) => api.rotateRunnerToken(org.key, r.id));
      reload();
      await showToken(rotated, true);
    } catch (e) {
      await showError(e);
    }
  };

  const remove = async (r: Runner) => {
    const ok = await confirm(
      `Remove "${r.name}"?`,
      'Its token stops working, and a job it is running goes back to the queue for another runner.',
      'Remove',
    );
    if (!ok) return;
    try {
      await session.request((api) => api.deleteRunner(org.key, r.id));
      reload();
    } catch (e) {
      await showError(e);
    }
  };

  const newButton = (
    <button className="btn tonal compact" onClick={() => void create()} data-testid="runners.new">
      <Plus size={16} aria-hidden /> New runner
    </button>
  );

  return (
    <ScreenFrame
      embedded={embedded}
      title="Runners"
      actions={
        <>
          {embedded && newButton}
          <IconButton icon={RefreshCw} label="Refresh" onClick={() => void runners.refetch()} />
        </>
      }
    >
        <QueryView query={runners}>
          {(list) =>
            list.length === 0 ? (
              <p className="centered-text">
                No runner yet. A runner takes the station jobs of this organization, on a device or in GitHub Actions.
              </p>
            ) : (
              <Readable>
                <div className="stack">
                  {list.map((r) => (
                    <div key={r.id} className="card list-row" data-testid={`runner.${r.id}`}>
                      {r.kind === 'github' ? <Cloud size={22} aria-hidden /> : <Monitor size={22} aria-hidden />}
                      <span className="row-card-text">
                        <span>{r.name}</span>
                        <span className="small muted">
                          {[
                            humanize(r.kind),
                            r.labels.length > 0 ? r.labels.join(', ') : null,
                            r.paused ? 'paused' : 'active',
                            r.online ? 'online' : 'offline',
                            r.lastSeenAt == null ? 'never seen' : `seen ${formatTime(r.lastSeenAt)}`,
                          ]
                            .filter(Boolean)
                            .join(' · ')}
                        </span>
                        {r.health && <RunnerHealthLines id={r.id} health={r.health} />}
                      </span>
                      <label className="switch" title={r.paused ? 'Resume' : 'Pause'}>
                        <input
                          type="checkbox"
                          role="switch"
                          checked={!r.paused}
                          disabled={toggling.has(r.id)}
                          onChange={(e) => void setPaused(r, !e.target.checked)}
                          aria-label={`${r.name} active`}
                          data-testid={`runner.switch.${r.id}`}
                        />
                        <span className="switch-track" />
                      </label>
                      <Menu
                        icon={EllipsisVertical}
                        label="Runner actions"
                        testId={`runner.menu.${r.id}`}
                        entries={[
                          { label: 'New token', onSelect: () => void rotate(r), testId: 'runner.rotate' },
                          { label: 'Remove', onSelect: () => void remove(r), testId: 'runner.remove' },
                        ]}
                      />
                    </div>
                  ))}
                </div>
              </Readable>
            )
          }
        </QueryView>
      {!embedded && (
        <button className="fab" onClick={() => void create()} data-testid="runners.new">
          <Plus size={20} aria-hidden /> New runner
        </button>
      )}
    </ScreenFrame>
  );
}

/** Why the runner cannot work, since when, and what fixes it. */
function RunnerHealthLines({ id, health: h }: { id: string; health: RunnerHealth }) {
  return (
    <>
      <span className="small error-text" data-testid={`runner.health.${id}`}>
        {[
          `Cannot work: ${causeLabel(h.cause)}`,
          h.since ? `since ${formatAge(h.since)}` : null,
          h.nextCheckAt ? `checks again at ${formatTime(h.nextCheckAt)}` : null,
        ]
          .filter(Boolean)
          .join(' · ')}
      </span>
      {h.detail && <span className="small muted">{capitalized(h.detail)}</span>}
      {h.fix && (
        <span className="small" data-testid={`runner.fix.${id}`}>
          <FixText text={h.fix} />
        </span>
      )}
    </>
  );
}

interface NewRunner {
  name: string;
  kind: string;
  labels: string[];
}

function NewRunnerDialog({ close }: { close: (value?: NewRunner) => void }) {
  const [name, setName] = useState('');
  const [kind, setKind] = useState('device');
  const [labels, setLabels] = useState('');
  const [error, setError] = useState<string | null>(null);
  const submit = () => {
    if (!name.trim()) {
      setError('A name is required.');
      return;
    }
    close({
      name: name.trim(),
      kind,
      labels: labels
        .split(',')
        .map((l) => l.trim())
        .filter(Boolean),
    });
  };
  return (
    <DialogShell
      title="New runner"
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="runner.create">
            Create
          </button>
        </>
      }
    >
      <Field label="Name" value={name} onChange={setName} error={error} autoFocus testId="runner.name" />
      <SelectField
        label="Kind"
        value={kind}
        onChange={setKind}
        testId="runner.kind"
        options={[
          { value: 'device', label: 'Device' },
          { value: 'github', label: 'GitHub Actions' },
        ]}
      />
      <Field
        label="Labels"
        value={labels}
        onChange={setLabels}
        hint="build, stage-access"
        helper="Separated by commas"
        testId="runner.labels"
      />
    </DialogShell>
  );
}

/** A runner's token, new or replaced, shown this once, with a copy button. */
function RunnerTokenDialog({ created, rotated, close }: { created: RunnerCreated; rotated: boolean; close: () => void }) {
  return (
    <DialogShell
      title={rotated ? `New token for "${created.runner.name}"` : `Runner "${created.runner.name}" created`}
      width={480}
      onSubmit={close}
      actions={
        <button type="submit" className="btn filled" data-testid="runner.done">
          Done
        </button>
      }
    >
      <p>
        {rotated
          ? 'Copy it now: it is shown this once. The old token no longer works; start the runner again with this one.'
          : 'Copy its token now: it is shown this once. The runner sends it to lease jobs.'}
      </p>
      <Secret label="Token" value={created.token} />
    </DialogShell>
  );
}
