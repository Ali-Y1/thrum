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

export const decodeFindingMatch = (j: Json): FindingMatch => ({
  key: str(j, 'key', 'FindingMatch'),
  title: str(j, 'title', 'FindingMatch'),
  state: strOrNull(j, 'state'),
  outcome: strOrNull(j, 'outcome'),
  similarity: numOrNull(j, 'similarity'),
});
