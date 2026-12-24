// Routines, staff only: scheduled agent runs that check outside systems (logs,
// traces, errors) through the org's connections, and propose what they find.
//
// - `#/routines`: every routine as a card (whole card opens it) with its schedule, next run and
//   recent history, and the findings that wait, filtered by severity and routine.
// - `#/routines/:name`: Overview (figures, what waits, the latest runs), Runs (every run, a whole
//   row opens it) and Settings (the routine as a form); `#/routines/new` is the form.
// - `#/routine-runs/:id`: a run's figures, its findings first, then its report.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ChevronRight,
  CircleAlert,
  CircleCheck,
  CircleDashed,
  CirclePause,
  CirclePlay,
  CircleSlash,
  FilePlus,
  Inbox,
  LoaderCircle,
  MessageSquarePlus,
  Play,
  Plug,
  Plus,
  RefreshCw,
  Repeat,
  Save,
  Trash,
  X,
  type LucideIcon,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { Link, useNavigate, useParams, useSearchParams } from 'react-router-dom';
import {
  findingSeverities,
  type Json,
  type Routine,
  type RoutineBody,
  type RoutineDetail,
  type RoutineFinding,
  type RoutineRunSummary,
} from '../../api/models';
import { formatDuration, formatShortAge, formatTime, formatUntil, formatUsd } from '../../shared/lib/format';
import { AccountMenu } from '../account/account';
import { BackButton } from '../../shared/ui/back';
import {
  EmptyState,
  IconButton,
  MarkdownText,
  PageTitle,
  QueryView,
  Readable,
  Stat,
  TabPanel,
  Tabs,
  Tag,
  TopBar,
  type Tone,
} from '../../shared/ui/common';
import { ToolPicker, useConnections } from '../connections/connections';
import { ConfirmDialog, Field, FormDialog, SelectField } from '../../shared/ui/dialogs';
import { ChoiceChips, FormGrid, FormSection, JsonFileBar, NumberField, StringList, Toggle, UsdField } from '../../shared/ui/forms';
import { useBusy, useDialog, useProjects, useSession, useToast } from '../../shared/providers';

export const routinesKey = (orgKey: string) => ['routines', orgKey];
export const findingsKey = (orgKey: string, status: string | null = 'proposed') => ['routine-findings', orgKey, status];

/** The org's findings that wait for staff, for the nav badge; nothing for anyone else. */
export function useProposedFindings(orgKey: string) {
  const session = useSession();
  return useQuery({
    queryKey: findingsKey(orgKey),
    queryFn: () => session.request((api) => api.listRoutineFindings(orgKey, 'proposed')),
    enabled: session.isStaff && session.isSignedIn,
  });
}

/** Reads the routines, their findings and the runs again after a change. */
function useRefreshRoutines() {
  const queries = useQueryClient();
  return (orgKey: string) => {
    void queries.invalidateQueries({ queryKey: routinesKey(orgKey) });
    void queries.invalidateQueries({ queryKey: ['routine', orgKey] });
    void queries.invalidateQueries({ queryKey: ['routine-findings', orgKey] });
    void queries.invalidateQueries({ queryKey: ['routine-run'] });
  };
}

// ---- How a run and a finding look -------------------------------------------------------

const runLook: Record<string, { icon: LucideIcon; tone: Tone; label: string }> = {
  done: { icon: CircleCheck, tone: 'primary', label: 'Done' },
  failed: { icon: CircleAlert, tone: 'error', label: 'Failed' },
  expired: { icon: CircleAlert, tone: 'error', label: 'No runner' },
  skipped: { icon: CircleSlash, tone: 'muted', label: 'Skipped' },
  running: { icon: LoaderCircle, tone: 'tertiary', label: 'Running' },
  queued: { icon: CircleDashed, tone: 'muted', label: 'Waiting' },
};
const lookOf = (status: string) => runLook[status] ?? { icon: CircleDashed, tone: 'muted' as Tone, label: status };

export function RunStatus({ status }: { status: string }) {
  const look = lookOf(status);
  return (
    <Tag tone={look.tone} icon={look.icon} testId="run.status">
      {look.label}
    </Tag>
  );
}

const severityTone = (severity: string): Tone =>
  severity === 'critical' || severity === 'high' ? 'error' : severity === 'medium' ? 'tertiary' : severity === 'low' ? 'secondary' : 'muted';

const statusLabels: Record<string, string> = {
  proposed: 'Waits for you',
  filed: 'Filed',
  attached: 'Added to an item',
  dismissed: 'Dismissed',
  repeat: 'Seen again',
};

/** How long a run took, from its runner taking it to its end; none until both. */
const took = (r: { startedAt: Date | null; finishedAt: Date | null }) =>
  r.startedAt && r.finishedAt ? formatDuration((r.finishedAt.getTime() - r.startedAt.getTime()) / 1000) : null;

/** A routine's recent runs as marks, oldest first, one colour per outcome. */
function History({ runs }: { runs: { id: string; status: string; createdAt: Date }[] }) {
  if (runs.length === 0) return <span className="small muted">No runs yet</span>;
  return (
    <span className="history" aria-label="Recent runs">
      {[...runs].reverse().map((r) => (
        <span key={r.id} className={`history-mark ${r.status}`} title={`${lookOf(r.status).label} · ${formatTime(r.createdAt)}`} />
      ))}
    </span>
  );
}

// ---- The list --------------------------------------------------------------------------

export function RoutinesScreen() {
  const session = useSession();
  const navigate = useNavigate();
  const org = session.org!;
  const routines = useQuery({
    queryKey: routinesKey(org.key),
    queryFn: () => session.request((api) => api.listRoutines(org.key)),
  });
  const waiting = useProposedFindings(org.key);
  return (
    <div className="page">
      <TopBar
        title={<PageTitle title="Routines" />}
        actions={
          <>
            <IconButton
              icon={RefreshCw}
              label="Refresh"
              onClick={() => {
                void routines.refetch();
                void waiting.refetch();
              }}
            />
            <AccountMenu />
          </>
        }
      />
      <div className="page-body">
        <Readable width={1080}>
          <div className="page-intro">
            <p className="muted">
              A routine looks at your systems on a schedule (logs, traces, errors) through the org’s connections, and
              proposes what it finds. Nothing becomes an item until you file it.
            </p>
            <div className="wrap">
              <Link to="/settings/connections" className="btn text">
                <Plug size={16} aria-hidden /> Connections
              </Link>
              <button className="btn filled" onClick={() => navigate('/routines/new')} data-testid="routines.new">
                <Plus size={18} aria-hidden /> New routine
              </button>
            </div>
          </div>
          <QueryView query={routines}>
            {(list) => (
              <div className="stack">
                {list.length > 0 && <Figures routines={list} waiting={waiting.data?.length ?? 0} />}
                {list.length === 0 ? (
                  <EmptyState
                    testId="routines.empty"
                    icon={Repeat}
                    title="No routines yet"
                    text="Add a connection (a Grafana, a Sentry), then a routine that reads it every morning and tells you what is wrong."
                  />
                ) : (
                  <div className="tile-grid" data-testid="routines.list">
                    {list.map((r) => (
                      <RoutineCard key={r.name} r={r} />
                    ))}
                  </div>
                )}
                {(waiting.data?.length ?? 0) > 0 && (
                  <WaitingFindings findings={waiting.data!} orgKey={org.key} routines={list} />
                )}
              </div>
            )}
          </QueryView>
        </Readable>
      </div>
    </div>
  );
}

function Figures({ routines, waiting }: { routines: Routine[]; waiting: number }) {
  const on = routines.filter((r) => r.enabled).length;
  const failing = routines.filter((r) => r.lastRun && ['failed', 'expired'].includes(r.lastRun.status)).length;
  const next = routines
    .map((r) => (r.enabled ? r.nextRunAt : null))
    .filter((t): t is Date => t != null)
    .sort((a, b) => a.getTime() - b.getTime())[0];
  return (
    <div className="stats" data-testid="routines.figures">
      <Stat label="On" value={`${on} of ${routines.length}`} />
      <Stat label="Next run" value={next ? formatUntil(next) : 'None'} />
      <Stat label="Last run failed" value={failing} />
      <Stat label="Findings that wait" value={waiting} testId="routines.waiting-count" />
    </div>
  );
}

function RoutineCard({ r }: { r: Routine }) {
  const last = r.lastRun;
  return (
    <Link to={`/routines/${encodeURIComponent(r.name)}`} className="tile routine-tile" data-testid={`routine.${r.name}`}>
      <div className="tile-head">
        <span className="tile-icon">
          <Repeat size={20} aria-hidden />
        </span>
        <span className="tile-title">
          <strong>{r.title}</strong>
          <span className="small muted">{r.scheduleText || r.schedule}</span>
        </span>
        {r.enabled ? <Tag tone="primary">On</Tag> : <Tag icon={CirclePause}>Paused</Tag>}
      </div>
      <div className="routine-tile-body">
        <span className="small">
          {r.enabled && r.nextRunAt ? (
            <>
              Next run <strong>{formatUntil(r.nextRunAt)}</strong>
            </>
          ) : (
            'Runs only when you run it'
          )}
        </span>
        <History runs={r.recent} />
      </div>
      {last ? (
        <p className="small routine-tile-last">
          <RunStatus status={last.status} /> <span className="muted">{formatShortAge(last.createdAt)}</span>{' '}
          {last.summary ?? last.cause ?? ''}
        </p>
      ) : (
        <p className="small muted">Never run.</p>
      )}
      <div className="tile-foot small">
        {r.proposed > 0 ? (
          <Tag tone="error" filled testId={`routine.${r.name}.proposed`}>
            {r.proposed} waiting
          </Tag>
        ) : (
          <span className="muted">Nothing waits</span>
        )}
        <span className="muted">{r.project}</span>
        <ChevronRight size={16} aria-hidden className="tile-chevron" />
      </div>
    </Link>
  );
}

/** The findings that wait, filtered by how bad and by routine. */
function WaitingFindings({ findings, orgKey, routines }: { findings: RoutineFinding[]; orgKey: string; routines: Routine[] }) {
  const [severity, setSeverity] = useState<string>('all');
  const [routine, setRoutine] = useState<string>('');
  const shown = findings.filter((f) => (severity === 'all' || f.severity === severity) && (!routine || f.routine === routine));
  return (
    <section className="inbox" data-testid="routines.waiting">
      <div className="inbox-head">
        <h3>
          <Inbox size={18} aria-hidden /> Findings that wait for you <span className="panel-count">{findings.length}</span>
        </h3>
        <div className="wrap">
          <ChoiceChips
            options={[{ value: 'all', label: 'All' }, ...findingSeverities.map((s) => ({ value: s, label: s }))]}
            value={severity}
            onChange={setSeverity}
            testId="inbox.severity"
          />
          {routines.length > 1 && (
            <SelectField
              label="Routine"
              value={routine}
              onChange={setRoutine}
              options={[{ value: '', label: 'Every routine' }, ...routines.map((r) => ({ value: r.name, label: r.title }))]}
              testId="inbox.routine"
            />
          )}
        </div>
      </div>
      <div className="stack">
        {shown.length === 0 ? (
          <p className="muted small">None of these.</p>
        ) : (
          shown.map((f) => <FindingCard key={f.id} finding={f} orgKey={orgKey} showRun />)
        )}
      </div>
    </section>
  );
}

// ---- One routine -----------------------------------------------------------------------

export function RoutineScreen() {
  const session = useSession();
  const org = session.org!;
  const { name = 'new' } = useParams();
  const creating = name === 'new';
  const detail = useQuery({
    queryKey: ['routine', org.key, name],
    queryFn: () => session.request((api) => api.getRoutine(org.key, name)),
    enabled: !creating,
  });
  return (
    <div className="page">
      <TopBar
        leading={<BackButton fallback="/routines" />}
        title={<PageTitle title={creating ? 'New routine' : (detail.data?.routine.title ?? name)} />}
        actions={
          <>
            {!creating && <IconButton icon={RefreshCw} label="Refresh" onClick={() => void detail.refetch()} />}
            <AccountMenu />
          </>
        }
      />
      <div className="page-body">
        <Readable width={1000}>
          {creating ? (
            <RoutineForm orgKey={org.key} routine={null} />
          ) : (
            <QueryView query={detail}>{(d) => <RoutinePage orgKey={org.key} detail={d} />}</QueryView>
          )}
        </Readable>
      </div>
    </div>
  );
}

function RoutinePage({ orgKey, detail }: { orgKey: string; detail: RoutineDetail }) {
  const session = useSession();
  const navigate = useNavigate();
  const dialog = useDialog();
  const toast = useToast();
  const refresh = useRefreshRoutines();
  const { busy, run } = useBusy();
  const [params, setParams] = useSearchParams();
  const r = detail.routine;
  const tab = ['overview', 'runs', 'settings'].includes(params.get('tab') ?? '') ? params.get('tab')! : 'overview';
  const setTab = (t: string) => {
    const next = new URLSearchParams(params);
    if (t === 'overview') next.delete('tab');
    else next.set('tab', t);
    setParams(next, { replace: true });
  };
  const waiting = useProposedFindings(orgKey);
  const mine = (waiting.data ?? []).filter((f) => f.routine === r.name);

  const runNow = () =>
    run(async () => {
      const started = await session.request((api) => api.runRoutine(orgKey, r.name));
      refresh(orgKey);
      toast('Queued for a runner that runs routines.');
      navigate(`/routine-runs/${encodeURIComponent(started.id)}`);
    });
  const toggle = () =>
    run(async () => {
      await session.request((api) => api.putRoutine(orgKey, r.name, { ...r.body, enabled: !r.enabled }));
      refresh(orgKey);
      toast(r.enabled ? 'Paused: it runs only when you run it.' : 'On again.');
    });
  const remove = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title={`Delete ${r.title}?`}
        body="Its runs and findings go with it; the items filed from them stay."
        action="Delete"
        close={close}
        testId="routine.delete.confirm"
      />
    ));
    if (!ok) return;
    await run(async () => {
      await session.request((api) => api.deleteRoutine(orgKey, r.name));
      refresh(orgKey);
      navigate('/routines', { replace: true });
    });
  };

  return (
    <div className="stack">
      <div className="routine-head">
        <div className="stack tight">
          <div className="wrap" data-testid="routine.summary">
            {r.enabled ? <Tag tone="primary">On</Tag> : <Tag icon={CirclePause}>Paused</Tag>}
            <Tag>{r.scheduleText || r.schedule}</Tag>
            <Tag>{r.timezone}</Tag>
            <Tag>Project {r.project}</Tag>
          </div>
          <History runs={r.recent} />
        </div>
        <div className="wrap">
          <button className="btn filled" disabled={busy} onClick={() => void runNow()} data-testid="routine.run">
            <Play size={18} aria-hidden /> Run now
          </button>
          <button className="btn outlined" disabled={busy} onClick={() => void toggle()} data-testid="routine.toggle">
            {r.enabled ? <CirclePause size={18} aria-hidden /> : <CirclePlay size={18} aria-hidden />}
            {r.enabled ? ' Pause' : ' Resume'}
          </button>
          <IconButton icon={Trash} label="Delete" onClick={() => void remove()} testId="routine.delete" />
        </div>
      </div>
      <Tabs
        tabs={[
          { id: 'overview', label: 'Overview', count: mine.length, alert: true },
          { id: 'runs', label: 'Runs', count: detail.runs.length },
          { id: 'settings', label: 'Settings' },
        ]}
        active={tab}
        onSelect={setTab}
        label="Routine"
        idPrefix="routine"
        testId="routine.tabs"
      />
      <TabPanel id="overview" active={tab} idPrefix="routine">
        <Overview orgKey={orgKey} detail={detail} waiting={mine} onAllRuns={() => setTab('runs')} />
      </TabPanel>
      <TabPanel id="runs" active={tab} idPrefix="routine">
        <RunTable runs={detail.runs} />
      </TabPanel>
      <TabPanel id="settings" active={tab} idPrefix="routine">
        <RoutineForm key={r.updatedAt.getTime()} orgKey={orgKey} routine={r} />
      </TabPanel>
    </div>
  );
}

function Overview({
  orgKey,
  detail,
  waiting,
  onAllRuns,
}: {
  orgKey: string;
  detail: RoutineDetail;
  waiting: RoutineFinding[];
  onAllRuns: () => void;
}) {
  const r = detail.routine;
  const ended = detail.runs.filter((x) => ['done', 'failed', 'expired'].includes(x.status));
  const done = ended.filter((x) => x.status === 'done').length;
  const spent = detail.runs.reduce((sum, x) => sum + x.costUsdMicros, 0);
  return (
    <div className="stack">
      <div className="stats" data-testid="routine.figures">
        <Stat label="Next run" value={r.enabled && r.nextRunAt ? formatUntil(r.nextRunAt) : 'By hand'} />
        <Stat label="Last run" value={r.lastRun ? <RunStatus status={r.lastRun.status} /> : 'Never'} />
        <Stat label="Succeeded" value={ended.length ? `${done} of ${ended.length}` : '—'} used={ended.length ? done / ended.length : undefined} />
        <Stat label={`Spent (${detail.runs.length} runs)`} value={formatUsd(spent)} />
      </div>
      <section className="inbox">
        <div className="inbox-head">
          <h3>
            <Inbox size={18} aria-hidden /> Waits for you <span className="panel-count">{waiting.length}</span>
          </h3>
        </div>
        {waiting.length === 0 ? (
          <p className="muted small">Nothing waits: every finding was filed, added or dismissed.</p>
        ) : (
          <div className="stack">
            {waiting.map((f) => (
              <FindingCard key={f.id} finding={f} orgKey={orgKey} showRun />
            ))}
          </div>
        )}
      </section>
      <div className="inbox-head">
        <h3>Latest runs</h3>
        {detail.runs.length > 5 && (
          <button className="btn text" onClick={onAllRuns}>
            All runs <ChevronRight size={16} aria-hidden />
          </button>
        )}
      </div>
      <RunTable runs={detail.runs.slice(0, 5)} />
    </div>
  );
}

/** Runs as rows; the whole row opens the run. */
function RunTable({ runs }: { runs: RoutineRunSummary[] }) {
  const navigate = useNavigate();
  if (runs.length === 0) return <p className="muted small">No runs yet. Press Run now to try it.</p>;
  return (
    <div className="run-table" role="table" aria-label="Runs" data-testid="routine.runs">
      <div className="run-row head" role="row">
        <span role="columnheader">Status</span>
        <span role="columnheader">What it said</span>
        <span role="columnheader">When</span>
        <span role="columnheader">Took</span>
        <span role="columnheader">Cost</span>
        <span role="columnheader">Found</span>
      </div>
      {runs.map((x) => {
        const open = () => navigate(`/routine-runs/${encodeURIComponent(x.id)}`);
        return (
          <div
            key={x.id}
            role="row"
            tabIndex={0}
            className="run-row"
            onClick={open}
            onKeyDown={(e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault();
                open();
              }
            }}
            data-testid={`run.${x.id}`}
          >
            <span role="cell">
              <RunStatus status={x.status} />
            </span>
            <span role="cell" className="run-said">
              <Link to={`/routine-runs/${encodeURIComponent(x.id)}`} onClick={(e) => e.stopPropagation()}>
                {x.summary ?? x.cause ?? (x.status === 'queued' ? 'Waiting for a runner' : 'Running')}
              </Link>
              <span className="small muted">{x.trigger === 'manual' ? `By hand${x.startedBy ? ` (${x.startedBy})` : ''}` : 'On schedule'}</span>
            </span>
            <span role="cell" className="small" title={formatTime(x.createdAt)}>
              {formatShortAge(x.createdAt)}
            </span>
            <span role="cell" className="small">
              {took(x) ?? '—'}
            </span>
            <span role="cell" className="small">
              {x.costUsdMicros > 0 ? formatUsd(x.costUsdMicros) : '—'}
            </span>
            <span role="cell" className="small">
              {x.proposed > 0 && <Tag tone="error">{x.proposed} new</Tag>} {x.repeats > 0 && <Tag>{x.repeats} again</Tag>}
              {x.proposed === 0 && x.repeats === 0 && (x.status === 'done' ? 'Nothing' : '—')}
            </span>
          </div>
        );
      })}
    </div>
  );
}

// ---- The routine as a form -------------------------------------------------

type ScheduleKind = 'hourly' | 'every' | 'daily' | 'weekdays' | 'weekly' | 'custom';
interface Schedule {
  kind: ScheduleKind;
  minute: number;
  hour: number;
  every: number;
  day: number;
  cron: string;
}
const days = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];

/** A cron expression as the form's choices; anything else is custom. */
export function readSchedule(cron: string): Schedule {
  const base: Schedule = { kind: 'custom', minute: 0, hour: 7, every: 6, day: 1, cron };
  const f = cron.trim().split(/\s+/);
  if (f.length !== 5) return base;
  const [m, h, dom, mon, dow] = f as [string, string, string, string, string];
  const num = (s: string) => (/^\d+$/.test(s) ? Number(s) : null);
  const minute = num(m);
  if (minute == null || dom !== '*' || mon !== '*') return base;
  if (h === '*' && dow === '*') return { ...base, kind: 'hourly', minute };
  const every = h.match(/^\*\/(\d+)$/);
  if (every && dow === '*') return { ...base, kind: 'every', minute, every: Number(every[1]) };
  const hour = num(h);
  if (hour == null) return base;
  if (dow === '*') return { ...base, kind: 'daily', minute, hour };
  if (dow === '1-5') return { ...base, kind: 'weekdays', minute, hour };
  if (num(dow) != null) return { ...base, kind: 'weekly', minute, hour, day: Number(dow) };
  return base;
}

export function writeSchedule(s: Schedule): string {
  switch (s.kind) {
    case 'hourly':
      return `${s.minute} * * * *`;
    case 'every':
      return `${s.minute} */${s.every} * * *`;
    case 'daily':
      return `${s.minute} ${s.hour} * * *`;
    case 'weekdays':
      return `${s.minute} ${s.hour} * * 1-5`;
    case 'weekly':
      return `${s.minute} ${s.hour} * * ${s.day}`;
    case 'custom':
      return s.cron;
  }
}

const two = (n: number) => String(n).padStart(2, '0');

export function timeZones(): string[] {
  try {
    return (Intl as unknown as { supportedValuesOf?: (k: string) => string[] }).supportedValuesOf?.('timeZone') ?? ['UTC'];
  } catch {
    return ['UTC'];
  }
}

const models = ['claude-haiku-5-5', 'claude-sonnet-5-5', 'claude-opus-5-5'];
const efforts = ['low', 'medium', 'high', 'xhigh', 'max'] as const;

/** What a new routine starts as. */
const fresh = (project: string): RoutineBody => ({
  title: '',
  project,
  instructions: '',
  schedule: '0 7 * * 1-5',
  timezone: Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC',
  enabled: true,
  model: 'claude-sonnet-5-5',
  effort: 'medium',
  max_usd_micros: 1_000_000,
  max_turns: 40,
  timeout_seconds: 1800,
  queue_seconds: 3600,
  runner_labels: [],
  connections: [],
  findings: { item_kind: 'bug', labels: ['routine'] },
});

interface RoutineConnection {
  connection: string;
  tools?: string[];
}

function RoutineForm({ orgKey, routine }: { orgKey: string; routine: Routine | null }) {
  const session = useSession();
  const navigate = useNavigate();
  const toast = useToast();
  const refresh = useRefreshRoutines();
  const { busy, run } = useBusy();
  const projects = useProjects(orgKey);
  const connections = useConnections(orgKey);
  const [name, setName] = useState(routine?.name ?? '');
  const [body, setBody] = useState<RoutineBody>(() => routine?.body ?? fresh(projects.data?.[0]?.slug ?? 'main'));
  const [version, setVersion] = useState(0);
  const [problem, setProblem] = useState<string | null>(null);
  const set = (patch: RoutineBody) => setBody((b) => ({ ...b, ...patch }));
  const str = (k: string, d = '') => (typeof body[k] === 'string' ? (body[k] as string) : d);
  const num = (k: string) => (typeof body[k] === 'number' ? (body[k] as number) : null);
  const schedule = readSchedule(str('schedule', '0 7 * * 1-5'));
  const setSchedule = (patch: Partial<Schedule>) => set({ schedule: writeSchedule({ ...schedule, ...patch }) });
  const chosen = (Array.isArray(body['connections']) ? body['connections'] : []) as RoutineConnection[];
  const findings = (body['findings'] ?? {}) as { item_kind?: string; labels?: string[] };
  const zones = useMemo(() => timeZones(), []);
  const changed = routine == null || JSON.stringify(body) !== JSON.stringify(routine.body);

  const save = () => {
    const target = routine?.name ?? name.trim();
    if (!/^[a-z0-9][a-z0-9-]{0,47}$/.test(target)) {
      setProblem('A name is lower-case letters, digits and -, such as prod-errors.');
      return;
    }
    setProblem(null);
    // A 422 lists every problem of the routine in the dialog useBusy opens.
    void run(async () => {
      await session.request((api) => api.putRoutine(orgKey, target, body));
      refresh(orgKey);
      toast('Saved.');
      if (!routine) navigate(`/routines/${encodeURIComponent(target)}`, { replace: true });
    });
  };

  const setChosen = (next: RoutineConnection[]) => set({ connections: next });
  const timeValue = `${two(schedule.hour)}:${two(schedule.minute)}`;
  const onTime = (v: string) => {
    const [h, m] = v.split(':').map(Number);
    if (Number.isFinite(h) && Number.isFinite(m)) setSchedule({ hour: h!, minute: m! });
  };

  return (
    <div className="stack" key={version}>
      <FormSection title="What it checks" description="The agent reads these instructions at every run.">
        <FormGrid>
          <Field label="Title" value={str('title')} onChange={(v) => set({ title: v })} hint="Production errors" testId="routine.title" />
          {routine ? (
            <Field label="Name" value={routine.name} onChange={() => {}} helper="It cannot change." mono />
          ) : (
            <Field
              label="Name"
              value={name}
              onChange={(v) => setName(v.toLowerCase())}
              hint="prod-errors"
              helper="Lower-case letters, digits and -."
              testId="routine.name"
            />
          )}
        </FormGrid>
        <Field
          label="Instructions"
          value={str('instructions')}
          onChange={(v) => set({ instructions: v })}
          multiline
          rows={6}
          hint="Read the last day of error logs and traces of the api service. Report each distinct problem: what fails, how often, since when, and where to look."
          testId="routine.instructions"
        />
        <SelectField
          label="Project its findings are filed in"
          value={str('project')}
          onChange={(v) => set({ project: v })}
          options={(projects.data ?? []).map((p) => ({ value: p.slug, label: p.name }))}
          testId="routine.project"
        />
      </FormSection>

      <FormSection title="When it runs" description={routine?.scheduleText ? `Now: ${routine.scheduleText}` : undefined}>
        <ChoiceChips<ScheduleKind>
          options={[
            { value: 'hourly', label: 'Every hour' },
            { value: 'every', label: 'Every few hours' },
            { value: 'daily', label: 'Every day' },
            { value: 'weekdays', label: 'Weekdays' },
            { value: 'weekly', label: 'Once a week' },
            { value: 'custom', label: 'Cron' },
          ]}
          value={schedule.kind}
          onChange={(kind) => setSchedule({ kind, cron: str('schedule') })}
          testId="routine.schedule"
        />
        <FormGrid columns={3}>
          {schedule.kind === 'hourly' && (
            <NumberField label="At minute" value={schedule.minute} min={0} max={59} onChange={(v) => setSchedule({ minute: v ?? 0 })} testId="routine.minute" />
          )}
          {schedule.kind === 'every' && (
            <>
              <SelectField
                label="Every"
                value={String(schedule.every)}
                onChange={(v) => setSchedule({ every: Number(v) })}
                options={[2, 3, 4, 6, 8, 12].map((n) => ({ value: String(n), label: `${n} hours` }))}
                testId="routine.every"
              />
              <NumberField label="At minute" value={schedule.minute} min={0} max={59} onChange={(v) => setSchedule({ minute: v ?? 0 })} />
            </>
          )}
          {schedule.kind === 'weekly' && (
            <SelectField
              label="On"
              value={String(schedule.day)}
              onChange={(v) => setSchedule({ day: Number(v) })}
              options={days.map((d, i) => ({ value: String(i), label: d }))}
              testId="routine.day"
            />
          )}
          {['daily', 'weekdays', 'weekly'].includes(schedule.kind) && (
            <Field label="At" type="time" value={timeValue} onChange={onTime} testId="routine.time" />
          )}
          {schedule.kind === 'custom' && (
            <Field
              label="Cron (minute hour day month weekday)"
              value={str('schedule')}
              onChange={(v) => set({ schedule: v })}
              mono
              helper="Two runs at least 15 minutes apart."
              testId="routine.cron"
            />
          )}
          <SelectField
            label="Time zone"
            value={str('timezone', 'UTC')}
            onChange={(v) => set({ timezone: v })}
            options={(zones.includes(str('timezone', 'UTC')) ? zones : [str('timezone', 'UTC'), ...zones]).map((z) => ({ value: z, label: z }))}
            testId="routine.timezone"
          />
        </FormGrid>
        <Toggle
          label="On schedule"
          checked={body['enabled'] !== false}
          onChange={(v) => set({ enabled: v })}
          helper="Off, it runs only when you press Run now."
          testId="routine.enabled"
        />
      </FormSection>

      <FormSection
        title="What it may use"
        description="The connections its agent reaches, each with every tool or only some. It has no shell and no files."
        actions={
          <Link to="/settings/connections" className="btn text">
            <Plug size={16} aria-hidden /> Manage connections
          </Link>
        }
        testId="routine.connections"
      >
        {connections.data && connections.data.length === 0 && (
          <p className="small muted">
            The org has no connections yet. <Link to="/connections/new?template=grafana">Add one</Link> (a Grafana, a Sentry), then
            pick it here.
          </p>
        )}
        <div className="grant-list">
          {(connections.data ?? []).map((c) => {
            const pick = chosen.find((x) => x.connection === c.name);
            return (
              <div key={c.name} className="grant-row" data-testid={`routine.connection.${c.name}`}>
                <Toggle
                  label={c.title}
                  helper={`${c.name} · ${c.kind === 'stdio' ? 'command' : 'HTTP'}${c.description ? ` · ${c.description}` : ''}`}
                  checked={pick != null}
                  onChange={(on) =>
                    setChosen(on ? [...chosen, { connection: c.name, tools: [] }] : chosen.filter((x) => x.connection !== c.name))
                  }
                  testId={`routine.connection.${c.name}.on`}
                />
                {pick && (
                  <ToolPicker
                    catalog={c.tools}
                    tools={pick.tools ?? []}
                    onChange={(tools) => setChosen(chosen.map((x) => (x.connection === c.name ? { ...x, tools } : x)))}
                    testId={`routine.connection.${c.name}.tools`}
                  />
                )}
              </div>
            );
          })}
          {chosen
            .filter((x) => !(connections.data ?? []).some((c) => c.name === x.connection))
            .map((x) => (
              <div key={x.connection} className="grant-row">
                <span className="error-text">
                  {x.connection} is none of the org’s connections.{' '}
                  <button type="button" className="btn text" onClick={() => setChosen(chosen.filter((y) => y !== x))}>
                    <X size={14} aria-hidden /> Drop it
                  </button>
                </span>
              </div>
            ))}
        </div>
      </FormSection>

      <FormSection title="How it thinks, and what it may spend">
        <FormGrid columns={3}>
          <SelectField
            label="Model"
            value={str('model', 'claude-sonnet-5-5')}
            onChange={(v) => set({ model: v })}
            options={(models.includes(str('model')) || !str('model') ? models : [str('model'), ...models]).map((m) => ({ value: m, label: m }))}
            testId="routine.model"
          />
          <UsdField
            label="Most a run may cost"
            micros={num('max_usd_micros')}
            onChange={(v) => set({ max_usd_micros: v ?? 0 })}
            helper="A run stops when it reaches it."
            testId="routine.budget"
          />
          <NumberField
            label="Most steps a run takes"
            value={num('max_turns')}
            min={1}
            max={200}
            onChange={(v) => set({ max_turns: v ?? 40 })}
            testId="routine.turns"
          />
        </FormGrid>
        <ChoiceChips
          label="Effort"
          options={efforts.map((e) => ({ value: e, label: e }))}
          value={str('effort', 'medium') as (typeof efforts)[number]}
          onChange={(v) => set({ effort: v })}
          testId="routine.effort"
        />
      </FormSection>

      <FormSection title="What it files" description="When you file one of its findings, the item starts like this.">
        <ChoiceChips
          label="Kind"
          options={[
            { value: 'bug', label: 'Bug' },
            { value: 'task', label: 'Task' },
            { value: 'feature', label: 'Feature' },
          ]}
          value={(findings.item_kind ?? 'bug') as 'bug' | 'task' | 'feature'}
          onChange={(v) => set({ findings: { ...findings, item_kind: v } })}
          testId="routine.kind"
        />
        <StringList
          key={`l-${version}`}
          label="Labels"
          values={findings.labels ?? []}
          onChange={(labels) => set({ findings: { ...findings, labels } })}
          placeholder="routine"
          testId="routine.labels"
        />
      </FormSection>

      <FormSection title="Runners">
        <FormGrid columns={3}>
          <NumberField
            label="A run may take (minutes)"
            value={num('timeout_seconds') == null ? null : Math.round(num('timeout_seconds')! / 60)}
            min={1}
            max={120}
            onChange={(v) => set({ timeout_seconds: (v ?? 30) * 60 })}
            testId="routine.timeout"
          />
          <NumberField
            label="Waits for a runner (minutes)"
            value={num('queue_seconds') == null ? null : Math.round(num('queue_seconds')! / 60)}
            min={1}
            max={1440}
            onChange={(v) => set({ queue_seconds: (v ?? 60) * 60 })}
            testId="routine.queue"
          />
        </FormGrid>
        <StringList
          key={`r-${version}`}
          label="Runner labels"
          values={Array.isArray(body['runner_labels']) ? (body['runner_labels'] as string[]) : []}
          onChange={(v) => set({ runner_labels: v })}
          placeholder="Only runners with these labels"
          helper="Empty: any runner started with --tasks --routines."
          testId="routine.runner-labels"
        />
      </FormSection>

      {problem && (
        <p className="error-text" role="alert">
          {problem}
        </p>
      )}
      <div className="form-actions">
        <button className="btn filled" disabled={busy || !changed} onClick={save} data-testid="routine.save">
          <Save size={18} aria-hidden /> {routine ? 'Save' : 'Create routine'}
        </button>
        <JsonFileBar
          value={body as Json}
          fileName={`${routine?.name ?? (name || 'routine')}.routine.json`}
          onLoad={(json) => {
            setBody({ ...(routine?.body ?? {}), ...json });
            setVersion((v) => v + 1);
            setProblem(null);
            toast('Loaded into the form: check it, then save.');
          }}
          onError={setProblem}
          testId="routine.json"
        />
      </div>
    </div>
  );
}

// ---- A run -----------------------------------------------------------------------------

export function RoutineRunScreen() {
  const session = useSession();
  const org = session.org!;
  const { id = '' } = useParams();
  const run = useQuery({
    queryKey: ['routine-run', id],
    queryFn: () => session.request((api) => api.getRoutineRun(id)),
    // A run that has not ended is read again until it has.
    refetchInterval: (q) => (q.state.data && ['queued', 'running'].includes(q.state.data.status) ? 5_000 : false),
  });
  return (
    <div className="page">
      <TopBar
        leading={<BackButton fallback="/routines" />}
        title={<PageTitle title={run.data ? run.data.routineTitle : 'Run'} />}
        actions={
          <>
            <IconButton icon={RefreshCw} label="Refresh" onClick={() => void run.refetch()} />
            <AccountMenu />
          </>
        }
      />
      <div className="page-body">
        <Readable width={1000}>
          <QueryView query={run}>
            {(r) => {
              const proposed = r.findings.filter((f) => f.status === 'proposed').length;
              return (
                <div className="stack">
                  <div className="crumbs small">
                    <Link to="/routines">Routines</Link> <ChevronRight size={14} aria-hidden />{' '}
                    <Link to={`/routines/${encodeURIComponent(r.routine)}`}>{r.routineTitle}</Link> <ChevronRight size={14} aria-hidden />{' '}
                    <span>Run of {formatTime(r.createdAt)}</span>
                  </div>
                  <div className="stats" data-testid="run.summary">
                    <Stat label="Status" value={<RunStatus status={r.status} />} />
                    <Stat label="Started" value={r.trigger === 'manual' ? `By hand${r.startedBy ? ` (${r.startedBy})` : ''}` : 'On schedule'} />
                    <Stat label="Took" value={took(r) ?? '—'} />
                    <Stat label="Cost" value={r.costUsdMicros > 0 ? formatUsd(r.costUsdMicros) : '—'} />
                    <Stat label="Found" value={`${r.findings.length}${proposed ? ` (${proposed} wait)` : ''}`} />
                  </div>
                  {r.status === 'queued' && (
                    <p className="callout" data-testid="run.waiting">
                      <CircleDashed size={18} aria-hidden /> Waiting for a runner started with --tasks --routines.
                    </p>
                  )}
                  {r.status === 'running' && (
                    <p className="callout" data-testid="run.waiting">
                      <LoaderCircle size={18} aria-hidden /> A runner is checking now; this page updates when it reports.
                    </p>
                  )}
                  {r.cause && (
                    <p className="error-text" data-testid="run.cause">
                      {r.cause}
                    </p>
                  )}
                  {r.summary && (
                    <p className="run-summary" data-testid="run.summary-text">
                      {r.summary}
                    </p>
                  )}
                  {r.status !== 'queued' && r.status !== 'running' && r.status !== 'skipped' && (
                    <section className="inbox" data-testid="run.findings">
                      <div className="inbox-head">
                        <h3>
                          Findings <span className="panel-count">{r.findings.length}</span>
                        </h3>
                      </div>
                      {r.findings.length === 0 ? (
                        <p className="muted small">Nothing wrong was found.</p>
                      ) : (
                        <div className="stack">
                          {r.findings.map((f) => (
                            <FindingCard key={f.id} finding={f} orgKey={org.key} />
                          ))}
                        </div>
                      )}
                    </section>
                  )}
                  {r.report && (
                    <details className="report" open data-testid="run.report">
                      <summary>What it checked and saw</summary>
                      <MarkdownText text={r.report} orgKey={org.key} />
                    </details>
                  )}
                </div>
              );
            }}
          </QueryView>
        </Readable>
      </div>
    </div>
  );
}

/** A finding: how bad, what, the items like it, and, while it waits, File, Add to and Dismiss. */
export function FindingCard({ finding: f, orgKey, showRun = false }: { finding: RoutineFinding; orgKey: string; showRun?: boolean }) {
  const session = useSession();
  const dialog = useDialog();
  const toast = useToast();
  const refresh = useRefreshRoutines();
  const { busy, run } = useBusy();
  const [open, setOpen] = useState(f.body.length < 600);
  const decide = (call: () => Promise<RoutineFinding>, said: (f: RoutineFinding) => string) =>
    run(async () => {
      const done = await call();
      refresh(orgKey);
      toast(said(done));
    });
  const file = () =>
    decide(
      () => session.request((api) => api.fileFinding(f.id)),
      (done) => `Filed ${done.item?.key ?? 'it'}.`,
    );
  const attach = async () => {
    const values = await dialog<Record<string, string>>((close) => (
      <FormDialog
        title="Add to an item"
        submitLabel="Add"
        fields={[{ name: 'item', label: 'Item key', required: true, initial: f.matches[0]?.key ?? '' }]}
        close={close}
      />
    ));
    const key = values?.['item']?.toUpperCase();
    if (!key) return;
    await decide(
      () => session.request((api) => api.attachFinding(f.id, key)),
      () => `Added to ${key}'s conversation.`,
    );
  };
  const dismiss = () =>
    decide(
      () => session.request((api) => api.dismissFinding(f.id)),
      () => 'Dismissed.',
    );
  return (
    <article className={`finding sev-${f.severity}${f.status === 'proposed' ? ' waiting' : ''}`} data-testid={`finding.${f.id}`}>
      <div className="finding-head">
        <Tag tone={severityTone(f.severity)} filled={f.severity === 'critical'}>
          {f.severity}
        </Tag>
        <h4>{f.title}</h4>
        <Tag tone={f.status === 'proposed' ? 'error' : 'muted'}>{statusLabels[f.status] ?? f.status}</Tag>
        {f.seen > 1 && <Tag>Seen {f.seen} times</Tag>}
        {f.repeatOf && f.status === 'proposed' && <Tag tone="error">Back after its fix</Tag>}
      </div>
      <span className="small muted">
        {f.routineTitle || f.routine} · {formatTime(f.createdAt)}
        {showRun && (
          <>
            {' · '}
            <Link to={`/routine-runs/${encodeURIComponent(f.runId)}`}>Open the run</Link>
          </>
        )}
      </span>
      {f.body.trim() &&
        (open ? (
          <MarkdownText text={f.body} orgKey={orgKey} />
        ) : (
          <button type="button" className="btn text" onClick={() => setOpen(true)}>
            Show the evidence
          </button>
        ))}
      {f.item && (
        <span className="small" data-testid={`finding.${f.id}.item`}>
          {f.status === 'filed' ? 'Filed as ' : 'Added to '}
          <Link to={`/items/${encodeURIComponent(f.item.key)}`}>{f.item.key}</Link> {f.item.title}
          {f.decidedBy ? ` · by ${f.decidedBy}` : ''}
        </span>
      )}
      {f.status === 'proposed' && f.matches.length > 0 && (
        <div className="small finding-like" data-testid={`finding.${f.id}.matches`}>
          <span className="muted">Already on the board? </span>
          {f.matches.map((m, i) => (
            <span key={m.key}>
              {i > 0 && '; '}
              <Link to={`/items/${encodeURIComponent(m.key)}`}>{m.key}</Link> {m.title}
              {m.state ? ` (${m.outcome ?? m.state})` : ''}
            </span>
          ))}
        </div>
      )}
      {f.status === 'proposed' && (
        <div className="wrap">
          <button className="btn filled" disabled={busy} onClick={() => void file()} data-testid={`finding.${f.id}.file`}>
            <FilePlus size={18} aria-hidden /> File as an item
          </button>
          <button className="btn outlined" disabled={busy} onClick={() => void attach()} data-testid={`finding.${f.id}.attach`}>
            <MessageSquarePlus size={18} aria-hidden /> Add to an item
          </button>
          <button className="btn text" disabled={busy} onClick={() => void dismiss()} data-testid={`finding.${f.id}.dismiss`}>
            <X size={18} aria-hidden /> Dismiss
          </button>
        </div>
      )}
      {f.status === 'dismissed' && (
        <span className="small muted">
          <CircleCheck size={14} aria-hidden /> Not a problem{f.decidedBy ? `, said ${f.decidedBy}` : ''}.
        </span>
      )}
    </article>
  );
}
