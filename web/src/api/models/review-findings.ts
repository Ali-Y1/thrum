import { type Json, int, intOrNull, list, missing, objOrNull, str, strOrNull, time, timeOrNull } from './decode';
import { decodeFindingMatch, type FindingMatch } from './routines';

// ---- Review finding outcomes ----------------------------------------------

export const reviewOutcomes = ['open', 'fixed', 'ignored', 'dropped', 'unknown', 'wrong'] as const;
export type ReviewOutcome = (typeof reviewOutcomes)[number];

/** docs/api.md `ReviewFinding`: one finding of an accepted review and what became of it. */
export interface ReviewFinding {
  id: string;
  /** The item key, a part's own when the review ran on a part. */
  item: string;
  artifactId: string;
  round: number;
  ordinal: number;
  reviewedAt: Date;
  severity: string;
  repository: string | null;
  file: string;
  line: number | null;
  problem: string;
  fix: string;
  verification: string | null;
  pullUrl: string | null;
  pullEnd: string | null;
  /** Effective: staff's `wrong`, else the computed one, else `open`. */
  outcome: ReviewOutcome;
  computed: string | null;
  basis: string | null;
  wrongBy: string | null;
  wrongAt: Date | null;
  wrongReason: string | null;
}

export const decodeReviewFinding = (j: Json): ReviewFinding => {
  const outcome = str(j, 'outcome', 'ReviewFinding');
  if (!(reviewOutcomes as readonly string[]).includes(outcome)) missing('outcome', 'ReviewFinding');
  return {
    id: str(j, 'id', 'ReviewFinding'),
    item: str(j, 'item', 'ReviewFinding'),
    artifactId: str(j, 'artifact_id', 'ReviewFinding'),
    round: int(j, 'round', 'ReviewFinding'),
    ordinal: int(j, 'ordinal', 'ReviewFinding'),
    reviewedAt: time(j, 'reviewed_at', 'ReviewFinding'),
    severity: str(j, 'severity', 'ReviewFinding'),
    repository: strOrNull(j, 'repository'),
    file: str(j, 'file', 'ReviewFinding'),
    line: intOrNull(j, 'line'),
    problem: str(j, 'problem', 'ReviewFinding'),
    fix: str(j, 'fix', 'ReviewFinding'),
    verification: strOrNull(j, 'verification'),
    pullUrl: strOrNull(j, 'pull_url'),
    pullEnd: strOrNull(j, 'pull_end'),
    outcome: outcome as ReviewOutcome,
    computed: strOrNull(j, 'computed'),
    basis: strOrNull(j, 'basis'),
    wrongBy: strOrNull(j, 'wrong_by'),
    wrongAt: timeOrNull(j, 'wrong_at'),
    wrongReason: strOrNull(j, 'wrong_reason'),
  };
};

/** `repo: src/a.rs:12`: where a review finding points. */
export const reviewFindingPlace = (f: ReviewFinding): string =>
  `${f.repository ? `${f.repository}: ` : ''}${f.file}${f.line != null ? `:${f.line}` : ''}`;

export const findingStatuses = ['proposed', 'filed', 'attached', 'dismissed', 'repeat'] as const;
export const findingSeverities = ['critical', 'high', 'medium', 'low', 'info'] as const;

/** docs/api.md `RoutineFinding`: what a run found; a proposal until staff decide it. */
export interface RoutineFinding {
  id: string;
  runId: string;
  routine: string;
  routineTitle: string;
  title: string;
  body: string;
  severity: string;
  status: string;
  /** The first finding of the same problem, for a repeat (or one proposed again). */
  repeatOf: string | null;
  seen: number;
  lastSeenAt: Date;
  item: FindingMatch | null;
  matches: FindingMatch[];
  decidedBy: string | null;
  decidedAt: Date | null;
  createdAt: Date;
}

export const decodeRoutineFinding = (j: Json): RoutineFinding => {
  const item = objOrNull(j, 'item');
  return {
    id: str(j, 'id', 'RoutineFinding'),
    runId: str(j, 'run_id', 'RoutineFinding'),
    routine: str(j, 'routine', 'RoutineFinding'),
    routineTitle: strOrNull(j, 'routine_title') ?? '',
    title: str(j, 'title', 'RoutineFinding'),
    body: strOrNull(j, 'body') ?? '',
    severity: str(j, 'severity', 'RoutineFinding'),
    status: str(j, 'status', 'RoutineFinding'),
    repeatOf: strOrNull(j, 'repeat_of'),
    seen: intOrNull(j, 'seen') ?? 1,
    lastSeenAt: time(j, 'last_seen_at', 'RoutineFinding'),
    item: item ? decodeFindingMatch(item) : null,
    matches: list(j, 'matches', decodeFindingMatch),
    decidedBy: strOrNull(j, 'decided_by'),
    decidedAt: timeOrNull(j, 'decided_at'),
    createdAt: time(j, 'created_at', 'RoutineFinding'),
  };
};

/** docs/api.md `RoutineRun`: a run with its report and findings. */
export interface RoutineRun {
  id: string;
  org: string;
  routine: string;
  routineTitle: string;
  status: string;
  trigger: string;
  startedBy: string | null;
  summary: string | null;
  report: string | null;
  cause: string | null;
  costUsdMicros: number;
  createdAt: Date;
  startedAt: Date | null;
  reportedAt: Date | null;
  finishedAt: Date | null;
  findings: RoutineFinding[];
}

export const decodeRoutineRun = (j: Json): RoutineRun => ({
  id: str(j, 'id', 'RoutineRun'),
  org: str(j, 'org', 'RoutineRun'),
  routine: str(j, 'routine', 'RoutineRun'),
  routineTitle: strOrNull(j, 'routine_title') ?? '',
  status: str(j, 'status', 'RoutineRun'),
  trigger: str(j, 'trigger', 'RoutineRun'),
  startedBy: strOrNull(j, 'started_by'),
  summary: strOrNull(j, 'summary'),
  report: strOrNull(j, 'report'),
  cause: strOrNull(j, 'cause'),
  costUsdMicros: intOrNull(j, 'cost_usd_micros') ?? 0,
  createdAt: time(j, 'created_at', 'RoutineRun'),
  startedAt: timeOrNull(j, 'started_at'),
  reportedAt: timeOrNull(j, 'reported_at'),
  finishedAt: timeOrNull(j, 'finished_at'),
  findings: list(j, 'findings', decodeRoutineFinding),
});
