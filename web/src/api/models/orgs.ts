import { type Json, bool, intOrNull, isObj, list, obj, objOrNull, str, strOrNull, strings, timeOrNull } from './decode';
import { type Space, type User, decodeUser, spaceOrNull } from './identity';
import { lifecycleStates, stationKinds } from './lifecycle';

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
}

export const decodeOrg = (j: Json): Org => ({
  key: str(j, 'key', 'Org'),
  name: str(j, 'name', 'Org'),
  role: str(j, 'role', 'Org'),
  monthlyCapUsdMicros: intOrNull(j, 'monthly_cap_usd_micros') ?? 0,
  spentThisMonthUsdMicros: intOrNull(j, 'spent_this_month_usd_micros'),
});

export interface OrgDetail extends Org {
  workflow: Workflow | null;
  /** The `workflow/v2` document as the server sent it, for edits that keep every field. */
  workflowJson: Json | null;
  /** How long the triage conversation waits for a person; null: the board's default. */
  triageIdleSeconds: number | null;
  /** The board's default: its host's `THRUM_CHAT_IDLE_SECONDS`. */
  triageIdleDefaultSeconds: number;
}

export const decodeOrgDetail = (j: Json): OrgDetail => {
  const wf = objOrNull(j, 'workflow');
  return {
    ...decodeOrg(j),
    workflow: wf ? decodeWorkflow(wf) : null,
    workflowJson: wf,
    triageIdleSeconds: intOrNull(j, 'triage_idle_seconds'),
    triageIdleDefaultSeconds: intOrNull(j, 'triage_idle_default_seconds') ?? 600,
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
  repositories: Repository[];
}

export const decodeProject = (j: Json): Project => ({
  slug: str(j, 'slug', 'Project'),
  name: str(j, 'name', 'Project'),
  shipOnVerify: bool(j, 'ship_on_verify'),
  autoFix: bool(j, 'auto_fix'),
  autoFixMaxRounds: intOrNull(j, 'auto_fix_max_rounds') ?? 3,
  repositories: list(j, 'repositories', decodeRepository),
});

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
}

export const decodeRunner = (j: Json): Runner => ({
  id: str(j, 'id', 'Runner'),
  name: str(j, 'name', 'Runner'),
  kind: str(j, 'kind', 'Runner'),
  labels: strings(j, 'labels'),
  paused: bool(j, 'paused'),
  lastSeenAt: timeOrNull(j, 'last_seen_at'),
});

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
