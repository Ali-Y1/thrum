import { type Json, bool, intOrNull, isObj, list, obj, objOrNull, str, strings, strOrNull, time, timeOrNull } from './decode';
import { microsToUsdText, usdToMicros } from './chat';
import { decodeUser, type Space, spaceOrNull, type User } from './identity';
import { humanize, lifecycleStates, stationKinds } from './lifecycle';
import { type Budget } from './stations';

// ---- Orgs -------------------------------------------------------------------

export interface Org {
  key: string;
  name: string;
  /** `reporter`, `tester` or `staff` (an admin acts as staff). */
  role: string;
  /** 0 means no cap. */
  monthlyCapUsdMicros: number;
  /** Staff only. */
  spentThisMonthUsdMicros: number | null;
  /** How many days a closed item stays on the board: the org's window or the board's default. */
  closedDays: number;
}

export const decodeOrg = (j: Json): Org => ({
  key: str(j, 'key', 'Org'),
  name: str(j, 'name', 'Org'),
  role: str(j, 'role', 'Org'),
  monthlyCapUsdMicros: intOrNull(j, 'monthly_cap_usd_micros') ?? 0,
  spentThisMonthUsdMicros: intOrNull(j, 'spent_this_month_usd_micros'),
  closedDays: intOrNull(j, 'closed_days') ?? defaultClosedDays,
});

/** The board's window for closed items when it sends none. */
export const defaultClosedDays = 14;

export interface OrgDetail extends Org {
  workflow: Workflow | null;
  /** The `workflow/v2` document as the server sent it, for edits that keep every field. */
  workflowJson: Json | null;
  /** How long the triage conversation waits for a person; null: the board's default. */
  triageIdleSeconds: number | null;
  /** The board's default: its host's `THRUM_CHAT_IDLE_SECONDS`. */
  triageIdleDefaultSeconds: number;
  /** How many days a closed item stays on the board; null: the board's default. */
  closedDaysOwn: number | null;
  /** The board's default: its host's `THRUM_BOARD_CLOSED_DAYS`. */
  closedDaysDefault: number;
  /** Where jobs labelled `github` start (staff only); null: none, they wait for a runner. */
  dispatch: Dispatch | null;
}

/** A GitHub Actions workflow the board starts for jobs labelled `github`, with input `job_id`. */
export interface Dispatch {
  /** `owner/name`. */
  repo: string;
  workflow: string;
  ref: string;
  /** The GitHub token's name: an org secret, else the board host's variable. */
  tokenEnv: string;
}

export const decodeDispatch = (j: Json): Dispatch => ({
  repo: str(j, 'repo', 'Dispatch'),
  workflow: str(j, 'workflow', 'Dispatch'),
  ref: str(j, 'ref', 'Dispatch'),
  tokenEnv: str(j, 'token_env', 'Dispatch'),
});

export const decodeOrgDetail = (j: Json): OrgDetail => {
  const wf = objOrNull(j, 'workflow');
  return {
    ...decodeOrg(j),
    workflow: wf ? decodeWorkflow(wf) : null,
    workflowJson: wf,
    triageIdleSeconds: intOrNull(j, 'triage_idle_seconds'),
    triageIdleDefaultSeconds: intOrNull(j, 'triage_idle_default_seconds') ?? 600,
    closedDaysOwn: intOrNull(j, 'closed_days_own'),
    closedDaysDefault: intOrNull(j, 'closed_days_default') ?? defaultClosedDays,
    dispatch: (() => {
      const d = objOrNull(j, 'dispatch');
      return d ? decodeDispatch(d) : null;
    })(),
  };
};

export interface StationStep {
  station: string;
  runnerLabels: string[];
  /** The model the station runs; the runner's default when null. */
  model: string | null;
  /** `low`, `medium`, `high`, `xhigh` or `max`; the runner's default when null. */
  effort: string | null;
}

const decodeStationStep = (j: Json): StationStep => ({
  station: str(j, 'station', 'StationStep'),
  runnerLabels: strings(j, 'runner_labels'),
  model: strOrNull(j, 'model'),
  effort: strOrNull(j, 'effort'),
});

/** One move between two columns in a workflow. */
export interface WorkflowMove {
  from: string;
  to: string;
  movedBy: string[];
  /** Stations whose latest artifact must have passed first. */
  requires: string[];
  /** A person making it says why. */
  reason: boolean;
}

/** The parts of a `workflow/v2` document the app shows (read-only). */
export interface Workflow {
  filedBy: string[];
  /** Column → its stations, in run order. */
  stations: Record<string, StationStep[]>;
  moves: WorkflowMove[];
}

export const decodeWorkflow = (j: Json): Workflow => {
  const intake = objOrNull(j, 'intake') ?? {};
  const columns = objOrNull(j, 'stations') ?? {};
  const stations: Record<string, StationStep[]> = {};
  for (const c of lifecycleStates) {
    if (Array.isArray(columns[c])) stations[c] = list(columns, c, decodeStationStep);
  }
  return {
    filedBy: strings(intake, 'filed_by'),
    stations,
    moves: list(j, 'moves', (m) => ({
      from: str(m, 'from', 'Move'),
      to: str(m, 'to', 'Move'),
      movedBy: strings(m, 'moved_by'),
      requires: strings(m, 'requires'),
      reason: bool(m, 'reason'),
    })),
  };
};

export const stationsIn = (w: Workflow, column: string): StationStep[] => w.stations[column] ?? [];

/** Each station of [workflow] once, in life-cycle order, with the model and effort it names. */
export function stationsOf(workflow: Workflow): StationStep[] {
  const seen = new Map<string, StationStep>();
  for (const steps of Object.values(workflow.stations)) {
    for (const s of steps) if (!seen.has(s.station)) seen.set(s.station, s);
  }
  return stationKinds.flatMap((k) => (seen.has(k) ? [seen.get(k)!] : []));
}

/**
 * [workflow] with every step of [station] (in whichever column runs it) set to run
 * [model] at [effort]; null leaves the runner's default. The input is not changed.
 */
export function withStationThinking(
  workflow: Json,
  station: string,
  model: string | null,
  effort: string | null,
): Json {
  const copy = structuredClone(workflow);
  const columns = copy['stations'];
  if (!isObj(columns)) return copy;
  for (const steps of Object.values(columns)) {
    if (!Array.isArray(steps)) continue;
    for (const step of steps) {
      if (!isObj(step) || step['station'] !== station) continue;
      const m = model?.trim();
      if (m) step['model'] = m;
      else delete step['model'];
      if (effort == null) delete step['effort'];
      else step['effort'] = effort;
    }
  }
  return copy;
}

/** What staff change of a station's budget for one run; a part left out keeps its value. */
export interface BudgetChange {
  /** 0: no dollar ceiling. */
  usdMicros?: number;
  seconds?: number;
  tokens?: number;
}

/**
 * [workflow] with the budget of every step of [station] changed as [change] names; the rest
 * of the step and of the workflow stays as it was. The input is not changed.
 */
export function withStationBudget(workflow: Json, station: string, change: BudgetChange): Json {
  const copy = structuredClone(workflow);
  const columns = copy['stations'];
  if (!isObj(columns)) return copy;
  for (const steps of Object.values(columns)) {
    if (!Array.isArray(steps)) continue;
    for (const step of steps) {
      if (!isObj(step) || step['station'] !== station) continue;
      const budget = isObj(step['budget']) ? step['budget'] : {};
      if (change.usdMicros != null) budget['usd_micros'] = change.usdMicros;
      if (change.seconds != null) budget['seconds'] = change.seconds;
      if (change.tokens != null) budget['tokens'] = change.tokens;
      step['budget'] = budget;
    }
  }
  return copy;
}

/** A budget as its form shows it: dollars, minutes and tokens as text. */
export interface BudgetText {
  usd: string;
  minutes: string;
  tokens: string;
}

/** Seconds as the minutes a field shows: `30`, or `1.5` for a budget that is no whole minute. */
const minutesText = (seconds: number): string =>
  seconds % 60 === 0 ? String(seconds / 60) : String(Math.round((seconds / 60) * 100) / 100);

export const budgetText = (b: Budget): BudgetText => ({
  usd: microsToUsdText(b.usdMicros),
  minutes: minutesText(b.seconds),
  tokens: String(b.tokens),
});

/** A whole number of at least 1, digits only (spaces, `_` and `,` between them allowed); else null. */
const wholeFrom1 = (text: string): number | null => {
  const t = text.trim().replace(/[ _,]/g, '');
  if (!/^\d+$/.test(t)) return null;
  const n = Number(t);
  return Number.isSafeInteger(n) && n >= 1 ? n : null;
};

/**
 * What [text] changes of [budget]: only the fields whose text differs from what the form
 * started with, so a budget that is no whole minute keeps its seconds unless the minutes are
 * retyped. A field that does not read gets its sentence in `errors`, and then nothing is sent.
 */
export function readBudget(
  budget: Budget,
  text: BudgetText,
): { change: BudgetChange; errors: Partial<Record<keyof BudgetText, string>> } {
  const shown = budgetText(budget);
  const change: BudgetChange = {};
  const errors: Partial<Record<keyof BudgetText, string>> = {};
  if (text.usd.trim() !== shown.usd) {
    const micros = usdToMicros(text.usd);
    if (micros == null) errors.usd = 'An amount in US dollars, such as 10 or 2.50; 0 is no dollar ceiling.';
    else if (micros !== budget.usdMicros) change.usdMicros = micros;
  }
  if (text.minutes.trim() !== shown.minutes) {
    const minutes = wholeFrom1(text.minutes);
    if (minutes == null) errors.minutes = 'A whole number of minutes, at least 1.';
    else if (minutes * 60 !== budget.seconds) change.seconds = minutes * 60;
  }
  if (text.tokens.trim() !== shown.tokens) {
    const tokens = wholeFrom1(text.tokens);
    if (tokens == null) errors.tokens = 'A whole number of tokens, at least 1.';
    else if (tokens !== budget.tokens) change.tokens = tokens;
  }
  return { change, errors };
}

export interface Member {
  user: User;
  role: string;
  space: Space | null;
}

export const decodeMember = (j: Json): Member => ({
  user: decodeUser(obj(j, 'user', 'Member')),
  role: str(j, 'role', 'Member'),
  space: spaceOrNull(j, 'space'),
});

export interface Repository {
  id: string;
  name: string;
  url: string;
  githubFullName: string | null;
  /** The slug of the project it belongs to. */
  project: string;
}

export const decodeRepository = (j: Json): Repository => ({
  id: str(j, 'id', 'Repository'),
  name: str(j, 'name', 'Repository'),
  url: str(j, 'url', 'Repository'),
  githubFullName: strOrNull(j, 'github_full_name'),
  project: strOrNull(j, 'project') ?? '',
});

/** A product inside an org, with one or more repositories. */
export interface Project {
  slug: string;
  name: string;
  /** A passing verification moves its items from Test to Ship. */
  shipOnVerify: boolean;
  /** A failing review sends its items back to Build by itself. */
  autoFix: boolean;
  /** How many times, before staff take over. */
  autoFixMaxRounds: number;
  /** Staff approve its plans; off, a plan that passes with no open decision moves on to Spec. */
  approvePlans: boolean;
  /** The board marks a passing build's draft pull requests ready for review. */
  readyAfterBuild: boolean;
  /** The build's agent resolves a merge conflict that touches no contract file. */
  agentResolvesConflicts: boolean;
  /** The board merges the pull requests that need no person. */
  mergeAfterReview: boolean;
  /** Where each repository's stage says what commit it runs, by repository name. */
  doctor: Record<string, DoctorSetting>;
  repositories: Repository[];
}

/** docs/api.md `DoctorSetting`: what verify's doctor reads before it drives anything. */
export interface DoctorSetting {
  url: string;
  /** The JSON pointer to the commit in the answer: `/git_sha`. */
  pointer: string;
  /** What it is called in "stage runs 372c9eb"; none: `stage`. */
  label?: string | null;
}

const decodeDoctor = (j: Json): Record<string, DoctorSetting> => {
  const d = objOrNull(j, 'doctor') ?? {};
  const out: Record<string, DoctorSetting> = {};
  for (const [name, v] of Object.entries(d)) {
    if (!isObj(v) || typeof v['url'] !== 'string') continue;
    out[name] = { url: v['url'], pointer: strOrNull(v, 'pointer') ?? '', label: strOrNull(v, 'label') };
  }
  return out;
};

export const decodeProject = (j: Json): Project => ({
  slug: str(j, 'slug', 'Project'),
  name: str(j, 'name', 'Project'),
  shipOnVerify: bool(j, 'ship_on_verify'),
  autoFix: bool(j, 'auto_fix'),
  autoFixMaxRounds: intOrNull(j, 'auto_fix_max_rounds') ?? 3,
  // An older board says neither: plans approved, nothing marked ready.
  approvePlans: bool(j, 'approve_plans', true),
  readyAfterBuild: bool(j, 'ready_after_build'),
  // An older board says nothing: a person resolves every conflict.
  agentResolvesConflicts: bool(j, 'agent_resolves_conflicts'),
  // An older board says nothing: a person merges every pull request.
  mergeAfterReview: bool(j, 'merge_after_review'),
  // An older board says nothing: no doctor.
  doctor: decodeDoctor(j),
  repositories: list(j, 'repositories', decodeRepository),
});

/** A project's switches, as `thrumctl project show` lists them. */
export type ProjectSwitch =
  | 'approvePlans'
  | 'readyAfterBuild'
  | 'autoFix'
  | 'shipOnVerify'
  | 'agentResolvesConflicts'
  | 'mergeAfterReview';

/** The switches staff change of a project; one left out keeps its value. */
export type ProjectSettings = Partial<Record<ProjectSwitch, boolean>>;

/**
 * A project's switches in the order `thrumctl project show` prints them, each with the name
 * the board gives it and what it does, in that command's words.
 */
export const projectSwitches: { field: ProjectSwitch; wire: string; label: string; explain: (p: Project) => string }[] = [
  {
    field: 'approvePlans',
    wire: 'approve_plans',
    label: 'Approve plans',
    explain: () => 'Staff approve each plan; off, a plan that passes with no open decision moves on to Spec by itself.',
  },
  {
    field: 'readyAfterBuild',
    wire: 'ready_after_build',
    label: 'Ready after build',
    explain: () => "The board marks a passing build's draft pull requests ready for review.",
  },
  {
    field: 'autoFix',
    wire: 'auto_fix',
    label: 'Auto fix',
    explain: (p) => `A failing review sends the item back to Build, at most ${p.autoFixMaxRounds} rounds.`,
  },
  {
    field: 'shipOnVerify',
    wire: 'ship_on_verify',
    label: 'Ship on verify',
    explain: () => 'A passing verification moves the item to Ship.',
  },
  {
    field: 'agentResolvesConflicts',
    wire: 'agent_resolves_conflicts',
    label: 'Agent resolves conflicts',
    explain: () =>
      "The build's agent resolves a merge conflict that touches no contract file; off, a person resolves every one.",
  },
  {
    field: 'mergeAfterReview',
    wire: 'merge_after_review',
    label: 'Merge after review',
    explain: () =>
      'The board merges a pull request whose check and review passed on its head and that touches no contract file; off, a person merges every one.',
  },
];

/** A project slug the board accepts: lowercase kebab-case, at most 40 characters. */
export const isProjectSlug = (slug: string): boolean =>
  slug.length <= 40 && /^[a-z0-9]+(-[a-z0-9]+)*$/.test(slug);

/** The project an item belongs to, as the item names it. */
export interface ProjectRef {
  slug: string;
  name: string;
}

export interface Runner {
  id: string;
  name: string;
  /** `device` or `github`. */
  kind: string;
  labels: string[];
  paused: boolean;
  lastSeenAt: Date | null;
  /** Seen in the last minute: its lease, its jobs' heartbeats, its health. */
  online: boolean;
  /** Why it cannot work, as it reported; null: it can, or never said. */
  health: RunnerHealth | null;
}

/** What a runner reported it cannot work for, with what fixes it. */
export interface RunnerHealth {
  /** `agent_sign_in`, `disk_full`, `repository_access` or `model_provider`. */
  cause: string;
  detail: string | null;
  since: Date | null;
  /** Its last report. */
  checkedAt: Date | null;
  nextCheckAt: Date | null;
  /** What fixes it, for staff, in a sentence. */
  fix: string;
}

const decodeRunnerHealth = (j: Json | null): RunnerHealth | null =>
  j
    ? {
        cause: str(j, 'cause', 'RunnerHealth'),
        detail: strOrNull(j, 'detail'),
        since: timeOrNull(j, 'since'),
        checkedAt: timeOrNull(j, 'checked_at'),
        nextCheckAt: timeOrNull(j, 'next_check_at'),
        fix: strOrNull(j, 'fix') ?? '',
      }
    : null;

export const decodeRunner = (j: Json): Runner => ({
  id: str(j, 'id', 'Runner'),
  name: str(j, 'name', 'Runner'),
  kind: str(j, 'kind', 'Runner'),
  labels: strings(j, 'labels'),
  paused: bool(j, 'paused'),
  lastSeenAt: timeOrNull(j, 'last_seen_at'),
  online: bool(j, 'online'),
  health: decodeRunnerHealth(objOrNull(j, 'health')),
});

const causeLabels: Record<string, string> = {
  agent_sign_in: 'Claude Code could not sign in',
  disk_full: "the runner's disk is full",
  repository_access: 'the runner could not reach the repository',
  model_provider: 'the model provider was overloaded or unreachable',
  time_budget: 'the run reached its time budget',
  dollar_budget: 'the run reached its dollar budget',
};

/**
 * Why a run or a runner could not work, in words: the runner's trouble or the run's
 * budget. Starts with a small letter unless its first word is a name; an unknown cause shows as
 * itself.
 */
export const causeLabel = (cause: string): string => causeLabels[cause] ?? humanize(cause).toLowerCase();

/** [text] with its first letter in capitals. */
export const capitalized = (text: string): string => (text ? text[0].toUpperCase() + text.slice(1) : text);

/** A queued job no online, healthy, unpaused runner with its labels may take. */
export interface StrandedJob {
  item: { key: string; title: string };
  station: string;
  queuedAt: Date;
  labels: string[];
  /** `unhealthy`, `paused`, `offline` or `no_runner`. */
  why: string;
  /** The runners carrying its labels, by name. */
  runners: string[];
}

/** `GET /orgs/{key}/attention`, staff only: what the board needs from staff beyond any item. */
export interface Attention {
  /** The runners that reported they cannot work. */
  runners: Runner[];
  /** Oldest first. */
  waiting: StrandedJob[];
}

export const decodeAttention = (j: Json): Attention => ({
  runners: list(j, 'runners', decodeRunner),
  waiting: list(j, 'waiting', (w) => {
    const item = obj(w, 'item', 'StrandedJob');
    return {
      item: { key: str(item, 'key', 'StrandedJob'), title: strOrNull(item, 'title') ?? '' },
      station: str(w, 'station', 'StrandedJob'),
      queuedAt: time(w, 'queued_at', 'StrandedJob'),
      labels: strings(w, 'labels'),
      why: strOrNull(w, 'why') ?? 'no_runner',
      runners: strings(w, 'runners'),
    };
  }),
});

/** Nothing for staff to see: no runner in trouble, no job stranded. */
export const attentionEmpty = (a: Attention): boolean => a.runners.length === 0 && a.waiting.length === 0;

const strandedLabels: Record<string, [one: string, several: string]> = {
  unhealthy: ['its runners cannot work', 'their runners cannot work'],
  paused: ['its runners are paused', 'their runners are paused'],
  offline: ['no runner with its labels is online', 'no runner with their labels is online'],
  no_runner: ['no runner carries its labels', 'no runner carries their labels'],
};

/** Why [count] stranded jobs wait, in words: `their runners are paused`. */
export function strandedLabel(why: string, count: number): string {
  const words = strandedLabels[why];
  return words ? words[count === 1 ? 0 : 1] : humanize(why).toLowerCase();
}

/** `POST /orgs`: the webhook and handoff secrets are shown once. */
export interface OrgCreated {
  org: Org;
  webhookSecret: string;
  handoffSecret: string;
}

export const decodeOrgCreated = (j: Json): OrgCreated => ({
  org: decodeOrg(obj(j, 'org', 'OrgCreated')),
  webhookSecret: str(j, 'webhook_secret', 'OrgCreated'),
  handoffSecret: str(j, 'handoff_secret', 'OrgCreated'),
});

/** `POST /orgs/{key}/runners`: the token is shown once. */
export interface RunnerCreated {
  runner: Runner;
  token: string;
}

export const decodeRunnerCreated = (j: Json): RunnerCreated => ({
  runner: decodeRunner(obj(j, 'runner', 'RunnerCreated')),
  token: str(j, 'token', 'RunnerCreated'),
});
