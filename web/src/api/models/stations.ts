import { type Json, bool, int, intOrNull, list, obj, objOrNull, str, strOrNull, strings, time, timeOrNull } from './decode';

// ---- Stations and lessons -----------------------------------------

/** A station's definition in an org: built in (`1`) or the org's latest (`custom-<n>`). */
export interface StationDefinition {
  version: string;
  body: string;
  custom: boolean;
}

/** `built in`, or `this organization's v3`. */
export function definitionLabel(d: StationDefinition): string {
  if (!d.custom) return 'built in';
  const n = Number.parseInt(d.version.replace('custom-', ''), 10);
  return `this organization's v${Number.isNaN(n) ? d.version : n}`;
}

export interface Budget {
  tokens: number;
  seconds: number;
  usdMicros: number;
}

/** What a station's agent may do; the runner enforces it. */
export interface StationTools {
  tools: string[];
  git: string[];
  commands: boolean;
  edits: boolean;
  refused: string[];
}

export interface StationView {
  station: string;
  /** The column it runs in; null when the workflow does not run it. */
  column: string | null;
  /** Its place among the column's stations, from 0. */
  place: number | null;
  model: string | null;
  effort: string | null;
  budget: Budget | null;
  runnerLabels: string[];
  tools: StationTools;
  definition: StationDefinition;
  activeLessons: number;
  proposedLessons: number;
  runs30d: number;
  sentBack30d: number;
  sentBackPrevious30d: number;
}

export const decodeStationView = (j: Json): StationView => {
  const b = objOrNull(j, 'budget');
  const t = objOrNull(j, 'tools') ?? {};
  const d = obj(j, 'definition', 'Station');
  return {
    station: str(j, 'station', 'Station'),
    column: strOrNull(j, 'column'),
    place: intOrNull(j, 'place'),
    model: strOrNull(j, 'model'),
    effort: strOrNull(j, 'effort'),
    budget: b
      ? {
          tokens: intOrNull(b, 'tokens') ?? 0,
          seconds: intOrNull(b, 'seconds') ?? 0,
          usdMicros: intOrNull(b, 'usd_micros') ?? 0,
        }
      : null,
    runnerLabels: strings(j, 'runner_labels'),
    tools: {
      tools: strings(t, 'tools'),
      git: strings(t, 'git'),
      commands: bool(t, 'commands'),
      edits: bool(t, 'edits'),
      refused: strings(t, 'refused'),
    },
    definition: {
      version: str(d, 'version', 'StationDefinition'),
      body: strOrNull(d, 'body') ?? '',
      custom: bool(d, 'custom'),
    },
    activeLessons: intOrNull(j, 'active_lessons') ?? 0,
    proposedLessons: intOrNull(j, 'proposed_lessons') ?? 0,
    runs30d: intOrNull(j, 'runs_30d') ?? 0,
    sentBack30d: intOrNull(j, 'sent_back_30d') ?? 0,
    sentBackPrevious30d: intOrNull(j, 'sent_back_previous_30d') ?? 0,
  };
};

/** `2 lessons · 1 to review`. */
export function lessonsLine(v: StationView): string {
  const followed = `${v.activeLessons} lesson${v.activeLessons === 1 ? '' : 's'}`;
  return v.proposedLessons === 0 ? followed : `${followed} · ${v.proposedLessons} to review`;
}

/** `Sent back 3× in 30 days, 5× the 30 before`. */
export const trendLine = (v: StationView): string =>
  `Sent back ${v.sentBack30d}× in 30 days, ${v.sentBackPrevious30d}× the 30 before`;

/** -1 when sent back less than before, 1 when more, 0 when the same. */
export const trend = (v: StationView): number => Math.sign(v.sentBack30d - v.sentBackPrevious30d);

/** One saved version of an org's definition; body null where it went back to built in. */
export interface DefinitionVersion {
  version: number;
  body: string | null;
  createdAt: Date;
  createdBy: string | null;
}

export interface Lesson {
  id: string;
  station: string;
  text: string;
  /** proposed, active, rejected or retired. */
  status: string;
  /** The item whose feedback taught it. */
  itemKey: string | null;
  artifactId: string | null;
  feedback: string | null;
  createdAt: Date;
  /** Who wrote it by hand; null when a run proposed it. */
  createdBy: string | null;
  decidedAt: Date | null;
  decidedBy: string | null;
}

export const decodeLesson = (j: Json): Lesson => ({
  id: str(j, 'id', 'Lesson'),
  station: str(j, 'station', 'Lesson'),
  text: str(j, 'text', 'Lesson'),
  status: str(j, 'status', 'Lesson'),
  itemKey: strOrNull(j, 'item_key'),
  artifactId: strOrNull(j, 'artifact_id'),
  feedback: strOrNull(j, 'feedback'),
  createdAt: time(j, 'created_at', 'Lesson'),
  createdBy: strOrNull(j, 'created_by'),
  decidedAt: timeOrNull(j, 'decided_at'),
  decidedBy: strOrNull(j, 'decided_by'),
});

/** `from AC-1: “Leave the export alone.”` */
export function lessonSource(l: Lesson): string | null {
  if (l.itemKey == null) return l.createdBy == null ? null : `written by ${l.createdBy}`;
  const said = l.feedback?.trim();
  return said ? `from ${l.itemKey}: “${said}”` : `from ${l.itemKey}`;
}

/** A station with its built-in definition, its versions and its lessons. */
export interface StationDetail {
  view: StationView;
  builtin: string;
  versions: DefinitionVersion[];
  lessons: Lesson[];
}

export const decodeStationDetail = (j: Json): StationDetail => ({
  view: decodeStationView(j),
  builtin: strOrNull(j, 'builtin') ?? '',
  versions: list(j, 'versions', (v) => ({
    version: int(v, 'version', 'DefinitionVersion'),
    body: strOrNull(v, 'body'),
    createdAt: time(v, 'created_at', 'DefinitionVersion'),
    createdBy: strOrNull(v, 'created_by'),
  })),
  lessons: list(j, 'lessons', decodeLesson),
});
