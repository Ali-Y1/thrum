// Stations and lessons.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Ban,
  ChevronDown,
  ChevronRight,
  Eye,
  FileText,
  GitCommitHorizontal,
  NotebookPen,
  Pencil,
  Plus,
  RotateCcw,
  Save,
  SlidersHorizontal,
  Tag as TagIcon,
  Terminal,
  TrendingDown,
  TrendingUp,
  MoveRight,
  Wrench,
  type LucideIcon,
  Info,
} from 'lucide-react';
import { useState, type ReactNode } from 'react';
import { useNavigate, useParams } from 'react-router-dom';
import { ApiError } from '../../api/client';
import {
  budgetText,
  definitionLabel,
  lessonSource,
  lessonsLine,
  readBudget,
  stateLabel,
  stationLabel,
  trend,
  trendLine,
  withStationBudget,
  withStationThinking,
  type Budget,
  type BudgetChange,
  type BudgetText,
  type DefinitionVersion,
  type Lesson,
  type StationDetail,
  type StationView,
} from '../../api/models';
import { formatCount, formatTime, formatUsd } from '../../shared/lib/format';
import { BackButton } from '../../shared/ui/back';
import { StationConnections } from '../connections/connections';
import { IconButton, QueryView, Readable, Panel, Tag, TopBar,
  Fold,
} from '../../shared/ui/common';
import { ConfirmDialog, DialogShell, Field, ThinkingDialog } from '../../shared/ui/dialogs';
import { useBusy, useDialog, useSession } from '../../shared/providers';

/** The arrow beside a station's send-back trend: down (good) when sent back less than before, up when more. */
export function TrendIcon({ value, testId }: { value: number; testId?: string }) {
  const [Icon, color, label] =
    value < 0
      ? [TrendingDown, 'var(--primary)', 'sent back less']
      : value > 0
        ? [TrendingUp, 'var(--error)', 'sent back more']
        : [MoveRight, 'var(--on-surface-variant)', 'sent back as often'];
  return <Icon size={18} style={{ color }} aria-label={label} data-testid={testId} />;
}

/**
 * Settings → Stations: one row per station, in life-cycle order, with its column,
 * its definition's version, its lessons and its send-back trend.
 */
export function StationsTab({ orgKey }: { orgKey: string }) {
  const session = useSession();
  const navigate = useNavigate();
  const stations = useQuery({
    queryKey: ['stations', orgKey],
    queryFn: () => session.request((api) => api.listStations(orgKey)),
  });
  return (
    <QueryView query={stations}>
      {(list) => (
        <Readable>
          <Fold label="How lessons work" icon={Info} plain>
            <p className="muted small">
              A run that was sent back proposes a lesson; only the ones you accept reach the station.
            </p>
          </Fold>
          <Panel title="Stations" count={list.length} flush>
            <div className="set-list">
              {list.map((s) => (
                <button
                  key={s.station}
                  className="set-row clickable"
                  onClick={() => navigate(`/stations/${encodeURIComponent(s.station)}`)}
                  data-testid={`station.${s.station}`}
                >
                  <span className="row-card-text">
                    <span className="title">{stationLabel(s.station)}</span>
                    <span className="small">
                      {[s.column != null ? `runs in ${stateLabel(s.column)}` : null, definitionLabel(s.definition), lessonsLine(s)]
                        .filter(Boolean)
                        .join(' · ')}
                    </span>
                    <span className="row small muted">
                      <TrendIcon value={trend(s)} testId={`trend.${s.station}`} />
                      {trendLine(s)}
                    </span>
                  </span>
                  {s.proposedLessons > 0 && <span className="badge">{s.proposedLessons}</span>}
                  <ChevronRight className="set-chevron" size={18} aria-hidden />
                </button>
              ))}
            </div>
          </Panel>
        </Readable>
      )}
    </QueryView>
  );
}

/**
 * One station of an org: its definition (edit, save as a new version, reset to the
 * built-in one, earlier versions), and its lessons (review the proposed ones, retire
 * the followed ones, write one).
 */
export function StationScreen() {
  const { station = '' } = useParams();
  const session = useSession();
  const orgKey = session.org!.key;
  const detail = useQuery({
    queryKey: ['station', orgKey, station],
    queryFn: () => session.request((api) => api.getStation(orgKey, station)),
  });
  return (
    <div className="page">
      <TopBar leading={<BackButton fallback="/settings/stations" />} title={<h1>{stationLabel(station)} station</h1>} />
      <div className="page-body">
        <QueryView query={detail}>
          {(d) => (
            <Readable>
              {/* A saved or reset definition shows as it now is. */}
              <StationContent key={d.view.definition.version} orgKey={orgKey} station={station} detail={d} />
            </Readable>
          )}
        </QueryView>
      </div>
    </div>
  );
}

function StationContent({ orgKey, station, detail: d }: { orgKey: string; station: string; detail: StationDetail }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const { busy, run } = useBusy();
  const v = d.view;
  const [body, setBody] = useState(v.definition.body);
  const key = ['station', orgKey, station];
  const show = (next: StationDetail) => queries.setQueryData(key, next);
  const refresh = () => {
    void queries.invalidateQueries({ queryKey: key });
    void queries.invalidateQueries({ queryKey: ['stations', orgKey] });
  };

  const save = () => run(async () => show(await session.request((api) => api.putStation(orgKey, station, body))));

  const reset = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title="Go back to the built-in definition?"
        body="The station runs its built-in definition again from its next run. This organization's versions are kept."
        action="Reset"
        close={close}
        testId="station.reset.confirm"
      />
    ));
    if (!ok) return;
    await run(async () => show(await session.request((api) => api.putStation(orgKey, station, null))));
  };

  const viewVersion = (ver: DefinitionVersion) =>
    void dialog<void>((close) => (
      <DialogShell
        title={`Version ${ver.version}`}
        width={640}
        onSubmit={close}
        actions={
          <button type="submit" className="btn text">
            Close
          </button>
        }
      >
        <pre className="definition" data-testid="station.version.body">
          {ver.body ?? 'Back to the built-in definition.'}
        </pre>
      </DialogShell>
    ));

  /** The model and effort of this station, written into the org's workflow. */
  const editThinking = async () => {
    const chosen = await dialog<[string | null, string | null]>((close) => (
      <ThinkingDialog step={{ station, model: v.model, effort: v.effort }} close={close} />
    ));
    if (!chosen) return;
    const ok = await run(() =>
      session.request(async (api) => {
        const org = await api.getOrg(orgKey);
        if (!org.workflowJson) throw new ApiError(0, 'no_workflow', 'The organization has no workflow.');
        return api.putWorkflow(orgKey, withStationThinking(org.workflowJson, station, chosen[0], chosen[1]));
      }),
    );
    if (ok) refresh();
  };

  /** What one run of this station may spend, written into its step of the org's workflow. */
  const editBudget = async (budget: Budget) => {
    const change = await dialog<BudgetChange>((close) => (
      <BudgetDialog station={station} budget={budget} close={close} />
    ));
    if (!change) return;
    const ok = await run(() =>
      session.request(async (api) => {
        const org = await api.getOrg(orgKey);
        if (!org.workflowJson) throw new ApiError(0, 'no_workflow', 'The organization has no workflow.');
        return api.putWorkflow(orgKey, withStationBudget(org.workflowJson, station, change));
      }),
    );
    if (ok) {
      refresh();
      void queries.invalidateQueries({ queryKey: ['org', orgKey] });
    }
  };

  const decide = async (l: Lesson, status: string, text?: string) => {
    const ok = await run(() => session.request((api) => api.decideLesson(orgKey, l.id, status, text)));
    if (ok) refresh();
  };

  const editAndAccept = async (l: Lesson) => {
    const text = await dialog<string>((close) => (
      <LessonDialog title="Accept in your words" action="Accept" initial={l.text} close={close} />
    ));
    if (text != null) await decide(l, 'active', text);
  };

  const add = async () => {
    const text = await dialog<string>((close) => <LessonDialog title="Add a lesson" action="Add" close={close} />);
    if (text == null) return;
    const ok = await run(() => session.request((api) => api.addLesson(orgKey, station, text)));
    if (ok) refresh();
  };

  const proposed = d.lessons.filter((l) => l.status === 'proposed');
  const active = d.lessons.filter((l) => l.status === 'active');
  const past = d.lessons.filter((l) => l.status === 'rejected' || l.status === 'retired');
  return (
    <div className="station">
      <div className="wrap">
        <span data-testid="station.version">
          <Tag icon={FileText}>{definitionLabel(v.definition)}</Tag>
        </span>
        {v.column != null && <Tag>runs in {stateLabel(v.column)}</Tag>}
        <span className="muted small">{v.runs30d} runs in 30 days</span>
      </div>
      <div className="row small muted">
        <TrendIcon value={trend(v)} />
        {trendLine(v)}
      </div>
      {busy && <div className="progress-bar static" role="progressbar" aria-label="Saving" />}
      <Panel
        title="Configuration"
        trailing={
          <button className="btn text" disabled={busy} onClick={() => void editThinking()} data-testid="station.thinking">
            <SlidersHorizontal size={18} aria-hidden /> Model and effort
          </button>
        }
      >
        <StationConfiguration v={v} onEditBudget={busy ? undefined : (b) => void editBudget(b)} />
      </Panel>
      <Panel title="Connections" testId="station.connections.panel">
        <p className="muted small">
          The org's MCP servers this station's agent may use, each with every tool or only some. A change is saved at once.
        </p>
        <StationConnections orgKey={orgKey} station={station} />
      </Panel>
      <Panel title="Definition">
        <p className="muted small">
          Who the station is, what it reads, how it works and what it must never do. The board adds the sections it
          writes and the lessons it follows.
        </p>
        <textarea
          className="mono definition-editor"
          rows={16}
          value={body}
          onChange={(e) => setBody(e.target.value)}
          aria-label="Definition"
          data-testid="station.body"
        />
        <div className="wrap">
          <button
            className="btn filled"
            disabled={busy || !body.trim() || body === v.definition.body}
            onClick={() => void save()}
            data-testid="station.save"
          >
            <Save size={18} aria-hidden /> Save as a new version
          </button>
          {v.definition.custom && (
            <button className="btn outlined" disabled={busy} onClick={() => void reset()} data-testid="station.reset">
              <RotateCcw size={18} aria-hidden /> Reset to built in
            </button>
          )}
        </div>
        {d.versions.length > 0 && (
          <Expander title={`Versions (${d.versions.length})`} testId="station.versions">
            <div className="list">
              {d.versions.map((ver) => (
                <button
                  key={ver.version}
                  className="list-row clickable"
                  onClick={() => viewVersion(ver)}
                  data-testid={`station.version.${ver.version}`}
                >
                  <span className="row-card-text">
                    <span>{ver.body == null ? `v${ver.version}: back to built in` : `v${ver.version}`}</span>
                    <span className="small muted">
                      {[ver.createdBy, formatTime(ver.createdAt)].filter(Boolean).join(' · ')}
                    </span>
                  </span>
                </button>
              ))}
            </div>
          </Expander>
        )}
      </Panel>
      <Panel
        title="Lessons"
        trailing={
          <button className="btn text" disabled={busy} onClick={() => void add()} data-testid="lesson.add">
            <Plus size={18} aria-hidden /> Add a lesson
          </button>
        }
      >
        <p className="muted small">
          Rules this station follows in this organization. A run that was sent back proposes one; it reaches the station
          only once you accept it.
        </p>
        {proposed.length > 0 && (
          <>
            <h4>To review</h4>
            {proposed.map((l) => (
              <LessonCard key={l.id} lesson={l}>
                <button className="btn tonal" disabled={busy} onClick={() => void decide(l, 'active')} data-testid={`lesson.accept.${l.id}`}>
                  Accept
                </button>
                <button className="btn text" disabled={busy} onClick={() => void editAndAccept(l)} data-testid={`lesson.edit.${l.id}`}>
                  Edit &amp; accept
                </button>
                <button className="btn text" disabled={busy} onClick={() => void decide(l, 'rejected')} data-testid={`lesson.reject.${l.id}`}>
                  Reject
                </button>
              </LessonCard>
            ))}
          </>
        )}
        <h4>Followed</h4>
        {active.length === 0 ? (
          <p className="muted small">None yet.</p>
        ) : (
          active.map((l) => (
            <LessonCard key={l.id} lesson={l}>
              <button className="btn text" disabled={busy} onClick={() => void decide(l, 'retired')} data-testid={`lesson.retire.${l.id}`}>
                Retire
              </button>
            </LessonCard>
          ))
        )}
        {past.length > 0 && (
          <Expander title={`Rejected and retired (${past.length})`} testId="lessons.past">
            {past.map((l) => (
              <LessonCard key={l.id} lesson={l}>
                <button className="btn text" disabled={busy} onClick={() => void decide(l, 'active')} data-testid={`lesson.reactivate.${l.id}`}>
                  Reactivate
                </button>
              </LessonCard>
            ))}
          </Expander>
        )}
      </Panel>
    </div>
  );
}

/** A title that shows or hides what is under it. */
function Expander({ title, children, testId }: { title: string; children: ReactNode; testId?: string }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="expander" data-testid={testId}>
      <button className="expander-head" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <span>{title}</span>
        {open ? <ChevronDown size={18} aria-hidden /> : <ChevronRight size={18} aria-hidden />}
      </button>
      {open && <div className="expander-body">{children}</div>}
    </div>
  );
}

function LessonCard({ lesson, children }: { lesson: Lesson; children: ReactNode }) {
  const source = lessonSource(lesson);
  return (
    <div className="card padded lesson" data-testid={`lesson.${lesson.id}`}>
      <p>{lesson.text}</p>
      {source && <p className="muted small">{source}</p>}
      <div className="wrap end">{children}</div>
    </div>
  );
}

/** Asks for a lesson's text; [initial] prefills it. Closes with the trimmed text. */
function LessonDialog({
  title,
  action,
  initial = '',
  close,
}: {
  title: string;
  action: string;
  initial?: string;
  close: (value?: string) => void;
}) {
  const [text, setText] = useState(initial);
  const [error, setError] = useState<string | null>(null);
  const submit = () => {
    const t = text.trim();
    if (!t) {
      setError('A lesson needs its text.');
      return;
    }
    close(t);
  };
  return (
    <DialogShell
      title={title}
      width={520}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="lesson.submit">
            {action}
          </button>
        </>
      }
    >
      <Field
        label="Lesson"
        value={text}
        onChange={setText}
        hint="One rule, written as an instruction to the station"
        error={error}
        multiline
        rows={4}
        autoFocus
        testId="lesson.text"
      />
    </DialogShell>
  );
}

/**
 * The dollars, minutes and tokens one run of a station may spend; closes with what was
 * changed, and with nothing when nothing was.
 */
export function BudgetDialog({
  station,
  budget,
  close,
}: {
  station: string;
  budget: Budget;
  close: (value?: BudgetChange) => void;
}) {
  const [text, setText] = useState<BudgetText>(() => budgetText(budget));
  const [errors, setErrors] = useState<Partial<Record<keyof BudgetText, string>>>({});
  const set = (field: keyof BudgetText) => (value: string) => setText((t) => ({ ...t, [field]: value }));
  const submit = () => {
    const read = readBudget(budget, text);
    setErrors(read.errors);
    if (Object.keys(read.errors).length > 0) return;
    close(Object.keys(read.change).length > 0 ? read.change : undefined);
  };
  return (
    <DialogShell
      title={`${stationLabel(station)}: budget for one run`}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Cancel
          </button>
          <button type="submit" className="btn filled" data-testid="budget.save">
            Save
          </button>
        </>
      }
    >
      <p className="muted small">A run that reaches its dollars or its minutes is stopped.</p>
      <Field
        label="Dollars"
        value={text.usd}
        onChange={set('usd')}
        error={errors.usd}
        helper="0 is no dollar ceiling"
        autoFocus
        testId="budget.usd"
      />
      <Field label="Minutes" value={text.minutes} onChange={set('minutes')} error={errors.minutes} testId="budget.minutes" />
      <Field label="Tokens" value={text.tokens} onChange={set('tokens')} error={errors.tokens} testId="budget.tokens" />
    </DialogShell>
  );
}

/**
 * What a station runs with: where, which model and effort, its budget, the runners that may take
 * it, what its agent may do. With [onEditBudget], staff change the budget from its row.
 */
export function StationConfiguration({ v, onEditBudget }: { v: StationView; onEditBudget?: (budget: Budget) => void }) {
  const t = v.tools;
  const byDefault = "The runner's default";
  const row = (label: string, value: ReactNode) => (
    <tr>
      <th>{label}</th>
      <td>{value}</td>
    </tr>
  );
  const ability = (Icon: LucideIcon, text: string) => (
    <div className="row small ability">
      <Icon size={16} aria-hidden />
      <span>{text}</span>
    </div>
  );
  return (
    <div className="card padded" data-testid="station.configuration">
      <table className="facts">
        <tbody>
          {row(
            'Runs in',
            v.column == null
              ? 'No column: the workflow does not run it'
              : `${stateLabel(v.column)}${v.place == null ? '' : `, station ${v.place + 1} of the column`}`,
          )}
          {row('Model', <span data-testid="station.model">{v.model ?? byDefault}</span>)}
          {row('Effort', <span data-testid="station.effort">{v.effort ?? byDefault}</span>)}
          {v.budget &&
            row(
              'Budget per run',
              <span className="row">
                <span data-testid="station.budget">
                  {`${formatCount(v.budget.tokens)} tokens · ${Math.round(v.budget.seconds / 60)} min · ${formatUsd(v.budget.usdMicros)}`}
                </span>
                {onEditBudget && (
                  <IconButton
                    icon={Pencil}
                    size={16}
                    label="Change the budget"
                    onClick={() => onEditBudget(v.budget!)}
                    testId="station.budget.edit"
                  />
                )}
              </span>,
            )}
          {row(
            'Runners',
            v.runnerLabels.length === 0 ? (
              'Any runner'
            ) : (
              <span className="wrap">
                {v.runnerLabels.map((l) => (
                  <Tag key={l} icon={TagIcon}>
                    {l}
                  </Tag>
                ))}
              </span>
            ),
          )}
          {row(
            'Tools',
            <>
              <span className="wrap">
                {t.tools.map((tool) => (
                  <Tag key={tool} icon={Wrench} testId={`tool.${tool}`}>
                    {tool}
                  </Tag>
                ))}
              </span>
              {t.edits && ability(NotebookPen, 'May edit files; its edits are accepted without asking')}
              {t.commands && ability(Terminal, "May run the repository's build, lint and test commands the runner allows")}
              {t.git.length > 0 && ability(GitCommitHorizontal, `Git: ${t.git.join(', ')}`)}
              {!t.edits && !t.commands && t.git.length === 0 && ability(Eye, 'Reads only')}
              {t.refused.length > 0 && (
                <span className="wrap">
                  {t.refused.map((r) => (
                    <Tag key={r} icon={Ban} tone="error" testId={`refused.${r}`}>
                      never: {r}
                    </Tag>
                  ))}
                </span>
              )}
            </>,
          )}
        </tbody>
      </table>
    </div>
  );
}
