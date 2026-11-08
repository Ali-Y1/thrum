import { type Json, bool, intOrNull, list, numOrNull, obj, objOrNull, str, strOrNull, time, timeOrNull } from './decode';

// ---- Routines ---------------------------------------------------

/** docs/api.md `RoutineBody`: a routine as staff write it, kept as the board answers it. */
export type RoutineBody = Json;

/** docs/api.md `RoutineRunSummary`: one run as a routine's page lists it. */
export interface RoutineRunSummary {
  id: string;
  /** `queued`, `running`, `done`, `failed`, `expired` or `skipped`. */
  status: string;
  /** `schedule` or `manual`. */
  trigger: string;
  startedBy: string | null;
  summary: string | null;
  cause: string | null;
  costUsdMicros: number;
  /** New findings it reported, and findings it saw again. */
  proposed: number;
  repeats: number;
  createdAt: Date;
  /** When a runner took it. */
  startedAt: Date | null;
  finishedAt: Date | null;
}

export const decodeRoutineRunSummary = (j: Json): RoutineRunSummary => ({
  id: str(j, 'id', 'RoutineRunSummary'),
  status: str(j, 'status', 'RoutineRunSummary'),
  trigger: str(j, 'trigger', 'RoutineRunSummary'),
  startedBy: strOrNull(j, 'started_by'),
  summary: strOrNull(j, 'summary'),
  cause: strOrNull(j, 'cause'),
  costUsdMicros: intOrNull(j, 'cost_usd_micros') ?? 0,
  proposed: intOrNull(j, 'proposed') ?? 0,
  repeats: intOrNull(j, 'repeats') ?? 0,
  createdAt: time(j, 'created_at', 'RoutineRunSummary'),
  startedAt: timeOrNull(j, 'started_at'),
  finishedAt: timeOrNull(j, 'finished_at'),
});

/** docs/api.md `Routine`. */
export interface Routine {
  name: string;
  title: string;
  project: string;
  enabled: boolean;
  schedule: string;
  /** The schedule in words ("At 07:00."). */
  scheduleText: string;
  timezone: string;
  nextRunAt: Date | null;
  lastRun: RoutineRunSummary | null;
  /** Its latest runs, newest first: how it has been going. */
  recent: { id: string; status: string; createdAt: Date }[];
  /** Its findings that wait for staff. */
  proposed: number;
  body: RoutineBody;
  updatedBy: string | null;
  updatedAt: Date;
}

export const decodeRoutine = (j: Json): Routine => {
  const last = objOrNull(j, 'last_run');
  return {
    name: str(j, 'name', 'Routine'),
    title: str(j, 'title', 'Routine'),
    project: str(j, 'project', 'Routine'),
    enabled: bool(j, 'enabled', true),
    schedule: str(j, 'schedule', 'Routine'),
    scheduleText: strOrNull(j, 'schedule_text') ?? '',
    timezone: strOrNull(j, 'timezone') ?? 'UTC',
    nextRunAt: timeOrNull(j, 'next_run_at'),
    lastRun: last ? decodeRoutineRunSummary(last) : null,
    recent: list(j, 'recent', (r) => ({
      id: str(r, 'id', 'RecentRun'),
      status: str(r, 'status', 'RecentRun'),
      createdAt: time(r, 'created_at', 'RecentRun'),
    })),
    proposed: intOrNull(j, 'proposed') ?? 0,
    body: obj(j, 'body', 'Routine'),
    updatedBy: strOrNull(j, 'updated_by'),
    updatedAt: time(j, 'updated_at', 'Routine'),
  };
};

/** docs/api.md `RoutineDetail`: a routine and its latest runs. */
export interface RoutineDetail {
  routine: Routine;
  runs: RoutineRunSummary[];
}

export const decodeRoutineDetail = (j: Json): RoutineDetail => ({
  routine: decodeRoutine(obj(j, 'routine', 'RoutineDetail')),
  runs: list(j, 'runs', decodeRoutineRunSummary),
});

/** An item of the org: one like a finding, or the one it was filed as or added to. */
export interface FindingMatch {
  key: string;
  title: string;
  state: string | null;
  outcome: string | null;
  similarity: number | null;
}

const decodeFindingMatch = (j: Json): FindingMatch => ({
  key: str(j, 'key', 'FindingMatch'),
  title: str(j, 'title', 'FindingMatch'),
  state: strOrNull(j, 'state'),
  outcome: strOrNull(j, 'outcome'),
  similarity: numOrNull(j, 'similarity'),
});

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
