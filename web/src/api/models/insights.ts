import { type Json, intOrNull, list, numOrNull, objOrNull, str, time, timeOrNull } from './decode';

// ---- Insights -----------------------------------------------------------------

/** A median and a 90th percentile over [count] values. */
export interface Spread {
  count: number;
  median: number | null;
  p90: number | null;
}

const decodeSpread = (j: Json | null): Spread =>
  j
    ? { count: intOrNull(j, 'count') ?? 0, median: numOrNull(j, 'median'), p90: numOrNull(j, 'p90') }
    : { count: 0, median: null, p90: null };

export interface Week {
  starts: Date;
  filed: number;
  done: number;
  wontDo: number;
}

export interface KindCounts {
  kind: string;
  open: number;
  filed: number;
  done: number;
}

export interface StationStats {
  station: string;
  runs: number;
  pass: number;
  fail: number;
  needsHuman: number;
  error: number;
  sentBack: number;
  medianSeconds: number | null;
  activeLessons: number;
}

/** Passed runs out of all, as a whole percentage; null without runs. */
export const passRate = (s: StationStats): number | null =>
  s.runs === 0 ? null : Math.round((s.pass * 100) / s.runs);

export interface PullRequestInsights {
  /** When the board last read GitHub; null when it never has (no token). */
  syncedAt: Date | null;
  open: number;
  draft: number;
  opened: number;
  merged: number;
  mergeHours: Spread;
  /** Merged pull requests a thrum item links: built through the board. */
  fromBoard: number;
  additions: number;
  deletions: number;
  weeks: { starts: Date; opened: number; merged: number }[];
  repositories: { repository: string; open: number; opened: number; merged: number }[];
}

export interface CommitInsights {
  syncedAt: Date | null;
  total: number;
  merges: number;
  /** Commits whose Co-Authored-By trailer names Claude. */
  ai: number;
  kinds: { kind: string; count: number }[];
  weeks: { starts: Date; count: number; feat: number; fix: number }[];
  repositories: { repository: string; count: number }[];
}

/** Claude's share of the commits, as a whole percentage; null without commits. */
export const aiShare = (c: CommitInsights): number | null =>
  c.total === 0 ? null : Math.round((c.ai * 100) / c.total);

export interface WaitingCounts {
  reporter: number;
  approval: number;
  held: number;
  blocked: number;
  tester: number;
  /** In Review with the check and the review passed: staff merge them. */
  merge: number;
}

/** A count per effective outcome of review findings. */
export interface OutcomeCounts {
  fixed: number;
  ignored: number;
  wrong: number;
  dropped: number;
  open: number;
  unknown: number;
}

export interface SeverityStats extends OutcomeCounts {
  severity: string;
  findings: number;
  /** Findings per review run; null without runs. */
  perReview: number | null;
}

/** docs/api.md `Reviews`: the review runs of the window and what became of their findings. */
export interface Reviews {
  runs: number;
  firstRound: { items: number; passed: number };
  /** blocking, major, minor, nit, in that order. */
  bySeverity: SeverityStats[];
  outcomes: OutcomeCounts;
  /** wrong ÷ (fixed + ignored + wrong + dropped); null: nothing to divide. */
  wrongRate: number | null;
  /** fixed ÷ (fixed + ignored); null: nothing to divide. */
  fixedShare: number | null;
}

const decodeOutcomeCounts = (j: Json): OutcomeCounts => ({
  fixed: intOrNull(j, 'fixed') ?? 0,
  ignored: intOrNull(j, 'ignored') ?? 0,
  wrong: intOrNull(j, 'wrong') ?? 0,
  dropped: intOrNull(j, 'dropped') ?? 0,
  open: intOrNull(j, 'open') ?? 0,
  unknown: intOrNull(j, 'unknown') ?? 0,
});

const decodeReviews = (j: Json): Reviews => {
  const first = objOrNull(j, 'first_round') ?? {};
  return {
    runs: intOrNull(j, 'runs') ?? 0,
    firstRound: { items: intOrNull(first, 'items') ?? 0, passed: intOrNull(first, 'passed') ?? 0 },
    bySeverity: list(j, 'by_severity', (e) => ({
      severity: str(e, 'severity', 'Reviews.by_severity'),
      findings: intOrNull(e, 'findings') ?? 0,
      perReview: numOrNull(e, 'per_review'),
      ...decodeOutcomeCounts(e),
    })),
    outcomes: decodeOutcomeCounts(objOrNull(j, 'outcomes') ?? {}),
    wrongRate: numOrNull(j, 'wrong_rate'),
    fixedShare: numOrNull(j, 'fixed_share'),
  };
};

/** A share in 0..1 as a whole percentage, "—" when there is none. */
export const percentLabel = (share: number | null): string => (share == null ? '—' : `${Math.round(share * 100)}%`);

export interface Insights {
  days: number;
  /** Open items per column, in board order (Close left out). */
  open: { column: string; items: number }[];
  waiting: WaitingCounts;
  working: number;
  /** Filed and closed per week, oldest first. */
  weeks: Week[];
  kinds: KindCounts[];
  cycleHours: Spread;
  columnHours: { column: string; spread: Spread }[];
  stations: StationStats[];
  pullRequests: PullRequestInsights;
  commits: CommitInsights;
  reviews: Reviews;
}

export const n0 = (j: Json, key: string) => intOrNull(j, key) ?? 0;

export const decodeInsights = (j: Json): Insights => {
  const w = objOrNull(j, 'waiting') ?? {};
  const pr = objOrNull(j, 'pull_requests') ?? {};
  const c = objOrNull(j, 'commits') ?? {};
  return {
    days: intOrNull(j, 'days') ?? 30,
    open: list(j, 'open', (o) => ({ column: str(o, 'column', 'Open'), items: n0(o, 'items') })),
    waiting: {
      reporter: n0(w, 'reporter'),
      approval: n0(w, 'approval'),
      held: n0(w, 'held'),
      blocked: n0(w, 'blocked'),
      tester: n0(w, 'tester'),
      merge: n0(w, 'merge'),
    },
    working: n0(j, 'working'),
    weeks: list(j, 'weeks', (e) => ({
      starts: time(e, 'starts', 'Week'),
      filed: n0(e, 'filed'),
      done: n0(e, 'done'),
      wontDo: n0(e, 'wont_do'),
    })),
    kinds: list(j, 'kinds', (k) => ({
      kind: str(k, 'kind', 'Kind'),
      open: n0(k, 'open'),
      filed: n0(k, 'filed'),
      done: n0(k, 'done'),
    })),
    cycleHours: decodeSpread(objOrNull(j, 'cycle_hours')),
    columnHours: list(j, 'column_hours', (e) => ({
      column: str(e, 'column', 'ColumnHours'),
      spread: decodeSpread(e),
    })),
    stations: list(j, 'stations', (s) => ({
      station: str(s, 'station', 'StationStats'),
      runs: n0(s, 'runs'),
      pass: n0(s, 'pass'),
      fail: n0(s, 'fail'),
      needsHuman: n0(s, 'needs_human'),
      error: n0(s, 'error'),
      sentBack: n0(s, 'sent_back'),
      medianSeconds: numOrNull(s, 'median_seconds'),
      activeLessons: n0(s, 'active_lessons'),
    })),
    pullRequests: {
      syncedAt: timeOrNull(pr, 'synced_at'),
      open: n0(pr, 'open'),
      draft: n0(pr, 'draft'),
      opened: n0(pr, 'opened'),
      merged: n0(pr, 'merged'),
      mergeHours: decodeSpread(objOrNull(pr, 'merge_hours')),
      fromBoard: n0(pr, 'from_board'),
      additions: n0(pr, 'additions'),
      deletions: n0(pr, 'deletions'),
      weeks: list(pr, 'weeks', (e) => ({
        starts: time(e, 'starts', 'PullRequestWeek'),
        opened: n0(e, 'opened'),
        merged: n0(e, 'merged'),
      })),
      repositories: list(pr, 'repositories', (r) => ({
        repository: str(r, 'repository', 'PullRequestRepository'),
        open: n0(r, 'open'),
        opened: n0(r, 'opened'),
        merged: n0(r, 'merged'),
      })),
    },
    commits: {
      syncedAt: timeOrNull(c, 'synced_at'),
      total: n0(c, 'total'),
      merges: n0(c, 'merges'),
      ai: n0(c, 'ai'),
      kinds: list(c, 'kinds', (k) => ({ kind: str(k, 'kind', 'CommitKind'), count: n0(k, 'count') })),
      weeks: list(c, 'weeks', (e) => ({
        starts: time(e, 'starts', 'CommitWeek'),
        count: n0(e, 'count'),
        feat: n0(e, 'feat'),
        fix: n0(e, 'fix'),
      })),
      repositories: list(c, 'repositories', (r) => ({
        repository: str(r, 'repository', 'CommitRepository'),
        count: n0(r, 'count'),
      })),
    },
    reviews: decodeReviews(objOrNull(j, 'reviews') ?? {}),
  };
};

export const openItems = (i: Insights): number => i.open.reduce((s, c) => s + c.items, 0);

/** What waits for staff: approvals, held stations, tests and merges. */
export const waitingForYou = (i: Insights): number =>
  i.waiting.approval + i.waiting.held + i.waiting.tester + i.waiting.merge;

/** The counts of one kind of item, zero when the board sent none. */
export const kindCounts = (i: Insights, kind: string): KindCounts =>
  i.kinds.find((k) => k.kind === kind) ?? { kind, open: 0, filed: 0, done: 0 };

export const insightsEmpty = (i: Insights): boolean =>
  openItems(i) === 0 &&
  i.weeks.every((w) => w.filed === 0) &&
  i.stations.every((s) => s.runs === 0) &&
  i.pullRequests.opened === 0 &&
  i.pullRequests.open === 0 &&
  i.commits.total === 0;
