// JSON shaped as docs/api.md describes it. Each
// builder returns a fresh object so a test may change it.

import triageArtifact from '../../../schemas/examples/artifact.triage.json';
import specV3Artifact from '../../../schemas/examples/artifact.v3.spec.json';
import reviewArtifact from '../../../schemas/examples/artifact.v3.review.json';
import reviewVerifiedArtifact from '../../../schemas/examples/artifact.v3.review-verified.json';
import standardWorkflow from '../../../schemas/examples/workflow.standard.json';
import type { Json } from '../api/models';

const copy = <T>(v: T): T => structuredClone(v);

/** `schemas/examples/artifact.triage.json`. */
export const triageArtifactJson = (): Json => copy(triageArtifact) as Json;
/** `schemas/examples/artifact.v3.spec.json`: a spec whose parts stack, wait for a merge, and name their build's thinking. */
export const specV3ArtifactJson = (): Json => copy(specV3Artifact) as Json;
/** `schemas/examples/artifact.v3.review.json`: a review whose findings carry no verification. */
export const reviewArtifactJson = (): Json => copy(reviewArtifact) as Json;
/** `schemas/examples/artifact.v3.review-verified.json`: its findings confirmed, plausible and rejected. */
export const reviewVerifiedArtifactJson = (): Json => copy(reviewVerifiedArtifact) as Json;
/** `schemas/examples/workflow.standard.json`. */
export const standardWorkflowJson = (): Json => copy(standardWorkflow) as Json;

export const triageArtifactId = '0192f0a0-0000-7000-8000-000000000002';

export const userJson = (admin = false): Json => ({
  id: '0192f0a0-0000-7000-8000-0000000000a1',
  email: 'kim@example.com',
  name: 'Kim',
  is_admin: admin,
});

export const spaceJson = (id = 'space-1', name = 'Acme Travel'): Json => ({
  id,
  name,
  external_id: id === 'space-1' ? 'company-4' : null,
});

export const meJson = (mustEnrol = false): Json => ({
  user: userJson(),
  memberships: [
    { org: 'AC', role: 'staff', space: null },
    { org: 'AD', role: 'reporter', space: spaceJson() },
  ],
  must_enrol_mfa: mustEnrol,
});

export const mfaStatusJson = (over: Json = {}): Json => ({
  has_password: true,
  totp: false,
  passkeys: [],
  recovery_codes: 0,
  totp_available: true,
  passkeys_available: true,
  ...over,
});

export const passkeyJson = (id = 'pk-1', name = 'Laptop'): Json => ({
  id,
  name,
  created_at: '2026-10-30T09:00:00Z',
  last_used_at: null,
});

export const accountSessionJson = (id = 's-1', current = true): Json => ({
  id,
  created_at: '2026-10-31T08:00:00Z',
  last_seen_at: '2026-10-31T09:00:00Z',
  expires_at: '2026-11-01T08:00:00Z',
  ip: '203.0.113.7',
  user_agent: 'Firefox on Linux',
  current,
  kind: 'sign_in',
  name: null,
});

export const deviceSessionJson = (id = 's-3'): Json => ({
  ...accountSessionJson(id, false),
  user_agent: 'thrumctl',
  expires_at: '2027-01-29T08:00:00Z',
  kind: 'device',
  name: 'thrumctl on laptop',
});

export const mcpSessionJson = (id = 's-4'): Json => ({
  ...accountSessionJson(id, false),
  user_agent: 'claude-code',
  expires_at: '2027-01-29T08:00:00Z',
  kind: 'mcp',
  name: 'Claude Code',
});

export const deviceRequestJson = (over: Json = {}): Json => ({
  user_code: 'BCDF-GHJK',
  name: 'thrumctl on laptop',
  ip: '203.0.113.7',
  user_agent: 'thrumctl',
  created_at: '2026-11-04T08:00:00Z',
  expires_at: '2026-11-04T08:10:00Z',
  ...over,
});

export const newPairingJson = (over: Json = {}): Json => ({
  id: 'pair-1',
  payload: '{"board":"https://board.example","pairing":"secret","thrum":"pair"}',
  qr: ['1110111', '1010101', '1110111', '0000000', '1011101', '0101010', '1110111'],
  expires_at: '2026-12-25T08:10:00Z',
  expires_in: 600,
  ...over,
});

export const pairingJson = (status: string, over: Json = {}): Json => ({
  id: 'pair-1',
  status,
  expires_at: '2026-12-25T08:10:00Z',
  request:
    status === 'asked'
      ? deviceRequestJson({ name: 'Pixel 9', user_agent: 'thrum-app', ip: '198.51.100.4' })
      : null,
  ...over,
});

export const connectRequestJson = (over: Json = {}): Json => ({
  id: '5f0c3a52-8e1b-4a7d-9c1e-2b3a4c5d6e7f',
  client_name: 'Claude Code',
  redirect_uri: 'http://localhost:33418/callback',
  ip: '203.0.113.7',
  user_agent: 'claude-code',
  created_at: '2026-11-04T08:00:00Z',
  expires_at: '2026-11-04T08:10:00Z',
  ...over,
});

export const authEventJson = (kind = 'signed_in'): Json => ({
  kind,
  ip: '203.0.113.7',
  user_agent: 'Firefox on Linux',
  at: '2026-10-31T08:00:00Z',
});

export const orgJson = (key = 'AC', name = 'acme', role = 'staff'): Json => ({
  key,
  name,
  role,
  monthly_cap_usd_micros: 50_000_000,
  spent_this_month_usd_micros: role === 'staff' ? 1_250_000 : null,
});

export const orgDetailJson = (): Json => ({
  ...orgJson(),
  workflow: standardWorkflowJson(),
  triage_idle_seconds: null,
  triage_idle_default_seconds: 600,
});

export const repositoryJson = (project = 'main'): Json => ({
  id: 'repo-1',
  name: 'acme-api',
  url: 'https://github.com/acme/acme-api',
  github_full_name: 'acme/acme-api',
  project,
});

export const projectJson = (slug = 'main', name = 'Main', repositories?: Json[]): Json => ({
  slug,
  name,
  repositories: repositories ?? (slug === 'main' ? [repositoryJson()] : []),
});

export const runnerJson = (id = 'run-1', name = 'laptop', paused = false, over: Json = {}): Json => ({
  id,
  name,
  kind: 'device',
  labels: ['build'],
  paused,
  last_seen_at: '2026-10-17T09:00:00Z',
  online: true,
  health: null,
  ...over,
});

/** What a runner reported it cannot work for: Claude Code's sign-in, unless told. */
export const runnerHealthJson = (over: Json = {}): Json => ({
  cause: 'agent_sign_in',
  detail: 'Invalid API key · Please run /login',
  since: '2026-10-17T08:30:00Z',
  checked_at: '2026-10-17T08:58:00Z',
  next_check_at: '2026-10-17T09:30:00Z',
  fix: "Sign Claude Code in again on runner ec2: `claude auth login` as the runner's user; it checks itself again at 09:30 UTC and resumes by itself.",
  ...over,
});

/** A queued job no runner may take now, as `GET /orgs/{key}/attention` lists it. */
export const strandedJson = (key: string, station: string, why: string, runners: string[] = []): Json => ({
  item: { key, title: `${key} title` },
  station,
  queued_at: '2026-10-17T08:00:00Z',
  labels: [station],
  why,
  runners,
});

/** Who a wait is on, as the board says it. */
const waitsOn = (kind: unknown): string | null =>
  kind === 'reporter'
    ? 'reporter'
    : kind === 'held' || kind === 'approval' || kind === 'merge'
      ? 'staff'
      : kind === 'tester'
        ? 'tester'
        : null;

/** The board's `waiting`, with who it is on unless told. */
export const waitingJson = (w: Json | null | undefined): Json | null => (w ? { on: waitsOn(w['kind']), ...w } : null);

/**
 * Whether it needs the reader, unless told: as the board says it to staff, who decide on a held
 * station and approve. Tests of a reporter's or tester's view say it themselves.
 */
const staffNeeds = (w: Json | null | undefined): boolean => w != null && waitsOn(w['kind']) === 'staff';

export function summaryJson(o: {
  key: string;
  title?: string;
  kind?: string;
  state?: string;
  waiting?: Json | null;
  /** whether it waits for the reader; as staff see it unless told. */
  needs_you?: boolean;
  outcome?: string | null;
  internal?: boolean;
  project?: Json;
  jobs?: Json[];
  parts?: Json[];
  blocked_by?: Json[];
  blocked?: boolean;
  decisions_open?: number;
  /** the member's epic; left out (as for a reporter) when undefined. */
  epic?: Json | null;
  progress?: Json | null;
  /** staff's marks; null and none, as for a reporter, unless given. */
  priority?: string | null;
  labels?: string[];
  /** When it reached Close; an hour ago for a closed item unless given. */
  closed_at?: string | null;
  /** Who drives it from their session; null (nobody) unless given. */
  driven?: Json | null;
}): Json {
  return {
    ...(o.epic !== undefined ? { epic: o.epic } : {}),
    priority: o.priority ?? null,
    labels: o.labels ?? [],
    ...(o.progress !== undefined ? { progress: o.progress } : {}),
    key: o.key,
    title: o.title ?? 'Statement totals overflow',
    kind: o.kind ?? 'bug',
    state: o.state ?? 'plan',
    waiting: waitingJson(o.waiting),
    needs_you: o.needs_you ?? staffNeeds(o.waiting),
    outcome: o.outcome ?? null,
    project: o.project ?? { slug: 'main', name: 'Main' },
    space: o.internal ? null : spaceJson(),
    reporter: { id: 'u-2', name: 'Ana' },
    jobs: o.jobs ?? [],
    part_of: null,
    parts: o.parts ?? [],
    blocked_by: o.blocked_by ?? [],
    blocked: o.blocked ?? false,
    branch: `thrum/${o.key.toLowerCase()}`,
    decisions_open: o.decisions_open ?? 0,
    driven: o.driven ?? null,
    created_at: '2026-10-17T08:00:00Z',
    updated_at: '2026-10-17T09:30:00Z',
    closed_at: o.closed_at !== undefined ? o.closed_at : o.state === 'close' ? daysAgo(1 / 24) : null,
  };
}

/** A time [days] before now, as the board sends it. */
export const daysAgo = (days: number): string => new Date(Date.now() - days * 86_400_000).toISOString();

export const entryJson = (id: number, kind: string, data: Json, actor = 'system', name: string | null = null): Json => ({
  id,
  at: new Date(Date.UTC(2026, 9, 17, 9, id)).toISOString(),
  kind,
  actor: { kind: actor, name },
  data,
});

/** Each column's stations in the order they run, as the standard workflow has them. */
export const columnStations: Record<string, string[]> = {
  plan: ['triage', 'plan'],
  spec: ['spec'],
  build: ['build'],
  review: ['check', 'review'],
  test: ['verify'],
  ship: ['release'],
  close: ['close'],
};

export function itemJson(o: {
  key?: string;
  state?: string;
  waiting?: Json | null;
  needs_you?: boolean;
  moves?: Json[];
  timeline?: Json[];
  contract?: Json | null;
  stations?: Json[];
  jobs?: Json[];
  reruns?: string[];
  thinking?: Json[];
  parts?: Json[];
  part_of?: Json | null;
  decisions?: Json[];
  epic?: Json | null;
} = {}): Json {
  const key = o.key ?? 'AC-1';
  const state = o.state ?? 'plan';
  return {
    ...summaryJson({ key, state, waiting: o.waiting, needs_you: o.needs_you, jobs: o.jobs, parts: o.parts, epic: o.epic }),
    part_of: o.part_of ?? null,
    column_stations: columnStations[state] ?? [],
    body: 'The three totals spill out of the header box.',
    contract: o.contract ?? null,
    labels: ['reports', 'layout'],
    context: { page: '/reports/statement', app_version: '2.14.0' },
    links: [
      {
        kind: 'pull_request',
        url: 'https://github.com/acme/acme-api/pull/320',
        title: 'fix(reports): keep totals in the box',
      },
    ],
    moves: o.moves ?? [
      { to: 'spec', requires: ['plan'], ready: false, reason: false },
      { to: 'close', requires: [], ready: true, reason: true },
    ],
    stations: o.stations ?? [],
    approved: {},
    reruns: o.reruns ?? [],
    thinking: o.thinking ?? [],
    decisions: o.decisions ?? [],
    timeline: o.timeline ?? [entryJson(1, 'filed', { state: 'plan' }, 'reporter', 'Ana')],
  };
}

/** A decision a station asked; open, of the plan's artifact `art-plan`, unless told otherwise. */
export function decisionJson(o: {
  id?: string;
  station?: string;
  artifact_id?: string;
  blocking?: boolean;
  status?: string;
  other?: boolean;
  answer?: Json | null;
  /** An open sort decision the board settles then; left out unless given. */
  settles_at?: string | null;
  question?: string;
  /** `{ label, effect, recommended }`; two options, the first recommended, unless given. */
  options?: Json[];
} = {}): Json {
  return {
    ...(o.settles_at !== undefined ? { settles_at: o.settles_at } : {}),
    id: o.id ?? 'd-1',
    key: 'adr-number',
    station: o.station ?? 'plan',
    artifact_id: o.artifact_id ?? 'art-plan',
    question: o.question ?? 'ADR-0037 is taken: which number?',
    why: 'The spec names the ADR it adds.',
    options: o.options ?? [
      { label: 'Take ADR-0040', effect: 'The next free number', recommended: true },
      { label: 'Confirm ADR-0037', effect: null, recommended: false },
    ],
    other: o.other ?? true,
    blocking: o.blocking ?? false,
    status: o.status ?? 'open',
    answer: o.answer ?? null,
    asked_at: '2026-10-21T08:00:00Z',
  };
}

/** A decision of `GET /orgs/{key}/decisions`, with its item. */
export const orgDecisionJson = (o: Parameters<typeof decisionJson>[0] & { item?: string } = {}): Json => ({
  ...decisionJson(o),
  item: { key: o.item ?? 'AC-1', title: 'Statement totals overflow', state: 'plan' },
});

/** One row of a split item's `parts`. */
export function partRowJson(
  key: string,
  n: number,
  repo: string,
  state: string,
  title: string,
  o: { waits?: Json[]; blocked?: boolean; behind?: boolean; stack?: Json | null; pullRequest?: number; jobs?: Json[] } = {},
): Json {
  const waits = o.waits ?? [];
  return {
    key,
    title,
    number: n,
    repository: repo,
    state,
    outcome: null,
    after: waits.map((w) => w['key']),
    waits,
    blocked: o.blocked ?? false,
    working: (o.jobs ?? []).length > 0,
    jobs: o.jobs ?? [],
    stack: o.stack ?? null,
    branch: `thrum/${key.toLowerCase()}`,
    base: null,
    behind: o.behind ?? false,
    pull_request:
      o.pullRequest == null
        ? null
        : { kind: 'pull_request', url: `https://github.com/acme/${repo}/pull/${o.pullRequest}`, title: null },
  };
}

export const insightsJson = (): Json => ({
  days: 30,
  open: [
    { column: 'plan', items: 2 },
    { column: 'build', items: 1 },
  ],
  waiting: { reporter: 1, approval: 1, held: 0, blocked: 0, tester: 1 },
  working: 1,
  weeks: [{ starts: '2026-10-12T00:00:00Z', filed: 3, done: 1, wont_do: 0 }],
  kinds: [
    { kind: 'feature', open: 1, filed: 2, done: 4 },
    { kind: 'bug', open: 2, filed: 1, done: 3 },
  ],
  cycle_hours: { count: 1, median: 5, p90: 5 },
  column_hours: [{ column: 'plan', count: 2, median: 0.5, p90: 1.5 }],
  stations: [
    {
      station: 'triage',
      runs: 4,
      pass: 3,
      fail: 0,
      needs_human: 1,
      error: 0,
      sent_back: 1,
      median_seconds: 42,
      active_lessons: 1,
    },
  ],
  pull_requests: {
    synced_at: '2026-10-17T09:00:00Z',
    open: 2,
    draft: 1,
    opened: 5,
    merged: 4,
    merge_hours: { count: 4, median: 3.5, p90: 30 },
    from_board: 3,
    additions: 1200,
    deletions: 300,
    weeks: [{ starts: '2026-10-12T00:00:00Z', opened: 5, merged: 4 }],
    repositories: [{ repository: 'acme-api', open: 2, opened: 5, merged: 4 }],
  },
  commits: {
    synced_at: null,
    total: 0,
    merges: 0,
    ai: 0,
    kinds: [],
    weeks: [],
    repositories: [],
  },
  reviews: {
    runs: 3,
    first_round: { items: 2, passed: 1 },
    by_severity: [
      { severity: 'blocking', findings: 1, per_review: 0.33, fixed: 1, ignored: 0, wrong: 0, dropped: 0, open: 0, unknown: 0 },
      { severity: 'major', findings: 3, per_review: 1, fixed: 1, ignored: 1, wrong: 1, dropped: 0, open: 0, unknown: 0 },
      { severity: 'minor', findings: 2, per_review: 0.67, fixed: 0, ignored: 0, wrong: 0, dropped: 1, open: 1, unknown: 0 },
      { severity: 'nit', findings: 0, per_review: null, fixed: 0, ignored: 0, wrong: 0, dropped: 0, open: 0, unknown: 0 },
    ],
    outcomes: { fixed: 2, ignored: 1, wrong: 1, dropped: 1, open: 1, unknown: 0 },
    wrong_rate: 0.2,
    fixed_share: 0.667,
  },
});

/** A review finding: a major one on `src/profit.rs:12`, still open. */
export const reviewFindingJson = (over: Json = {}): Json => ({
  id: 'rf-1',
  item: 'AC-1',
  artifact_id: 'art-r2',
  round: 2,
  ordinal: 1,
  reviewed_at: '2026-12-11T10:00:00Z',
  severity: 'major',
  repository: null,
  file: 'src/profit.rs',
  line: 12,
  problem: 'A major problem.',
  fix: 'Do the right thing.',
  verification: null,
  pull_url: 'https://github.com/example/api/pull/5',
  pull_end: null,
  outcome: 'open',
  computed: null,
  basis: null,
  wrong_by: null,
  wrong_at: null,
  wrong_reason: null,
  ...over,
});

// ---- Epics ----------------------------------------------------------------

/** An epic's progress: `3 of 10 closed · 2 in Build · 1 held` unless told otherwise. */
export const progressJson = (o: Partial<Record<'total' | 'closed_done' | 'closed_wont_do' | 'held' | 'working' | 'needs_you', number>> & {
  by_state?: Json;
} = {}): Json => ({
  total: o.total ?? 10,
  closed_done: o.closed_done ?? 2,
  closed_wont_do: o.closed_wont_do ?? 1,
  by_state: o.by_state ?? { plan: 4, spec: 0, build: 2, review: 1, test: 0, ship: 0 },
  held: o.held ?? 1,
  working: o.working ?? 0,
  // As staff see it unless told: the held member needs them.
  needs_you: o.needs_you ?? o.held ?? 1,
});

/** An epic in the board's list: kind `epic`, internal, its own state, its members in the columns unless told. */
export const epicSummaryJson = (
  key = 'AC-25',
  o: { title?: string; state?: string; progress?: Json; project?: Json; space?: Json | null; in_columns?: boolean } = {},
): Json => ({
  ...summaryJson({
    key,
    title: o.title ?? 'Acme integration',
    kind: 'epic',
    state: o.state ?? 'open',
    internal: true,
    project: o.project,
    progress: o.progress ?? progressJson(),
  }),
  reporter: null,
  branch: null,
  // an epic may have a space; internal unless told.
  space: o.space ?? null,
  // the reader's choice; in the columns until they choose.
  in_columns: o.in_columns ?? true,
});

/** One member row of an epic's detail. */
export function memberJson(
  key: string,
  title: string,
  state: string,
  o: {
    kind?: string;
    outcome?: string | null;
    waiting?: Json | null;
    /** as staff see it unless told. */
    needs_you?: boolean;
    waits?: Json[];
    blocked?: boolean;
    jobs?: Json[];
    parts?: number;
  } = {},
): Json {
  return {
    key,
    title,
    kind: o.kind ?? 'feature',
    state,
    outcome: o.outcome ?? null,
    waiting: waitingJson(o.waiting),
    needs_you: o.needs_you ?? ((o.jobs ?? []).length === 0 && staffNeeds(o.waiting)),
    waits: o.waits ?? [],
    blocked: o.blocked ?? false,
    working: (o.jobs ?? []).length > 0,
    jobs: o.jobs ?? [],
    parts: o.parts ?? 0,
  };
}

/** The moves the board offers on an epic: close (asks why) unless won't do, then open. */
export const epicMovesJson = (state = 'open'): Json[] =>
  state === 'wont_do'
    ? [{ to: 'open', requires: [], ready: true, reason: false }]
    : [{ to: 'close', requires: [], ready: true, reason: true }];

/** An epic's item detail: goal, progress, members, the board's moves, no stations. */
export function epicJson(o: {
  key?: string;
  state?: string;
  members?: Json[];
  progress?: Json;
  moves?: Json[];
  timeline?: Json[];
  space?: Json | null;
} = {}): Json {
  const key = o.key ?? 'AC-25';
  return {
    ...epicSummaryJson(key, { state: o.state, progress: o.progress, space: o.space }),
    column_stations: [],
    body: 'Connect **Acme** end to end: bookings, refunds and the nightly export.',
    contract: null,
    labels: [],
    context: {},
    links: [],
    moves: o.moves ?? epicMovesJson(o.state),
    stations: [],
    approved: {},
    reruns: [],
    thinking: [],
    decisions: [],
    members: o.members ?? [],
    timeline: o.timeline ?? [entryJson(1, 'filed', { state: 'open' }, 'staff', 'Kim')],
  };
}

/** An installation of the board's GitHub App. */
export const installationJson = (over: Json = {}): Json => ({
  installation_id: 41,
  account_login: 'acme',
  account_type: 'Organization',
  repository_selection: 'selected',
  repositories: ['acme/acme-api'],
  suspended_at: null,
  connected_by: 'Kim',
  connected_at: '2026-10-26T09:00:00Z',
  uninstall_url: 'https://github.com/organizations/acme/settings/installations/41',
  ...over,
});

/** `GET /orgs/{key}/github`: the app set up, one installation, a repository read with it and one not read. */
export const githubJson = (over: Json = {}): Json => ({
  app: { configured: true, slug: 'thrum-board', problems: [] },
  token: false,
  installations: [installationJson()],
  repositories: [
    {
      id: 'repo-1',
      name: 'acme-api',
      project: 'main',
      github_full_name: 'acme/acme-api',
      via: 'app',
      synced_at: '2026-10-26T09:10:00Z',
      error: null,
      error_at: null,
    },
    {
      id: 'repo-2',
      name: 'acme-web',
      project: 'main',
      github_full_name: 'acme/acme-web',
      via: null,
      synced_at: null,
      error: 'GitHub answered 404',
      error_at: '2026-10-26T09:10:00Z',
    },
  ],
  warning: null,
  ...over,
});

// ---- Feature map ------------------------------------------------------------

/** `SurveySettings` as the board answers it: every field, its defaults filled in. */
export const surveySettingsJson = (over: Json = {}): Json => ({
  schedule: '0 6 * * 1',
  timezone: 'UTC',
  model: 'claude-sonnet-5-5',
  effort: 'medium',
  max_usd_micros: 5_000_000,
  max_turns: 150,
  timeout_seconds: 3600,
  queue_seconds: 3600,
  runner_labels: ['browser'],
  ...over,
});

/** A `SurveyRun` as the list gives it, without its report. */
export const surveyRunJson = (over: Json = {}): Json => ({
  id: 'sv-1',
  project: 'main',
  status: 'done',
  trigger: 'schedule',
  started_by: null,
  summary: 'Reached 3 screens; 1 is new.',
  cause: null,
  seen: 3,
  added: 1,
  stale: 1,
  proposed: 1,
  not_opened: 0,
  cost_usd_micros: 420_000,
  created_at: '2026-11-17T06:00:00Z',
  started_at: '2026-11-17T06:00:20Z',
  finished_at: '2026-11-17T06:12:20Z',
  ...over,
});

export const surveyJson = (over: Json = {}): Json => ({
  settings: surveySettingsJson(),
  schedule_text: 'At 06:00, only on Monday.',
  next_at: '2099-11-23T06:00:00Z',
  last: surveyRunJson(),
  browser: true,
  ...over,
});

/** What a survey saw of a field staff changed. */
export const mapProposalJson = (over: Json = {}): Json => ({
  field: 'title',
  value: 'Create invoice',
  item: null,
  survey: 'sv-1',
  at: '2026-11-17T06:10:00Z',
  ...over,
});

/** An action of a screen (docs/api.md `MapAction`): a button a run saw, leading nowhere known. */
export const mapActionJson = (label: string, over: Json = {}): Json => ({
  label,
  kind: 'button',
  to: null,
  state: null,
  changes_data: false,
  condition: null,
  status: 'seen',
  status_reason: null,
  seen: { at: daysAgo(2), item: 'EX-12', survey: null },
  ...over,
});

/** A screen a verify of EX-12 reached two days ago, with its screenshot. */
export const mapEntryJson = (over: Json = {}): Json => ({
  slug: 'invoice-list',
  title: 'Invoices',
  kind: 'page',
  area: 'Accounting',
  parent: null,
  step: null,
  url: '/accounting/invoices',
  menu: ['Accounting', 'Invoices'],
  summary: 'Every invoice of the active company, newest first.',
  notes: null,
  fields: ['Number', 'Customer', 'Total'],
  actions: [mapActionJson('New invoice', { to: 'invoice-new' }), mapActionJson('Export', { kind: 'link' })],
  shortcuts: [{ keys: 'Ctrl+K', does: 'searches' }],
  api: [{ method: 'GET', path: '/api/invoices' }],
  status: 'seen',
  status_reason: null,
  screenshot: { name: 'invoice-list.png', media_type: 'image/png', bytes: 20_480 },
  seen: { at: daysAgo(2), item: 'EX-12', survey: null },
  staff_fields: [],
  proposals: [],
  edited_by: null,
  edited_at: null,
  created_at: '2026-11-01T09:00:00Z',
  updated_at: '2026-11-17T06:12:00Z',
  version: 4,
  ...over,
});

/** A project's map: a screen seen, one stale whose title staff changed (a survey proposes another), one of no area. */
export const featureMapJson = (over: Json = {}): Json => ({
  project: 'main',
  project_name: 'Main',
  version: 7,
  entries: [
    mapEntryJson(),
    mapEntryJson({
      slug: 'invoice-new',
      title: 'New invoice',
      url: '/accounting/invoices/new',
      menu: ['Accounting', 'Invoices', 'New invoice'],
      summary: 'The form of a new invoice.',
      fields: ['Customer', 'Date', 'Lines'],
      actions: [
        mapActionJson('Save', { changes_data: true, to: 'invoice-list', state: 'saved as a draft' }),
        mapActionJson('Save and post', {
          changes_data: true,
          condition: 'Customer is disabled until a Branch is chosen',
          status: 'stale',
          status_reason: 'The form has no Save and post any more.',
        }),
      ],
      shortcuts: [],
      api: [{ method: 'POST', path: '/api/invoices' }],
      status: 'stale',
      status_reason: 'The New invoice button is gone from the list.',
      screenshot: null,
      seen: { at: daysAgo(9), item: null, survey: 'sv-0' },
      staff_fields: ['title'],
      proposals: [mapProposalJson()],
      edited_by: 'Kim',
      edited_at: '2026-11-10T09:00:00Z',
      version: 7,
    }),
    mapEntryJson({
      slug: 'sign-in',
      title: 'Sign in',
      area: null,
      url: '/login',
      menu: [],
      summary: 'Email and password.',
      fields: ['Email', 'Password'],
      actions: [mapActionJson('Sign in', { seen: null })],
      shortcuts: [],
      api: [{ method: 'POST', path: '/api/auth/login' }],
      screenshot: null,
      seen: { at: daysAgo(1), item: null, survey: 'sv-1' },
      version: 5,
    }),
  ],
  flows: [],
  backlog: [],
  backlog_at: null,
  counts: { seen: 2, stale: 1, proposals: 1, flows: 0, stale_flows: 0, backlog: 0 },
  survey: surveyJson(),
  ...over,
});

/** A step of a flow as the map reads it (docs/api.md `MapFlowStep`). */
export const mapFlowStepJson = (entry: string, action: string | null, over: Json = {}): Json => ({
  entry,
  entry_title: entry === 'invoice-list' ? 'Invoices' : entry === 'invoice-new' ? 'New invoice' : null,
  action,
  note: null,
  kind: action ? 'button' : null,
  to: null,
  state: null,
  changes_data: false,
  stale: null,
  ...over,
});

/** "Create an invoice", walked by EX-12's verify: three steps, the last one stale. */
export const mapFlowJson = (over: Json = {}): Json => ({
  slug: 'create-an-invoice',
  title: 'Create an invoice',
  summary: 'A draft invoice, then posted.',
  steps: [
    mapFlowStepJson('invoice-list', 'New invoice', { to: 'invoice-new' }),
    mapFlowStepJson('invoice-new', null, { note: 'Choose a Branch' }),
    mapFlowStepJson('invoice-new', 'Save and post', {
      changes_data: true,
      stale: '"Save and post" is stale: The form has no Save and post any more.',
    }),
  ],
  status: 'stale',
  walked: { at: daysAgo(2), item: 'EX-12' },
  staff_fields: [],
  proposals: [],
  edited_by: null,
  edited_at: null,
  created_at: '2026-11-17T06:12:00Z',
  updated_at: '2026-11-17T06:12:00Z',
  version: 7,
  ...over,
});

/**
 * [featureMapJson] with what later versions added: the new invoice is a form inside the list, one flow
 * walks them, and the last survey left two things it did not open.
 */
export const flowMapJson = (over: Json = {}): Json => {
  const map = featureMapJson();
  const entries = map['entries'] as Json[];
  entries[1] = { ...entries[1], kind: 'form', parent: 'invoice-list', step: 'click New invoice' };
  return {
    ...map,
    flows: [mapFlowJson()],
    backlog: [
      { label: 'Suppliers', where: 'Purchases menu', reason: 'ran out of turns' },
      { label: 'Allocations', where: 'a tab of an invoice', reason: null },
    ],
    backlog_at: daysAgo(1),
    counts: { seen: 2, stale: 1, proposals: 1, flows: 1, stale_flows: 1, backlog: 2 },
    ...over,
  };
};

/** One line of an entry's history. */
export const mapChangeJson = (over: Json = {}): Json => ({
  id: 'ch-1',
  version: 7,
  entry: 'invoice-new',
  flow: null,
  kind: 'proposed',
  fields: { title: 'Create invoice' },
  by: null,
  item: null,
  survey: 'sv-1',
  at: '2026-11-17T06:10:00Z',
  ...over,
});
