// The feature map, staff only: what the board knows of a project's app. Its
// screens (some inside others: a tab, a dialog, a form, one record of a list), how to reach each,
// what it shows, the actions that lead from it to the next screen, and flows, named paths through
// those actions. Verify runs and surveys keep it current; staff correct it. A field staff change
// is theirs: a run that later sees it otherwise leaves a proposal beside staff's value, which
// staff accept or dismiss.
//
// - `#/feature-map/:project`: the map's figures in one line, then four tabs. Screens: by area,
//   as a tree (a screen under the one it lives in) or as a diagram of boxes and arrows
//   ([MapDiagram]), a flow shown on it; an entry opens in place with its proposals, what it shows,
//   its actions and where they lead, the fields that hold something, its history and what staff
//   may do with it. Flows: each as its numbered steps. Survey: the last run and its report, Survey
//   now, what it did not open, the earlier runs and the schedule and budget on demand.
//   Features (`?tab=features`, [FeaturesTab]): what the repositories define and what
//   verify proved of each sub-feature. The tab lives in the address (`?tab=`), and `?entry=`
//   opens that screen. `#/feature-map` opens the project last viewed on this device, else the one
//   whose map has the most entries, else the first ([landingProject]).

import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Check,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  CircleCheck,
  Clock,
  Compass,
  Download,
  History,
  ImageOff,
  ListChecks,
  ListTree,
  Map as MapIcon,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Route,
  Save,
  Search,
  SlidersHorizontal,
  Trash,
  Workflow,
  X,
} from 'lucide-react';
import { useEffect, useMemo, useState, type CSSProperties } from 'react';
import { Link, Navigate, useNavigate, useParams, useSearchParams } from 'react-router-dom';
import { ApiError } from '../../api/client';
import {
  actionKinds,
  actionLine,
  emptyEntryValues,
  entryEdit,
  entryValues,
  flowStepEdit,
  httpMethods,
  isEntrySlug,
  mapFieldLabel,
  mapFields,
  readActionLine,
  readStepLine,
  screenKindLabel,
  screenKinds,
  stepLine,
  type ActionEdit,
  type BacklogItem,
  type EntryValues,
  type FeatureMap,
  type FlowEdit,
  type FlowStepEdit,
  type MapAction,
  type MapApiCall,
  type MapChange,
  type MapEntry,
  type MapFlow,
  type MapProposal,
  type MapShortcut,
  type Survey,
  type SurveyRun,
  type SurveySettings,
} from '../../api/models';
import { deliverFile } from '../../shared/lib/files';
import { formatAge, formatDuration, formatShortAge, formatTime, formatUntil, formatUsd } from '../../shared/lib/format';
import { AccountMenu } from '../account/account';
import {
  Centered,
  Chip,
  EmptyState,
  IconButton,
  MarkdownText,
  PageTitle,
  Panel,
  QueryView,
  Readable,
  Segmented,
  Spinner,
  TabPanel,
  Tabs,
  Tag,
  TopBar,
} from '../../shared/ui/common';
import { ConfirmDialog, Field, ReasonDialog, SelectField } from '../../shared/ui/dialogs';
import { FeaturesTab } from './features';
import { FormGrid, UsdField } from '../../shared/ui/forms';
import { MapDiagram, MapLegend } from './map-diagram';
import { errorMessage, useBusy, useDialog, useProjects, useSession, useToast } from '../../shared/providers';
import { RunStatus, timeZones } from '../routines/routines';

export const featureMapKey = (orgKey: string, project: string) => ['feature-map', orgKey, project];
const surveysKey = (orgKey: string, project: string) => ['feature-surveys', orgKey, project];
const changesKey = (orgKey: string, project: string, of: string, slug: string) => [
  'feature-map-changes',
  orgKey,
  project,
  of,
  slug,
];

const active = (r: { status: string }) => r.status === 'queued' || r.status === 'running';

/** Reads the map, its surveys and its history again after a change. */
function useRefreshMap(orgKey: string, project: string) {
  const queries = useQueryClient();
  return () => {
    void queries.invalidateQueries({ queryKey: featureMapKey(orgKey, project) });
    void queries.invalidateQueries({ queryKey: surveysKey(orgKey, project) });
    void queries.invalidateQueries({ queryKey: ['feature-map-changes', orgKey, project] });
  };
}

/** Puts a flow the board answered in the map at once, before the map is read again. */
function useFlowSaved(orgKey: string, project: string) {
  const queries = useQueryClient();
  const refresh = useRefreshMap(orgKey, project);
  return (saved: MapFlow) => {
    queries.setQueryData<FeatureMap>(featureMapKey(orgKey, project), (m) => {
      if (!m) return m;
      const known = m.flows.some((f) => f.slug === saved.slug);
      return { ...m, flows: known ? m.flows.map((f) => (f.slug === saved.slug ? saved : f)) : [...m.flows, saved] };
    });
    refresh();
  };
}

/** Puts an entry the board answered in the map at once, before the map is read again. */
function useEntrySaved(orgKey: string, project: string) {
  const queries = useQueryClient();
  const refresh = useRefreshMap(orgKey, project);
  return (saved: MapEntry) => {
    queries.setQueryData<FeatureMap>(featureMapKey(orgKey, project), (m) => {
      if (!m) return m;
      const known = m.entries.some((e) => e.slug === saved.slug);
      return { ...m, entries: known ? m.entries.map((e) => (e.slug === saved.slug ? saved : e)) : [...m.entries, saved] };
    });
    refresh();
  };
}

// ---- How a field reads --------------------------------------------------------------------

const joinMenu = (menu: string[]) => menu.join(' › ');

const isShortcut = (v: unknown): v is MapShortcut =>
  typeof v === 'object' && v != null && typeof (v as MapShortcut).keys === 'string';
const isApiCall = (v: unknown): v is MapApiCall =>
  typeof v === 'object' && v != null && typeof (v as MapApiCall).method === 'string';
const isAction = (v: unknown): v is ActionEdit =>
  typeof v === 'object' && v != null && typeof (v as ActionEdit).label === 'string';
const isStep = (v: unknown): v is FlowStepEdit =>
  typeof v === 'object' && v != null && typeof (v as FlowStepEdit).entry === 'string';

/** An action as the page's own value of it: what an entry holds, without what a run saw. */
const asActionEdit = (v: ActionEdit | MapAction): ActionEdit => ({
  label: v.label,
  kind: v.kind || 'button',
  to: v.to ?? null,
  state: v.state ?? null,
  changes_data: 'changesData' in v ? v.changesData : !!v.changes_data,
  condition: v.condition ?? null,
});

/** Any field's value as one line of text, for a proposal and a history line. */
export function fieldText(field: string, value: unknown): string {
  if (value == null || value === '') return 'none';
  if (typeof value === 'string') return value;
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  if (Array.isArray(value)) {
    if (value.length === 0) return 'none';
    if (field === 'menu') return joinMenu(value.map(String));
    return value
      .map((v) =>
        isShortcut(v)
          ? `${v.keys} — ${v.does}`
          : isApiCall(v)
            ? `${v.method} ${v.path}`
            : isAction(v)
              ? actionLine(asActionEdit(v))
              : isStep(v)
                ? stepLine(flowStepEdit({ entry: v.entry, action: v.action ?? null, note: v.note ?? null }))
                : String(v),
      )
      .join(field === 'menu' || field === 'fields' ? ', ' : '; ');
  }
  return JSON.stringify(value);
}

/** How to reach a screen, in short: the step from the screen it lives in and its address (else its menu path). */
const reachParts = (e: MapEntry): { step: string | null; where: string | null } => ({
  step: e.parent ? (e.step ?? `inside ${e.parent}`) : null,
  where: e.url ?? (e.menu.length > 0 ? joinMenu(e.menu) : null),
});

// ---- The form's text ----------------------------------------------------------------------

/** Every field of an entry as the form's text boxes hold it. */
type EntryText = Record<(typeof mapFields)[number], string>;

const textOf = (v: EntryValues): EntryText => ({
  title: v.title,
  kind: v.kind,
  area: v.area,
  parent: v.parent,
  step: v.step,
  url: v.url,
  menu: joinMenu(v.menu),
  summary: v.summary,
  notes: v.notes,
  fields: v.fields.join('\n'),
  actions: v.actions.map(actionLine).join('\n'),
  shortcuts: v.shortcuts.map((s) => `${s.keys} — ${s.does}`).join('\n'),
  api: v.api.map((a) => `${a.method} ${a.path}`).join('\n'),
});

const lines = (text: string) =>
  text
    .split('\n')
    .map((l) => l.trim())
    .filter(Boolean);

/** A menu path as one line `A › B` (or `A > B`), or one label per line. */
export const readMenu = (text: string): string[] =>
  text
    .split(/\n|›|\s>\s/)
    .map((l) => l.trim())
    .filter(Boolean);

/** Shortcuts as `keys — what they do`, one per line; each line it cannot read is a problem. */
export function readShortcuts(text: string): { shortcuts: MapShortcut[]; problems: string[] } {
  const shortcuts: MapShortcut[] = [];
  const problems: string[] = [];
  lines(text).forEach((line, n) => {
    for (const sep of ['—', '–', ' - ']) {
      const at = line.indexOf(sep);
      if (at <= 0) continue;
      const keys = line.slice(0, at).trim();
      const does = line.slice(at + sep.length).trim();
      if (keys && does) {
        shortcuts.push({ keys, does });
        return;
      }
    }
    problems.push(`Shortcut ${n + 1}: write "keys — what they do", such as "Ctrl+S — saves".`);
  });
  return { shortcuts, problems };
}

/** API calls as `METHOD /path`, one per line; each line it cannot read is a problem. */
export function readApi(text: string): { api: MapApiCall[]; problems: string[] } {
  const api: MapApiCall[] = [];
  const problems: string[] = [];
  lines(text).forEach((line, n) => {
    const m = /^([A-Za-z]+)\s+(\S+)$/.exec(line);
    const method = m?.[1]?.toUpperCase();
    if (m && method && (httpMethods as readonly string[]).includes(method)) api.push({ method, path: m[2]! });
    else problems.push(`API call ${n + 1}: write "METHOD /path", the method one of ${httpMethods.join(', ')}.`);
  });
  return { api, problems };
}

/** Actions as `Label [kind] ! → slug: state | condition`, one per line; each line it cannot read is a problem. */
export function readActions(text: string): { actions: ActionEdit[]; problems: string[] } {
  const actions: ActionEdit[] = [];
  const problems: string[] = [];
  lines(text).forEach((line, n) => {
    const action = readActionLine(line);
    if (action) actions.push(action);
    else problems.push(`Action ${n + 1}: start with the control's label, such as "Save as Draft ! → invoice".`);
  });
  return { actions, problems };
}

/** A flow's steps as `entry: Action | note`, one per line; each line it cannot read is a problem. */
export function readSteps(text: string): { steps: FlowStepEdit[]; problems: string[] } {
  const steps: FlowStepEdit[] = [];
  const problems: string[] = [];
  lines(text).forEach((line, n) => {
    const step = readStepLine(line);
    if (step) steps.push(step);
    else problems.push(`Step ${n + 1}: write "screen-slug: Action label", or "screen-slug: | what is done there".`);
  });
  return { steps, problems };
}

/** The form's text as an entry's values, and what it could not read. */
function readText(t: EntryText): { values: EntryValues; problems: string[] } {
  const shortcuts = readShortcuts(t.shortcuts);
  const api = readApi(t.api);
  const actions = readActions(t.actions);
  return {
    values: {
      title: t.title.trim(),
      kind: t.kind || 'page',
      area: t.area.trim(),
      parent: t.parent.trim(),
      // A step is how it is reached from the screen it lives in: none without one.
      step: t.parent.trim() ? t.step.trim() : '',
      url: t.url.trim(),
      menu: readMenu(t.menu),
      summary: t.summary.trim(),
      notes: t.notes.trim(),
      fields: lines(t.fields),
      actions: actions.actions,
      shortcuts: shortcuts.shortcuts,
      api: api.api,
    },
    problems: [...actions.problems, ...shortcuts.problems, ...api.problems],
  };
}

// ---- The page -----------------------------------------------------------------------------

/**
 * The project `#/feature-map` opens among [projects] (slugs, in the org's order): [remembered]
 * (the one last viewed on this device) while it is one of them, else the one whose map has the
 * most entries, else the first. [entries] holds each project's count: a number, null when its map
 * did not read, undefined while it loads. Null while it cannot tell yet, or with no project.
 */
export function landingProject(
  projects: string[],
  remembered: string | null,
  entries: (number | null | undefined)[],
): string | null {
  if (projects.length === 0) return null;
  if (remembered && projects.includes(remembered)) return remembered;
  if (projects.length === 1) return projects[0]!;
  if (entries.length < projects.length || entries.some((n) => n === undefined)) return null;
  let best = 0;
  projects.forEach((_, i) => {
    if ((entries[i] ?? -1) > (entries[best] ?? -1)) best = i;
  });
  return projects[best]!;
}

export function FeatureMapScreen() {
  const session = useSession();
  const org = session.org!;
  const navigate = useNavigate();
  const { project } = useParams();
  const projects = useProjects(org.key);
  const slugs = (projects.data ?? []).map((p) => p.slug);
  const remembered = session.mapProject;
  // With no project in the address and none remembered, every project's map is read to count
  // its entries; the one it opens is then already loaded.
  const counting = !project && slugs.length > 1 && !(remembered && slugs.includes(remembered));
  const counts = useQueries({
    queries: (counting ? slugs : []).map((slug) => ({
      queryKey: featureMapKey(org.key, slug),
      queryFn: () => session.request((api) => api.getFeatureMap(org.key, slug)),
    })),
  });
  const known = project && slugs.includes(project);
  useEffect(() => {
    if (project && known) session.rememberMapProject(project);
  }, [session, project, known]);
  const map = useQuery({
    queryKey: featureMapKey(org.key, project ?? ''),
    queryFn: () => session.request((api) => api.getFeatureMap(org.key, project!)),
    enabled: !!project,
  });
  const surveys = useQuery({
    queryKey: surveysKey(org.key, project ?? ''),
    queryFn: () => session.request((api) => api.listSurveys(org.key, project!)),
    enabled: !!project,
    // A survey that has not ended is read again until it has.
    refetchInterval: (q) => (q.state.data?.some(active) ? 10_000 : false),
  });
  const landing = project
    ? null
    : landingProject(
        slugs,
        remembered,
        counting ? counts.map((q) => (q.isError ? null : q.data?.entries.length)) : [],
      );
  if (landing) return <Navigate to={`/feature-map/${encodeURIComponent(landing)}`} replace />;
  const list = projects.data ?? [];
  return (
    <div className="page">
      <TopBar
        title={<PageTitle title="Feature map" />}
        actions={
          <>
            <IconButton
              icon={RefreshCw}
              label="Refresh"
              onClick={() => {
                void map.refetch();
                void surveys.refetch();
              }}
            />
            <AccountMenu />
          </>
        }
      />
      <div className="page-body">
        <Readable width={1080}>
          {list.length > 1 && (
            <div className="wrap map-projects" role="group" aria-label="Project" data-testid="map.projects">
                {list.map((p) => (
                  <Chip
                    key={p.slug}
                    selected={p.slug === project}
                    onClick={() => navigate(`/feature-map/${encodeURIComponent(p.slug)}`)}
                    testId={`map.project.${p.slug}`}
                  >
                    {p.name}
                  </Chip>
                ))}
            </div>
          )}
          {project ? (
            <QueryView query={map}>
              {(m) => <MapPage key={m.project} orgKey={org.key} map={m} surveys={surveys.data ?? null} />}
            </QueryView>
          ) : slugs.length > 0 ? (
            // Counting the maps' entries to pick the project it opens.
            <Centered>
              <Spinner size={32} />
            </Centered>
          ) : (
            <QueryView query={projects}>
              {() => <EmptyState icon={MapIcon} title="No project yet" text="Add a project in Settings first." />}
            </QueryView>
          )}
        </Readable>
      </div>
    </div>
  );
}

const mapTabs = ['screens', 'flows', 'survey', 'features'] as const;
type MapTab = (typeof mapTabs)[number];

function MapPage({ orgKey, map, surveys }: { orgKey: string; map: FeatureMap; surveys: SurveyRun[] | null }) {
  // The flow shown on the diagram, by its slug.
  const [shownFlow, setShownFlow] = useState<string | null>(null);
  const flow = map.flows.find((f) => f.slug === shownFlow) ?? null;
  // The tab lives in the address, so a link can open one (`?tab=features`); the screens are the
  // first and leave no `tab`. The features are read once their tab is first shown.
  const [params, setParams] = useSearchParams();
  const asked = params.get('tab');
  const tab: MapTab = mapTabs.includes(asked as MapTab) ? (asked as MapTab) : 'screens';
  const [seen, setSeen] = useState<Set<MapTab>>(() => new Set([tab]));
  const setTab = (id: MapTab) => {
    setSeen((s) => new Set([...s, id]));
    setParams(
      (now) => {
        if (id === 'screens') now.delete('tab');
        else now.set('tab', id);
        return now;
      },
      { replace: true },
    );
  };
  const c = map.counts;
  return (
    <div className="stack map-page">
      <div className="map-head">
        <h2 className="map-title" data-testid="map.project">
          {map.projectName}
        </h2>
        <span className="small muted" data-testid="map.version">
          Version {map.version}
        </span>
        <span className="map-counts" data-testid="map.counts">
          <Count label="seen" value={c.seen} testId="map.count.seen" />
          <Count label="stale" value={c.stale} tone="tertiary" testId="map.count.stale" />
          <Count label={c.proposals === 1 ? 'proposal' : 'proposals'} value={c.proposals} tone="error" testId="map.count.proposals" />
          <Count label={c.flows === 1 ? 'flow' : 'flows'} value={c.flows} testId="map.count.flows" />
          <Count label="not opened" value={c.backlog} testId="map.count.backlog" />
        </span>
      </div>
      <div className="tabbed">
        <Tabs
          label="Feature map"
          idPrefix="map"
          testId="map.tab"
          active={tab}
          onSelect={(id) => setTab(id as MapTab)}
          tabs={[
            { id: 'screens', label: 'Screens', icon: MapIcon, count: map.entries.length },
            { id: 'flows', label: 'Flows', icon: Route, count: map.flows.length },
            { id: 'survey', label: 'Survey', icon: Compass },
            { id: 'features', label: 'Features', icon: ListChecks },
          ]}
        />
        <TabPanel id="screens" active={tab} idPrefix="map">
          <Entries orgKey={orgKey} map={map} flow={flow} onClearFlow={() => setShownFlow(null)} asked={params.get('entry')} />
        </TabPanel>
        <TabPanel id="flows" active={tab} idPrefix="map">
          <FlowsPanel
            orgKey={orgKey}
            map={map}
            shown={flow?.slug ?? null}
            onShow={(slug) => {
              setShownFlow(slug);
              if (slug) setTab('screens');
            }}
          />
        </TabPanel>
        <TabPanel id="survey" active={tab} idPrefix="map">
          <SurveyPanel orgKey={orgKey} project={map.project} survey={map.survey} runs={surveys} backlog={map.backlog} backlogAt={map.backlogAt} />
        </TabPanel>
        <TabPanel id="features" active={tab} idPrefix="map">
          {seen.has('features') || tab === 'features' ? <FeaturesTab orgKey={orgKey} project={map.project} active={tab === 'features'} /> : null}
        </TabPanel>
      </div>
    </div>
  );
}

/** One of the map's figures, as a few words; one that needs staff in its colour. */
function Count({ label, value, tone, testId }: { label: string; value: number; tone?: 'tertiary' | 'error'; testId: string }) {
  return (
    <span className={`map-count${tone && value > 0 ? ` ${tone}` : ''}`} data-testid={testId}>
      <strong>{value}</strong> {label}
    </span>
  );
}

/** What the last survey that reported saw a way to and did not open; the next one starts there. */
function Backlog({ backlog, at }: { backlog: BacklogItem[]; at: Date | null }) {
  if (backlog.length === 0) return null;
  return (
    <div className="stack tight" data-testid="map.backlog">
      <h4 className="map-subhead">
        Not opened yet <span className="panel-count">{backlog.length}</span>
        <span className="small muted map-subhead-note">The next survey starts here{at ? ` · seen ${formatAge(at)}` : ''}</span>
      </h4>
      <ul className="plain map-backlog" data-testid="map.backlog.list">
        {backlog.map((b, i) => (
          <li key={`${b.label}-${i}`}>
            <strong>{b.label}</strong>
            {b.where && <span className="muted"> · {b.where}</span>}
            {b.reason && <span className="muted"> · {b.reason}</span>}
          </li>
        ))}
      </ul>
    </div>
  );
}

// ---- The survey ---------------------------------------------------------------------------

const NO_BROWSER = 'No connection is granted to verify: a survey needs the browser';

function SurveyPanel({
  orgKey,
  project,
  survey,
  runs,
  backlog,
  backlogAt,
}: {
  orgKey: string;
  project: string;
  survey: Survey;
  runs: SurveyRun[] | null;
  backlog: BacklogItem[];
  backlogAt: Date | null;
}) {
  const session = useSession();
  const queries = useQueryClient();
  const toast = useToast();
  const { busy, run } = useBusy();
  const [refusal, setRefusal] = useState<string | null>(null);
  const [settings, setSettings] = useState(false);
  const [earlier, setEarlier] = useState(false);
  // The list is read again while a survey goes on; the map's last is as of the map's reading.
  const last = runs?.[0] ?? survey.last;
  const mapLast = survey.last;
  const ended = mapLast != null && active(mapLast) && runs?.find((r) => r.id === mapLast.id && !active(r)) != null;
  useEffect(() => {
    // A survey the map saw going on has ended: its screens are on the map now.
    if (ended) void queries.invalidateQueries({ queryKey: featureMapKey(orgKey, project) });
  }, [ended, queries, orgKey, project]);

  const surveyNow = () =>
    run(async () => {
      setRefusal(null);
      try {
        const started = await session.request((api) => api.startSurvey(orgKey, project));
        queries.setQueryData<SurveyRun[]>(surveysKey(orgKey, project), (old) => [
          started,
          ...(old ?? []).filter((r) => r.id !== started.id),
        ]);
        queries.setQueryData<FeatureMap>(featureMapKey(orgKey, project), (m) =>
          m ? { ...m, survey: { ...m.survey, last: started } } : m,
        );
        void queries.invalidateQueries({ queryKey: surveysKey(orgKey, project) });
        toast('Queued for a runner that runs surveys.');
      } catch (e) {
        // Already going on, the monthly cap, or no browser: said beside the button.
        if (e instanceof ApiError && (e.status === 409 || e.status === 422)) {
          setRefusal(errorMessage(e));
          return;
        }
        throw e;
      }
    });

  const older = runs?.slice(1) ?? [];
  return (
    <section className="panel map-survey" data-testid="survey.panel">
      <div className="map-survey-head">
        <div className="map-survey-when wrap tight" data-testid="survey.when">
          <Tag icon={Clock}>{survey.scheduleText || 'By hand only'}</Tag>
          {survey.nextAt && <Tag testId="survey.next">Next {formatUntil(survey.nextAt)}</Tag>}
        </div>
        <span className="spacer" />
        <button
          type="button"
          className="btn text compact"
          aria-expanded={settings}
          onClick={() => setSettings((o) => !o)}
          data-testid="survey.settings-toggle"
        >
          <SlidersHorizontal size={16} aria-hidden /> Schedule and budget
        </button>
        <button
          className="btn tonal compact"
          disabled={busy || !survey.browser}
          title={survey.browser ? 'Walk the app with the browser, looking only, and report every screen' : NO_BROWSER}
          onClick={() => void surveyNow()}
          data-testid="survey.now"
        >
          <Play size={16} aria-hidden /> Survey now
        </button>
      </div>
      <div className="stack map-survey-body">
        {settings && (
          <SurveySettingsForm key={JSON.stringify(survey.settings)} orgKey={orgKey} project={project} survey={survey} />
        )}
        {!survey.browser && (
          <p className="callout small" data-testid="survey.no-browser">
            <CircleAlert size={16} aria-hidden /> {NO_BROWSER}. <Link to="/settings/connections">Grant one in Connections</Link>
          </p>
        )}
        {refusal && (
          <p className="error-text" role="alert" data-testid="survey.refused">
            {refusal}
          </p>
        )}
        {last ? (
          <SurveyLine run={last} testId="survey.last" />
        ) : (
          <p className="small muted" data-testid="survey.last">
            No survey yet.
          </p>
        )}
        <Backlog backlog={backlog} at={backlogAt} />
        {older.length > 0 && (
          <div className="stack tight" data-testid="survey.runs">
            <button
              type="button"
              className="btn text compact map-toggle"
              aria-expanded={earlier}
              onClick={() => setEarlier((o) => !o)}
              data-testid="survey.runs.toggle"
            >
              {earlier ? <ChevronDown size={16} aria-hidden /> : <ChevronRight size={16} aria-hidden />} Earlier surveys{' '}
              <span className="panel-count">{older.length}</span>
            </button>
            {earlier && older.map((r) => <SurveyLine key={r.id} run={r} testId={`survey.run.${r.id}`} />)}
          </div>
        )}
      </div>
    </section>
  );
}

/** How long a survey took, from its runner taking it to its end; none until both. */
const took = (r: SurveyRun) =>
  r.startedAt && r.finishedAt ? formatDuration((r.finishedAt.getTime() - r.startedAt.getTime()) / 1000) : null;

/** A survey: its status, what it said, when, its cost and its figures; its report on demand. */
function SurveyLine({ run: r, testId }: { run: SurveyRun; testId: string }) {
  const [open, setOpen] = useState(false);
  const figures = [
    r.seen > 0 ? `${r.seen} seen` : null,
    r.added > 0 ? `${r.added} added` : null,
    r.stale > 0 ? `${r.stale} stale` : null,
    r.proposed > 0 ? `${r.proposed} proposed` : null,
    r.notOpened > 0 ? `${r.notOpened} not opened` : null,
  ].filter(Boolean);
  const said =
    r.summary ??
    (r.status === 'queued'
      ? 'Waiting for a runner that runs surveys.'
      : r.status === 'running'
        ? 'A runner is walking the app now.'
        : null);
  return (
    <div className="survey-line" data-testid={testId}>
      <div className="survey-line-head">
        <RunStatus status={r.status} />
        <span className="survey-said">
          {said && <span>{said}</span>}
          <span className="small muted">
            {r.trigger === 'manual' ? `By hand${r.startedBy ? ` (${r.startedBy})` : ''}` : 'On schedule'} ·{' '}
            <span title={formatTime(r.createdAt)}>{formatShortAge(r.createdAt)}</span>
            {took(r) && ` · took ${took(r)}`}
            {r.costUsdMicros > 0 && ` · ${formatUsd(r.costUsdMicros)}`}
            {figures.length > 0 && ` · ${figures.join(', ')}`}
          </span>
        </span>
        {/* Only a survey a runner took and ended may have written a report. */}
        {!active(r) && r.status !== 'skipped' && r.status !== 'expired' && (
          <button
            type="button"
            className="btn text compact"
            aria-expanded={open}
            onClick={() => setOpen((o) => !o)}
            data-testid={`${testId}.report-toggle`}
          >
            {open ? <ChevronDown size={16} aria-hidden /> : <ChevronRight size={16} aria-hidden />} Report
          </button>
        )}
      </div>
      {r.cause && (
        <p className="error-text small" data-testid={`${testId}.cause`}>
          {r.cause}
        </p>
      )}
      {open && <SurveyReport id={r.id} testId={`${testId}.report`} />}
    </div>
  );
}

/** A survey's report, read from `/feature-surveys/{id}` when it is opened. */
function SurveyReport({ id, testId }: { id: string; testId: string }) {
  const session = useSession();
  const org = session.org!;
  const survey = useQuery({
    queryKey: ['feature-survey', id],
    queryFn: () => session.request((api) => api.getSurvey(id)),
  });
  return (
    <div className="survey-report" data-testid={testId}>
      <QueryView query={survey}>
        {(s) => (s.report ? <MarkdownText text={s.report} orgKey={org.key} /> : <p className="small muted">It wrote no report.</p>)}
      </QueryView>
    </div>
  );
}

/** When surveys run and what one may spend; the settings it does not show go back as they came. */
function SurveySettingsForm({ orgKey, project, survey }: { orgKey: string; project: string; survey: Survey }) {
  const session = useSession();
  const queries = useQueryClient();
  return (
    <ScheduleForm
      settings={survey.settings}
      budgetLabel="Most a survey may cost"
      testId="survey"
      onSave={async (sent) => {
        const saved = await session.request((api) => api.putSurveySettings(orgKey, project, sent));
        queries.setQueryData<FeatureMap>(featureMapKey(orgKey, project), (m) => (m ? { ...m, survey: saved } : m));
      }}
    />
  );
}

/**
 * A run's schedule and budget as a form: the survey's and the upkeep's settings, of
 * one type. The fields it does not show go back as they came. `when` shows the schedule as said
 * above the fields, for a panel whose head does not say it already (the survey's does).
 */
export function ScheduleForm({
  settings: initial,
  when,
  budgetLabel,
  budgetHelper,
  testId,
  onSave,
}: {
  settings: SurveySettings;
  when?: { scheduleText: string; nextAt: Date | null };
  budgetLabel: string;
  budgetHelper?: string;
  testId: string;
  onSave: (sent: SurveySettings) => Promise<void>;
}) {
  const toast = useToast();
  const { busy, run } = useBusy();
  const [settings, setSettings] = useState<SurveySettings>(initial);
  const set = (patch: SurveySettings) => setSettings((s) => ({ ...s, ...patch }));
  const zones = useMemo(() => timeZones(), []);
  const schedule = typeof settings.schedule === 'string' ? settings.schedule : '';
  const zone = typeof settings.timezone === 'string' && settings.timezone ? settings.timezone : 'UTC';
  const micros = typeof settings.max_usd_micros === 'number' ? settings.max_usd_micros : null;
  const sent: SurveySettings = { ...settings, schedule: schedule.trim() || null };
  const changed = JSON.stringify(sent) !== JSON.stringify({ ...initial, schedule: initial.schedule || null });
  const save = () =>
    run(async () => {
      // A 422 lists every problem in the dialog useBusy opens.
      await onSave(sent);
      toast('Saved.');
    });
  return (
    <div className="survey-settings" data-testid={`${testId}.settings`}>
      {when && (
        <div className="wrap" data-testid={`${testId}.when`}>
          <Tag icon={Clock}>{when.scheduleText || 'By hand only'}</Tag>
          {when.nextAt && <Tag testId={`${testId}.next`}>Next {formatUntil(when.nextAt)}</Tag>}
          <Tag>{initial.timezone || 'UTC'}</Tag>
        </div>
      )}
      <FormGrid columns={3}>
        <Field
          label="Schedule (cron)"
          value={schedule}
          onChange={(v) => set({ schedule: v })}
          hint="0 6 * * 1"
          helper="minute hour day month weekday; empty for by hand only."
          mono
          testId={`${testId}.schedule`}
        />
        <SelectField
          label="Time zone"
          value={zone}
          onChange={(v) => set({ timezone: v })}
          options={(zones.includes(zone) ? zones : [zone, ...zones]).map((z) => ({ value: z, label: z }))}
          testId={`${testId}.timezone`}
        />
        <UsdField
          label={budgetLabel}
          micros={micros}
          onChange={(v) => set({ max_usd_micros: v ?? 0 })}
          helper={budgetHelper}
          testId={`${testId}.budget`}
        />
      </FormGrid>
      <div className="wrap">
        <button className="btn outlined" disabled={busy || !changed} onClick={() => void save()} data-testid={`${testId}.save`}>
          <Save size={18} aria-hidden /> Save
        </button>
      </div>
    </div>
  );
}

// ---- The entries --------------------------------------------------------------------------

type Shown = 'all' | 'stale' | 'proposals';
type View = 'tree' | 'diagram';

/** A screen with the screens that live in it, and how deep it stands. */
export interface TreeRow {
  entry: MapEntry;
  depth: number;
}

/**
 * The entries as a tree, flattened in the order a page lists it: each screen that lives in no
 * other (or whose parent is not among them), then the screens inside it, each under its own.
 */
export function entryTree(entries: MapEntry[]): TreeRow[] {
  const known = new Set(entries.map((e) => e.slug));
  const inside = new Map<string, MapEntry[]>();
  for (const e of entries) {
    if (e.parent && known.has(e.parent) && e.parent !== e.slug) inside.set(e.parent, [...(inside.get(e.parent) ?? []), e]);
  }
  const rows: TreeRow[] = [];
  const placed = new Set<string>();
  const place = (e: MapEntry, depth: number) => {
    if (placed.has(e.slug)) return;
    placed.add(e.slug);
    rows.push({ entry: e, depth });
    for (const child of inside.get(e.slug) ?? []) place(child, depth + 1);
  };
  for (const e of entries) {
    if (!e.parent || !known.has(e.parent) || e.parent === e.slug) place(e, 0);
  }
  // Screens that only live in each other: listed, never lost.
  for (const e of entries) place(e, 0);
  return rows;
}

/**
 * The tree by area, in the order the map gives its entries: a screen stands in the area of the
 * screen it lives in, all the way up; those of no area last, as "Other".
 */
export function byArea(entries: MapEntry[]): { area: string; rows: TreeRow[] }[] {
  const groups = new Map<string, TreeRow[]>();
  let area = '';
  for (const row of entryTree(entries)) {
    if (row.depth === 0) area = row.entry.area?.trim() || '';
    groups.set(area, [...(groups.get(area) ?? []), row]);
  }
  const named = [...groups.entries()].filter(([a]) => a !== '').map(([a, rows]) => ({ area: a, rows }));
  const other = groups.get('');
  return other ? [...named, { area: 'Other', rows: other }] : named;
}

function Entries({
  orgKey,
  map,
  flow,
  onClearFlow,
  asked,
}: {
  orgKey: string;
  map: FeatureMap;
  /** The flow shown on the diagram. */
  flow: MapFlow | null;
  onClearFlow: () => void;
  /** The entry the address names (`?entry=`): a feature's screen opens it. */
  asked?: string | null;
}) {
  const [shown, setShown] = useState<Shown>('all');
  const [chosen, setChosen] = useState<View>('tree');
  const [search, setSearch] = useState('');
  const [open, setOpen] = useState<string | null>(asked ?? null);
  // A later address that names another entry opens that one.
  const [lastAsked, setLastAsked] = useState(asked);
  if (asked !== lastAsked) {
    setLastAsked(asked);
    if (asked) setOpen(asked);
  }
  const [adding, setAdding] = useState(false);
  // A flow is shown on the diagram: choosing one opens it.
  const view: View = flow ? 'diagram' : chosen;
  const words = search.trim().toLowerCase();
  const filtering = shown !== 'all' || words !== '';
  const list = map.entries.filter(
    (e) =>
      (shown === 'all' ||
        (shown === 'stale' ? e.status === 'stale' || e.actions.some((a) => a.status === 'stale') : e.proposals.length > 0)) &&
      (!words || [e.title, e.slug, e.area ?? ''].some((t) => t.toLowerCase().includes(words))),
  );
  // A filter lists what matches, each on its own; the whole map is a tree.
  const groups = filtering
    ? byArea(list.map((e) => ({ ...e, parent: null }))).map((g) => ({
        area: g.area,
        rows: g.rows.map((r) => ({ ...r, entry: list.find((e) => e.slug === r.entry.slug)! })),
      }))
    : byArea(list);
  const toggle = (slug: string) => setOpen((o) => (o === slug ? null : slug));
  const opened = map.entries.find((e) => e.slug === open) ?? null;
  const add = (
    <button className="btn filled compact" onClick={() => setAdding(true)} disabled={adding} data-testid="map.add">
      <Plus size={16} aria-hidden /> Add screen
    </button>
  );
  return (
    <section className="stack" data-testid="map.entries">
      {map.entries.length > 0 && (
        <div className="map-toolbar">
          <div className="finder-search">
            <Search size={16} aria-hidden />
            <input
              type="search"
              placeholder="Search screens"
              aria-label="Search the map"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              data-testid="map.search"
            />
          </div>
          <Segmented<Shown>
            options={[
              { value: 'all', label: 'All', testId: 'map.filter.all' },
              { value: 'stale', label: 'Stale', testId: 'map.filter.stale' },
              { value: 'proposals', label: 'Proposals', testId: 'map.filter.proposals' },
            ]}
            value={shown}
            onChange={setShown}
            testId="map.filter"
          />
          <Segmented<View>
            options={[
              { value: 'tree', label: <><ListTree size={16} aria-hidden /> List</>, testId: 'map.view.tree' },
              { value: 'diagram', label: <><Workflow size={16} aria-hidden /> Diagram</>, testId: 'map.view.diagram' },
            ]}
            value={view}
            onChange={(v) => {
              setChosen(v);
              if (v === 'tree') onClearFlow();
            }}
            testId="map.view"
          />
          <span className="spacer" />
          {add}
        </div>
      )}
      {adding && (
        <Panel title="New screen" icon={Plus} testId="map.new">
          <EntryForm orgKey={orgKey} project={map.project} entry={null} entries={map.entries} onDone={() => setAdding(false)} />
        </Panel>
      )}
      {flow && (
        <p className="callout small" data-testid="map.flow-shown">
          <Route size={16} aria-hidden /> Showing <strong>{flow.title}</strong>
          <span className="spacer" />
          <button type="button" className="btn text compact" onClick={onClearFlow} data-testid="map.flow-clear">
            <X size={14} aria-hidden /> Stop showing it
          </button>
        </p>
      )}
      {map.entries.length === 0 ? (
        !adding && (
          <div className="map-empty">
            <EmptyState
              testId="map.empty"
              icon={MapIcon}
              title="Nothing on the map yet"
              text="Verify runs and surveys fill it as they walk the app, or add a screen yourself."
            />
            {add}
          </div>
        )
      ) : list.length === 0 ? (
        <p className="muted small">No screen matches.</p>
      ) : (
        groups.map((g) => (
          <Panel key={g.area} title={g.area} count={g.rows.length} flush testId={`map.area.${g.area}`}>
            {view === 'diagram' ? (
              <>
                <MapDiagram
                  entries={g.rows.map((r) => r.entry)}
                  all={map.entries}
                  flow={flow}
                  open={open}
                  onOpen={toggle}
                  testId={`map.diagram.${g.area}`}
                />
                {opened && g.rows.some((r) => r.entry.slug === opened.slug) && (
                  <EntryRow orgKey={orgKey} project={map.project} entry={opened} entries={map.entries} open onToggle={() => setOpen(null)} />
                )}
              </>
            ) : (
              g.rows.map((r) => (
                <EntryRow
                  key={r.entry.slug}
                  orgKey={orgKey}
                  project={map.project}
                  entry={r.entry}
                  entries={map.entries}
                  depth={r.depth}
                  open={open === r.entry.slug}
                  onToggle={() => toggle(r.entry.slug)}
                />
              ))
            )}
          </Panel>
        ))
      )}
      {view === 'diagram' && list.length > 0 && <MapLegend />}
    </section>
  );
}

function StatusTag({ entry: e, testId }: { entry: MapEntry; testId?: string }) {
  return e.status === 'stale' ? (
    <Tag tone="tertiary" icon={CircleAlert} title={e.statusReason ?? undefined} testId={testId}>
      Stale
    </Tag>
  ) : (
    <Tag tone="primary" icon={CircleCheck} testId={testId}>
      Seen
    </Tag>
  );
}

/** "2 days ago by AC-12", the item linked, or "by a survey". */
function LastSeen({ entry: e, testId }: { entry: MapEntry; testId?: string }) {
  if (!e.seen) {
    return (
      <span className="small muted" data-testid={testId}>
        No run has reached it yet
      </span>
    );
  }
  return (
    <span className="small muted" title={formatTime(e.seen.at)} data-testid={testId}>
      {formatAge(e.seen.at)} by{' '}
      {e.seen.item ? (
        <Link to={`/items/${encodeURIComponent(e.seen.item)}`}>{e.seen.item}</Link>
      ) : (
        'a survey'
      )}
    </span>
  );
}

function EntryRow({
  orgKey,
  project,
  entry: e,
  entries,
  depth = 0,
  open,
  onToggle,
}: {
  orgKey: string;
  project: string;
  entry: MapEntry;
  /** The whole map: an action's and a parent's slug read as that screen's title. */
  entries: MapEntry[];
  /** How many screens it lives inside, in the tree. */
  depth?: number;
  open: boolean;
  onToggle: () => void;
}) {
  const { step, where } = reachParts(e);
  const id = `map.entry.${e.slug}`;
  const staleActions = e.actions.filter((a) => a.status === 'stale').length;
  return (
    <div
      className={`map-entry${open ? ' open' : ''}${e.status === 'stale' ? ' stale' : ''}${depth > 0 ? ' nested' : ''}`}
      style={depth > 0 ? ({ '--depth': depth } as CSSProperties) : undefined}
      data-depth={depth}
      data-testid={id}
    >
      <div className="map-entry-row">
        {e.screenshot ? (
          <Screenshot orgKey={orgKey} project={project} entry={e} testId={`${id}.shot`} />
        ) : (
          <span className="map-shot-none" aria-hidden>
            <ImageOff size={16} />
          </span>
        )}
        <button type="button" className="map-entry-head" aria-expanded={open} onClick={onToggle} data-testid={`${id}.open`}>
          <span className="map-entry-title">
            <strong>{e.title}</strong>
            {e.kind !== 'page' && <Tag testId={`${id}.kind`}>{screenKindLabel(e.kind)}</Tag>}
          </span>
          {(step || where) && (
            <span className="small map-reach">
              {step}
              {step && where && ' · '}
              {where && <span className="mono">{where}</span>}
            </span>
          )}
          {e.status === 'stale' && e.statusReason && (
            <span className="small error-text" data-testid={`${id}.reason`}>
              {e.statusReason}
            </span>
          )}
        </button>
        <span className="map-entry-side">
          {e.status === 'stale' && <StatusTag entry={e} testId={`${id}.status`} />}
          {staleActions > 0 && (
            <Tag tone="tertiary" icon={CircleAlert} title="Actions no run found again" testId={`${id}.stale-actions`}>
              {staleActions} stale action{staleActions === 1 ? '' : 's'}
            </Tag>
          )}
          {e.proposals.length > 0 && (
            <Tag tone="error" filled testId={`${id}.proposals`}>
              {e.proposals.length} proposal{e.proposals.length === 1 ? '' : 's'}
            </Tag>
          )}
        </span>
        <ChevronDown size={18} aria-hidden className="map-entry-chevron" />
      </div>
      {open && <EntryDetail orgKey={orgKey} project={project} entry={e} entries={entries} />}
    </div>
  );
}

/**
 * An entry's screenshot as an object URL while it is shown, fetched the way every download is
 * (the session's cookie or token), and revoked when it goes or a newer picture replaces it.
 */
function useScreenshot(orgKey: string, project: string, e: MapEntry) {
  const session = useSession();
  const slug = e.slug;
  // The screenshot is the latest run's: a run that reached it again may have taken a new one.
  const stamp = e.screenshot ? `${e.screenshot.name}:${e.screenshot.bytes}:${e.seen?.at.getTime() ?? ''}` : null;
  const [shown, setShown] = useState<{ stamp: string | null; blob: Blob | null; url: string | null; failed: boolean }>({
    stamp: null,
    blob: null,
    url: null,
    failed: false,
  });
  useEffect(() => {
    if (stamp == null) return;
    let live = true;
    let url: string | null = null;
    session.request((api) => api.downloadMapScreenshot(orgKey, project, slug)).then(
      (d) => {
        if (!live) return;
        url = URL.createObjectURL(d.blob);
        setShown({ stamp, blob: d.blob, url, failed: false });
      },
      () => {
        if (live) setShown({ stamp, blob: null, url: null, failed: true });
      },
    );
    return () => {
      live = false;
      if (url) URL.revokeObjectURL(url);
    };
  }, [session, orgKey, project, slug, stamp]);
  return shown.stamp === stamp ? shown : { blob: null, url: null, failed: false };
}

/** The screen's picture as a thumbnail; a click opens it full size. */
function Screenshot({ orgKey, project, entry: e, testId }: { orgKey: string; project: string; entry: MapEntry; testId: string }) {
  const { blob, url, failed } = useScreenshot(orgKey, project, e);
  const dialog = useDialog();
  const toast = useToast();
  const name = e.screenshot?.name ?? `${e.slug}.png`;
  const view = () =>
    void dialog<void>((close) => (
      <div className="image-viewer" data-testid="map.viewer">
        <img src={url!} alt={`${e.title}: ${name}`} />
        <div className="dialog-actions">
          <span className="ellipsis spacer">{name}</span>
          <button className="btn text" onClick={() => blob && toast(deliverFile(name, blob))}>
            <Download size={16} aria-hidden /> Save
          </button>
          <button className="btn text" onClick={() => close()}>
            Close
          </button>
        </div>
      </div>
    ));
  return (
    <button type="button" className="thumbnail map-shot" title={name} disabled={!url} onClick={view} data-testid={testId}>
      {url ? (
        <img src={url} alt={`${e.title}: ${name}`} />
      ) : failed ? (
        <ImageOff size={20} className="error-icon" aria-label="Could not load the picture" />
      ) : (
        <Spinner size={18} />
      )}
    </button>
  );
}

// ---- One entry ----------------------------------------------------------------------------

/** The screen a slug names, as its title; the slug itself when the map has no such screen. */
function ScreenName({ slug, entries }: { slug: string; entries: MapEntry[] }) {
  const found = entries.find((x) => x.slug === slug);
  return found ? (
    <span title={slug}>{found.title}</span>
  ) : (
    <span className="mono" title="The map has no such screen">
      {slug}
    </span>
  );
}

/** Who saw what, as plain text for a tooltip: "EX-12's verify", "a survey". */
const runText = (item: string | null, survey: string | null) => (item ? `${item}’s verify` : survey ? 'a survey' : 'a run');

/** An entry's actions: each control, where it leads, whether it changes data, and what a run saw of it. */
function ActionList({ entry: e, entries, testId }: { entry: MapEntry; entries: MapEntry[]; testId: string }) {
  if (e.actions.length === 0) return <p className="small muted">No action yet.</p>;
  return (
    <ul className="plain map-actions" data-testid={testId}>
      {e.actions.map((a) => (
        <li
          key={a.label}
          className={a.status === 'stale' ? 'stale' : undefined}
          title={a.seen ? `Seen ${formatAge(a.seen.at)} by ${runText(a.seen.item, a.seen.survey)}` : 'No run has seen it yet'}
          data-testid={`${testId}.${a.label}`}
        >
          <span className="map-action-line">
            <strong>{a.label}</strong>
            {a.kind !== 'button' && <span className="chip static">{a.kind}</span>}
            {a.changesData && (
              <Tag tone="error" title="It saves, submits, deletes, approves or sends">
                changes data
              </Tag>
            )}
            {a.to || a.state ? (
              <span className="map-action-leads">
                <span aria-hidden>→ </span>
                <span className="visually-hidden">leads to </span>
                {a.to ? <ScreenName slug={a.to} entries={entries} /> : 'stays here'}
                {a.state && <span className="muted">: {a.state}</span>}
              </span>
            ) : (
              <span className="small muted" title="No run has taken it yet">
                not followed yet
              </span>
            )}
            {a.status === 'stale' && (
              <Tag tone="tertiary" icon={CircleAlert} title={a.statusReason ?? undefined}>
                Stale
              </Tag>
            )}
          </span>
          {a.condition && <span className="small muted">{a.condition}</span>}
          {a.status === 'stale' && a.statusReason && <span className="small error-text">{a.statusReason}</span>}
        </li>
      ))}
    </ul>
  );
}

/** A field's value as the detail shows it. */
function FieldValue({
  entry: e,
  field,
  entries,
}: {
  entry: MapEntry;
  field: (typeof detailFields)[number];
  entries: MapEntry[];
}) {
  switch (field) {
    case 'parent':
      return e.parent ? <ScreenName slug={e.parent} entries={entries} /> : <span className="muted">— a screen of its own</span>;
    case 'url':
      return e.url ? <span className="mono">{e.url}</span> : <span className="muted">—</span>;
    case 'menu':
      return e.menu.length > 0 ? <span>{joinMenu(e.menu)}</span> : <span className="muted">—</span>;
    case 'fields': {
      const values = e[field];
      return values.length > 0 ? (
        <span className="wrap tight">
          {values.map((v, i) => (
            <span key={`${v}-${i}`} className="chip static">
              {v}
            </span>
          ))}
        </span>
      ) : (
        <span className="muted">—</span>
      );
    }
    case 'shortcuts':
      return e.shortcuts.length > 0 ? (
        <ul className="plain map-list">
          {e.shortcuts.map((s, i) => (
            <li key={i}>
              <kbd>{s.keys}</kbd> {s.does}
            </li>
          ))}
        </ul>
      ) : (
        <span className="muted">—</span>
      );
    case 'api':
      return e.api.length > 0 ? (
        <ul className="plain map-list mono">
          {e.api.map((a, i) => (
            <li key={i}>
              {a.method} {a.path}
            </li>
          ))}
        </ul>
      ) : (
        <span className="muted">—</span>
      );
    default: {
      const v = e[field];
      return v ? <span>{v}</span> : <span className="muted">—</span>;
    }
  }
}

/** Who saw what, in words: "AC-12's verify", "a survey". */
function RunRef({ item, survey }: { item: string | null; survey: string | null }) {
  if (item) {
    return (
      <>
        <Link to={`/items/${encodeURIComponent(item)}`}>{item}</Link>’s verify
      </>
    );
  }
  return <>{survey ? 'a survey' : 'a run'}</>;
}

function EntryDetail({
  orgKey,
  project,
  entry: e,
  entries,
}: {
  orgKey: string;
  project: string;
  entry: MapEntry;
  entries: MapEntry[];
}) {
  const session = useSession();
  const dialog = useDialog();
  const toast = useToast();
  const saved = useEntrySaved(orgKey, project);
  const refresh = useRefreshMap(orgKey, project);
  const queries = useQueryClient();
  const { busy, run } = useBusy();
  const [editing, setEditing] = useState(false);
  const [history, setHistory] = useState(false);
  const id = `map.detail.${e.slug}`;

  const mark = async (status: 'seen' | 'stale') => {
    let reason: string | undefined;
    if (status === 'stale') {
      reason = await dialog<string>((close) => (
        <ReasonDialog
          title={`Mark ${e.title} stale`}
          hint="What no longer matches: the menu moved, the screen is gone…"
          action="Mark stale"
          close={close}
        />
      ));
      if (!reason) return;
    }
    await run(async () => {
      saved(await session.request((api) => api.markMapEntry(orgKey, project, e.slug, status, reason)));
      toast(status === 'stale' ? 'Marked stale.' : 'Marked seen.');
    });
  };
  const decide = (p: MapProposal, accept: boolean) =>
    run(async () => {
      saved(
        await session.request((api) =>
          accept
            ? api.acceptMapProposal(orgKey, project, e.slug, p.field)
            : api.dismissMapProposal(orgKey, project, e.slug, p.field),
        ),
      );
      toast(accept ? `The run’s ${mapFieldLabel(p.field).toLowerCase()} is the entry’s now.` : 'Dismissed: yours stays.');
    });
  const remove = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title={`Delete ${e.title}?`}
        body="It leaves the map; its last content stays in its history. The screens that live in it stand on their own, and an action that led to it leads nowhere. A run that reaches it again adds it anew."
        action="Delete"
        close={close}
        testId="map.delete.confirm"
      />
    ));
    if (!ok) return;
    await run(async () => {
      await session.request((api) => api.deleteMapEntry(orgKey, project, e.slug));
      queries.setQueryData<FeatureMap>(featureMapKey(orgKey, project), (m) =>
        m ? { ...m, entries: m.entries.filter((x) => x.slug !== e.slug) } : m,
      );
      refresh();
      toast('Deleted.');
    });
  };

  if (editing) {
    return (
      <div className="map-detail" data-testid={id}>
        <EntryForm orgKey={orgKey} project={project} entry={e} entries={entries} onDone={() => setEditing(false)} />
      </div>
    );
  }
  const shown = detailFields.filter((f) => hasValue(e, f));
  return (
    <div className="map-detail stack" data-testid={id}>
      <ProposalList
        proposals={e.proposals}
        label={mapFieldLabel}
        yours={(p) => fieldText(p.field, (e as unknown as Record<string, unknown>)[p.field])}
        verb="Seen"
        busy={busy}
        onDecide={(p, accept) => void decide(p, accept)}
        testId={`${id}.proposals`}
        itemTestId={(p) => `map.proposal.${e.slug}.${p.field}`}
      />
      {e.summary && (
        <p className="map-summary" data-testid={`${id}.field.summary`}>
          {e.summary}
        </p>
      )}
      <div className="stack tight">
        <h4 className="map-subhead">
          Actions <span className="panel-count">{e.actions.length}</span>
        </h4>
        <ActionList entry={e} entries={entries} testId={`map.actions.${e.slug}`} />
      </div>
      {shown.length > 0 && (
        <dl className="map-facts" data-testid={`${id}.fields`}>
          {shown.map((f) => (
            <div key={f} className="map-fact" data-testid={`${id}.field.${f}`}>
              <dt>{mapFieldLabel(f)}</dt>
              <dd>
                <FieldValue entry={e} field={f} entries={entries} />
              </dd>
            </div>
          ))}
        </dl>
      )}
      <p className="small muted map-meta">
        <span className="mono">{e.slug}</span> · <LastSeen entry={e} testId={`${id}.seen`} />
        {e.editedBy && ` · edited by ${e.editedBy}${e.editedAt ? ` ${formatAge(e.editedAt)}` : ''}`}
        {e.staffFields.length > 0 && (
          <span data-testid={`${id}.staff`} title="A run proposes instead of overwriting these">
            {' '}
            · staff’s: {e.staffFields.map((f) => mapFieldLabel(f).toLowerCase()).join(', ')}
          </span>
        )}
        <span title={`Updated ${formatTime(e.updatedAt)}, added ${formatTime(e.createdAt)}`}> · version {e.version}</span>
      </p>
      <div className="wrap map-buttons">
        <button className="btn outlined compact" disabled={busy} onClick={() => setEditing(true)} data-testid={`${id}.edit`}>
          <Pencil size={16} aria-hidden /> Edit
        </button>
        {e.status === 'stale' ? (
          <button className="btn outlined compact" disabled={busy} onClick={() => void mark('seen')} data-testid={`${id}.mark-seen`}>
            <CircleCheck size={16} aria-hidden /> Mark seen
          </button>
        ) : (
          <button className="btn text compact" disabled={busy} onClick={() => void mark('stale')} data-testid={`${id}.mark-stale`}>
            <CircleAlert size={16} aria-hidden /> Mark stale
          </button>
        )}
        <button className="btn text compact" aria-expanded={history} onClick={() => setHistory((h) => !h)} data-testid={`${id}.history`}>
          <History size={16} aria-hidden /> History
        </button>
        <span className="spacer" />
        <IconButton icon={Trash} label="Delete" onClick={() => void remove()} testId={`${id}.delete`} />
      </div>
      {history && <MapHistory orgKey={orgKey} project={project} of="entry" slug={e.slug} />}
    </div>
  );
}

/** The fields an entry's detail lists, when they hold something; the rest are on its row or its group. */
const detailFields = ['parent', 'step', 'url', 'menu', 'fields', 'shortcuts', 'api', 'notes'] as const;

const hasValue = (e: MapEntry, f: (typeof detailFields)[number]) => {
  const v = e[f];
  return Array.isArray(v) ? v.length > 0 : !!v;
};

/** What runs saw otherwise than staff wrote: each field as yours → the run's, to accept or dismiss. */
function ProposalList({
  proposals,
  label,
  yours,
  verb,
  busy,
  onDecide,
  testId,
  itemTestId,
}: {
  proposals: MapProposal[];
  label: (field: string) => string;
  yours: (p: MapProposal) => string;
  /** "Seen" of an entry, "Walked" of a flow. */
  verb: string;
  busy: boolean;
  onDecide: (p: MapProposal, accept: boolean) => void;
  testId: string;
  itemTestId: (p: MapProposal) => string;
}) {
  if (proposals.length === 0) return null;
  return (
    <section className="map-proposals" data-testid={testId}>
      {proposals.map((p) => {
        const pid = itemTestId(p);
        return (
          <div key={p.field} className="map-proposal" data-testid={pid}>
            <div className="map-proposal-body">
              <span className="small muted">
                <strong className="map-proposal-field">{label(p.field)}</strong> · {verb} by <RunRef item={p.item} survey={p.survey} /> ·{' '}
                {formatAge(p.at)}
              </span>
              <span className="map-proposal-change">
                <span className="map-was" title="Yours">
                  <span className="visually-hidden">Yours: </span>
                  {yours(p)}
                </span>
                <span aria-hidden> → </span>
                <span className="visually-hidden">, the run’s: </span>
                <strong data-testid={`${pid}.value`}>{fieldText(p.field, p.value)}</strong>
              </span>
            </div>
            <div className="wrap tight">
              <button className="btn filled compact" disabled={busy} onClick={() => onDecide(p, true)} data-testid={`${pid}.accept`}>
                <Check size={16} aria-hidden /> Accept
              </button>
              <button className="btn text compact" disabled={busy} onClick={() => onDecide(p, false)} data-testid={`${pid}.dismiss`}>
                <X size={16} aria-hidden /> Dismiss
              </button>
            </div>
          </div>
        );
      })}
    </section>
  );
}

const changeLabels: Record<string, string> = {
  created: 'Added',
  updated: 'Updated by a run',
  seen: 'Seen',
  stale: 'Not reached',
  proposed: 'Proposed',
  edited: 'Edited',
  accepted: 'Proposal accepted',
  dismissed: 'Proposal dismissed',
  marked: 'Marked',
  deleted: 'Deleted',
};

/** Who made a change: the staff member, the item's verify, or a survey. */
function ChangeBy({ change: c }: { change: MapChange }) {
  if (c.by) return <>{c.by}</>;
  if (c.item || c.survey) return <RunRef item={c.item} survey={c.survey} />;
  return <>the board</>;
}

/** An entry's or a flow's changes, newest first: when, what, who or which run, and what it set. */
function MapHistory({ orgKey, project, of, slug }: { orgKey: string; project: string; of: 'entry' | 'flow'; slug: string }) {
  const session = useSession();
  const changes = useQuery({
    queryKey: changesKey(orgKey, project, of, slug),
    queryFn: () =>
      session.request((api) => api.listMapChanges(orgKey, project, of === 'entry' ? slug : null, of === 'flow' ? slug : null)),
  });
  return (
    <div className="map-history" data-testid={`map.history.${slug}`}>
      <QueryView query={changes}>
        {(list) =>
          list.length === 0 ? (
            <p className="small muted">No change yet.</p>
          ) : (
            <ul className="plain stack tight">
              {list.map((c) => {
                const set = Object.entries(c.fields);
                return (
                  <li key={c.id} className="map-change" data-testid={`map.change.${c.id}`}>
                    <span className="small">
                      <strong>{changeLabels[c.kind] ?? c.kind}</strong> · <ChangeBy change={c} /> ·{' '}
                      <span className="muted" title={formatTime(c.at)}>
                        {formatAge(c.at)}
                      </span>{' '}
                      <span className="muted">· version {c.version}</span>
                    </span>
                    {set.length > 0 && (
                      <span className="small muted map-change-set">
                        {set.map(([f, v]) => `${mapFieldLabel(f)}: ${fieldText(f, v)}`).join(' · ')}
                      </span>
                    )}
                  </li>
                );
              })}
            </ul>
          )
        }
      </QueryView>
    </div>
  );
}

/** An entry as a form: a new one with its slug, or an edit that sends only what changed. */
function EntryForm({
  orgKey,
  project,
  entry,
  entries,
  onDone,
}: {
  orgKey: string;
  project: string;
  entry: MapEntry | null;
  /** The map's entries: the screens this one may live in. */
  entries: MapEntry[];
  onDone: () => void;
}) {
  const session = useSession();
  const toast = useToast();
  const saved = useEntrySaved(orgKey, project);
  const { busy, run } = useBusy();
  const [slug, setSlug] = useState('');
  const [text, setText] = useState<EntryText>(() => textOf(entry ? entryValues(entry) : emptyEntryValues));
  const [problems, setProblems] = useState<string[]>([]);
  const set = (field: keyof EntryText) => (v: string) => setText((t) => ({ ...t, [field]: v }));
  const id = entry ? `entry.${entry.slug}` : 'entry';

  const save = () => {
    const { values, problems: found } = readText(text);
    const target = entry?.slug ?? slug.trim();
    if (!entry && !isEntrySlug(target)) found.unshift('A slug is lower-case letters, digits and -, such as invoice-list.');
    if (!values.title) found.unshift('A title is required.');
    setProblems(found);
    if (found.length > 0) return;
    const edit = entryEdit(entry, values);
    if (Object.keys(edit).length === 0) {
      toast('Nothing changed.');
      onDone();
      return;
    }
    // A 422 lists every problem in the dialog useBusy opens.
    void run(async () => {
      saved(await session.request((api) => api.putMapEntry(orgKey, project, target, edit)));
      toast(entry ? 'Saved: what you changed is yours now.' : 'Added.');
      onDone();
    });
  };

  return (
    <div className="stack map-form" data-testid={`${id}.form`}>
      <FormGrid>
        {entry ? (
          <Field label="Slug" value={entry.slug} onChange={() => {}} helper="It cannot change." mono />
        ) : (
          <Field
            label="Slug"
            value={slug}
            onChange={(v) => setSlug(v.toLowerCase())}
            hint="invoice-list"
            helper="Lower-case letters, digits and -."
            testId="entry.slug"
          />
        )}
        <Field label="Title" value={text.title} onChange={set('title')} hint="Invoices" testId="entry.title" />
        <SelectField
          label="Kind"
          value={text.kind}
          onChange={set('kind')}
          options={screenKinds.map((k) => ({ value: k, label: screenKindLabel(k) }))}
          testId="entry.kind"
        />
        <Field label="Area" value={text.area} onChange={set('area')} hint="Accounting" testId="entry.area" />
        <SelectField
          label="Inside"
          value={text.parent}
          onChange={set('parent')}
          options={[
            { value: '', label: 'A screen of its own' },
            ...entries.filter((x) => x.slug !== entry?.slug).map((x) => ({ value: x.slug, label: `${x.title} (${x.slug})` })),
          ]}
          testId="entry.parent"
        />
        {text.parent && (
          <Field
            label="Step from there"
            value={text.step}
            onChange={set('step')}
            hint="click the “Ticket” tile"
            helper="How a person reaches it from the screen it lives in."
            testId="entry.step"
          />
        )}
        <Field
          label="Address"
          value={text.url}
          onChange={set('url')}
          hint="/accounting/invoices"
          helper="A path from the app’s base address."
          mono
          testId="entry.url"
        />
      </FormGrid>
      <Field
        label="Menu"
        value={text.menu}
        onChange={set('menu')}
        hint="Accounting › Invoices"
        helper="The labels clicked, as A › B."
        multiline
        rows={2}
        testId="entry.menu"
      />
      <Field label="What it shows" value={text.summary} onChange={set('summary')} multiline rows={2} testId="entry.summary" />
      <Field label="Notes" value={text.notes} onChange={set('notes')} multiline rows={2} testId="entry.notes" />
      <FormGrid>
        <Field label="Fields" value={text.fields} onChange={set('fields')} helper="One label per line." multiline rows={4} testId="entry.fields" />
        <Field
          label="Actions"
          value={text.actions}
          onChange={set('actions')}
          hint="Save as Draft ! → invoice: saved as a draft"
          helper={`One per line: Label [kind] ! → screen-slug: state | condition. Only the label is needed; ! changes data. Kinds: ${actionKinds.join(', ')}.`}
          multiline
          rows={5}
          testId="entry.actions"
        />
        <Field
          label="Shortcuts"
          value={text.shortcuts}
          onChange={set('shortcuts')}
          hint="Ctrl+S — saves"
          helper="One per line: keys — what they do."
          multiline
          rows={3}
          mono
          testId="entry.shortcuts"
        />
        <Field
          label="API calls"
          value={text.api}
          onChange={set('api')}
          hint="GET /api/invoices"
          helper="One per line: METHOD /path."
          multiline
          rows={3}
          mono
          testId="entry.api"
        />
      </FormGrid>
      {problems.length > 0 && (
        <ul className="error-text" role="alert" data-testid="entry.problems">
          {problems.map((p) => (
            <li key={p}>{p}</li>
          ))}
        </ul>
      )}
      <div className="form-actions">
        <button className="btn filled" disabled={busy} onClick={save} data-testid="entry.save">
          <Save size={18} aria-hidden /> {entry ? 'Save' : 'Add entry'}
        </button>
        <button className="btn text" disabled={busy} onClick={onDone} data-testid="entry.cancel">
          Cancel
        </button>
      </div>
    </div>
  );
}

// ---- Flows -----------------------------------------------------------------------

/** The flows: named paths through the map's actions. A verify records the one it walked; staff name, edit and delete them. */
function FlowsPanel({
  orgKey,
  map,
  shown,
  onShow,
}: {
  orgKey: string;
  map: FeatureMap;
  /** The flow shown on the diagram. */
  shown: string | null;
  onShow: (slug: string | null) => void;
}) {
  const [adding, setAdding] = useState(false);
  const [open, setOpen] = useState<string | null>(null);
  return (
    <section className="stack" data-testid="map.flows">
      <div className="map-toolbar">
        <span className="small muted">Named paths through the screens’ actions, such as “Issue an invoice”.</span>
        <span className="spacer" />
        <button className="btn filled compact" disabled={adding} onClick={() => setAdding(true)} data-testid="flow.add">
          <Plus size={16} aria-hidden /> Add flow
        </button>
      </div>
      {adding && (
        <Panel title="New flow" icon={Plus} testId="flow.new">
          <FlowForm orgKey={orgKey} project={map.project} flow={null} onDone={() => setAdding(false)} />
        </Panel>
      )}
      {map.flows.length === 0 ? (
        !adding && (
          <EmptyState
            testId="flow.none"
            icon={Route}
            title="No flow yet"
            text="A verify run records the flow it walked; you can write one too."
          />
        )
      ) : (
        <div className="panel">
          {map.flows.map((f) => (
            <FlowRow
              key={f.slug}
              orgKey={orgKey}
              project={map.project}
              flow={f}
              entries={map.entries}
              open={open === f.slug}
              onToggle={() => setOpen((o) => (o === f.slug ? null : f.slug))}
              shown={shown === f.slug}
              onShow={() => onShow(shown === f.slug ? null : f.slug)}
            />
          ))}
        </div>
      )}
    </section>
  );
}

function FlowRow({
  orgKey,
  project,
  flow: f,
  entries,
  open,
  onToggle,
  shown,
  onShow,
}: {
  orgKey: string;
  project: string;
  flow: MapFlow;
  entries: MapEntry[];
  open: boolean;
  onToggle: () => void;
  shown: boolean;
  onShow: () => void;
}) {
  const session = useSession();
  const dialog = useDialog();
  const toast = useToast();
  const saved = useFlowSaved(orgKey, project);
  const refresh = useRefreshMap(orgKey, project);
  const queries = useQueryClient();
  const { busy, run } = useBusy();
  const [editing, setEditing] = useState(false);
  const [history, setHistory] = useState(false);
  const id = `flow.${f.slug}`;
  const staleSteps = f.steps.filter((s) => s.stale).length;

  const decide = (p: MapProposal, accept: boolean) =>
    run(async () => {
      saved(
        await session.request((api) =>
          accept ? api.acceptFlowProposal(orgKey, project, f.slug, p.field) : api.dismissFlowProposal(orgKey, project, f.slug, p.field),
        ),
      );
      toast(accept ? `The run’s ${p.field} is the flow’s now.` : 'Dismissed: yours stays.');
    });
  const remove = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title={`Delete ${f.title}?`}
        body="The flow leaves the map; its screens and their actions stay. Its last content stays in the map's history."
        action="Delete"
        close={close}
        testId="flow.delete.confirm"
      />
    ));
    if (!ok) return;
    await run(async () => {
      await session.request((api) => api.deleteMapFlow(orgKey, project, f.slug));
      queries.setQueryData<FeatureMap>(featureMapKey(orgKey, project), (m) =>
        m ? { ...m, flows: m.flows.filter((x) => x.slug !== f.slug) } : m,
      );
      refresh();
      toast('Deleted.');
    });
  };

  return (
    <div className={`map-entry${open ? ' open' : ''}${f.status === 'stale' ? ' stale' : ''}`} data-testid={id}>
      <div className="map-entry-row">
        <span className="map-flow-icon" aria-hidden>
          <Route size={16} />
        </span>
        <button type="button" className="map-entry-head" aria-expanded={open} onClick={onToggle} data-testid={`${id}.open`}>
          <span className="map-entry-title">
            <strong>{f.title}</strong>
          </span>
          {f.summary && <span className="small map-reach">{f.summary}</span>}
        </button>
        <span className="map-entry-side">
          <Tag testId={`${id}.steps`}>
            {f.steps.length} step{f.steps.length === 1 ? '' : 's'}
          </Tag>
          {staleSteps > 0 && (
            <Tag tone="tertiary" icon={CircleAlert} testId={`${id}.stale`}>
              {staleSteps} stale
            </Tag>
          )}
          {f.proposals.length > 0 && (
            <Tag tone="error" filled testId={`${id}.proposals`}>
              {f.proposals.length} proposal{f.proposals.length === 1 ? '' : 's'}
            </Tag>
          )}
        </span>
        <ChevronDown size={18} aria-hidden className="map-entry-chevron" />
      </div>
      {open &&
        (editing ? (
          <div className="map-detail" data-testid={`${id}.detail`}>
            <FlowForm orgKey={orgKey} project={project} flow={f} onDone={() => setEditing(false)} />
          </div>
        ) : (
          <div className="map-detail stack" data-testid={`${id}.detail`}>
            <ProposalList
              proposals={f.proposals}
              label={humanField}
              yours={(p) => fieldText(p.field, p.field === 'steps' ? f.steps.map(flowStepEdit) : p.field === 'title' ? f.title : f.summary)}
              verb="Walked"
              busy={busy}
              onDecide={(p, accept) => void decide(p, accept)}
              testId={`${id}.proposed`}
              itemTestId={(p) => `flow.proposal.${f.slug}.${p.field}`}
            />
            <ol className="map-steps" data-testid={`${id}.list`}>
              {f.steps.map((s, i) => (
                <li key={i} className={s.stale ? 'stale' : undefined} data-testid={`${id}.step.${i + 1}`}>
                  <span className="map-step-number" aria-hidden>
                    {i + 1}
                  </span>
                  <span className="map-step-body">
                    <span className="map-action-line">
                      <span className="muted">
                        {s.entryTitle ? <span title={s.entry}>{s.entryTitle}</span> : <span className="mono">{s.entry}</span>}
                      </span>
                      {s.action && (
                        <>
                          <span className="muted" aria-hidden>
                            ›
                          </span>
                          <strong>{s.action}</strong>
                          {s.kind && s.kind !== 'button' && <span className="chip static">{s.kind}</span>}
                          {s.changesData && (
                            <Tag tone="error" title="It saves, submits, deletes, approves or sends">
                              changes data
                            </Tag>
                          )}
                          {(s.to || s.state) && (
                            <span className="map-action-leads">
                              <span aria-hidden>→ </span>
                              <span className="visually-hidden">leads to </span>
                              {s.to ? <ScreenName slug={s.to} entries={entries} /> : 'stays here'}
                              {s.state && <span className="muted">: {s.state}</span>}
                            </span>
                          )}
                        </>
                      )}
                      {!s.action && s.note && <span>{s.note}</span>}
                      {s.stale && (
                        <Tag tone="tertiary" icon={CircleAlert}>
                          Stale
                        </Tag>
                      )}
                    </span>
                    {s.action && s.note && <span className="small muted">{s.note}</span>}
                    {s.stale && <span className="small error-text">{s.stale}</span>}
                  </span>
                </li>
              ))}
            </ol>
            <p className="small muted map-meta" data-testid={`${id}.walked`}>
              {f.walked ? (
                <>
                  Walked {formatAge(f.walked.at)}
                  {f.walked.item && (
                    <>
                      {' '}
                      for <Link to={`/items/${encodeURIComponent(f.walked.item)}`}>{f.walked.item}</Link>
                    </>
                  )}
                </>
              ) : (
                'No run has walked it yet'
              )}
              {f.editedBy && ` · edited by ${f.editedBy}${f.editedAt ? ` ${formatAge(f.editedAt)}` : ''}`}
              {f.staffFields.length > 0 && (
                <span data-testid={`${id}.staff`} title="A run proposes instead of overwriting these">
                  {' '}
                  · staff’s: {f.staffFields.join(', ')}
                </span>
              )}
              <span title={`Updated ${formatTime(f.updatedAt)}, added ${formatTime(f.createdAt)}`}> · version {f.version}</span>
            </p>
            <div className="wrap map-buttons">
              <button className="btn tonal compact" aria-pressed={shown} onClick={onShow} data-testid={`${id}.show`}>
                <Workflow size={16} aria-hidden /> {shown ? 'Stop showing on the diagram' : 'Show on the diagram'}
              </button>
              <button className="btn outlined compact" disabled={busy} onClick={() => setEditing(true)} data-testid={`${id}.edit`}>
                <Pencil size={16} aria-hidden /> Edit
              </button>
              <button className="btn text compact" aria-expanded={history} onClick={() => setHistory((h) => !h)} data-testid={`${id}.history`}>
                <History size={16} aria-hidden /> History
              </button>
              <span className="spacer" />
              <IconButton icon={Trash} label="Delete" onClick={() => void remove()} testId={`${id}.delete`} />
            </div>
            {history && <MapHistory orgKey={orgKey} project={project} of="flow" slug={f.slug} />}
          </div>
        ))}
    </div>
  );
}

const humanField = (field: string) => field.charAt(0).toUpperCase() + field.slice(1);

/** A flow as a form: a new one with its slug, or an edit that sends only what changed. */
function FlowForm({ orgKey, project, flow, onDone }: { orgKey: string; project: string; flow: MapFlow | null; onDone: () => void }) {
  const session = useSession();
  const toast = useToast();
  const saved = useFlowSaved(orgKey, project);
  const { busy, run } = useBusy();
  const before = {
    title: flow?.title ?? '',
    summary: flow?.summary ?? '',
    steps: (flow?.steps ?? []).map(flowStepEdit).map(stepLine).join('\n'),
  };
  const [slug, setSlug] = useState('');
  const [text, setText] = useState(before);
  const [problems, setProblems] = useState<string[]>([]);
  const set = (field: keyof typeof before) => (v: string) => setText((t) => ({ ...t, [field]: v }));

  const save = () => {
    const { steps, problems: found } = readSteps(text.steps);
    const target = flow?.slug ?? slug.trim();
    if (steps.length === 0 && found.length === 0) found.unshift('A flow needs at least one step.');
    if (!flow && !isEntrySlug(target)) found.unshift('A slug is lower-case letters, digits and -, such as issue-a-ticket-invoice.');
    if (!text.title.trim()) found.unshift('A title is required.');
    setProblems(found);
    if (found.length > 0) return;
    // Only what changed: each field sent that changes becomes staff's.
    const edit: FlowEdit = {};
    if (text.title.trim() !== before.title) edit.title = text.title.trim();
    if (text.summary.trim() !== before.summary) edit.summary = text.summary.trim();
    if (steps.map(stepLine).join('\n') !== before.steps) edit.steps = steps;
    if (Object.keys(edit).length === 0) {
      toast('Nothing changed.');
      onDone();
      return;
    }
    // A 422 lists every problem in the dialog useBusy opens.
    void run(async () => {
      saved(await session.request((api) => api.putMapFlow(orgKey, project, target, edit)));
      toast(flow ? 'Saved: what you changed is yours now.' : 'Added.');
      onDone();
    });
  };

  return (
    <div className="stack map-form" data-testid={flow ? `flow.${flow.slug}.form` : 'flow.form'}>
      <FormGrid>
        {flow ? (
          <Field label="Slug" value={flow.slug} onChange={() => {}} helper="It cannot change." mono />
        ) : (
          <Field
            label="Slug"
            value={slug}
            onChange={(v) => setSlug(v.toLowerCase())}
            hint="issue-a-ticket-invoice"
            helper="Lower-case letters, digits and -."
            testId="flow.slug"
          />
        )}
        <Field label="Title" value={text.title} onChange={set('title')} hint="Issue a ticket invoice" testId="flow.title" />
      </FormGrid>
      <Field label="What it does" value={text.summary} onChange={set('summary')} multiline rows={2} testId="flow.summary" />
      <Field
        label="Steps"
        value={text.steps}
        onChange={set('steps')}
        hint={'invoices: + Travel Invoice\ninvoices-new: | Choose a Branch\ninvoices-new: Ticket'}
        helper="One per line: screen-slug: Action label | note. A step with no action: screen-slug: | what is done."
        multiline
        rows={7}
        mono
        testId="flow.steps"
      />
      {problems.length > 0 && (
        <ul className="error-text" role="alert" data-testid="flow.problems">
          {problems.map((p) => (
            <li key={p}>{p}</li>
          ))}
        </ul>
      )}
      <div className="form-actions">
        <button className="btn filled" disabled={busy} onClick={save} data-testid="flow.save">
          <Save size={18} aria-hidden /> {flow ? 'Save' : 'Add flow'}
        </button>
        <button className="btn text" disabled={busy} onClick={onDone} data-testid="flow.cancel">
          Cancel
        </button>
      </div>
    </div>
  );
}
