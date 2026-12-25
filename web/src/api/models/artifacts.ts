import { type FileRef, decodeFileRef } from './conversation';
import { type DecisionOption, decodeDecisionOption } from './decisions';
import { type Json, bool, intOrNull, list, obj, objOrNull, str, strOrNull, time } from './decode';
import { type Link, type ThinkingChoice, decodeLink, thinkingChoice } from './items';

// ---- Artifacts --------------------------------------------------------------

/** The subset of `artifact/v2` and `artifact/v3` the app shows. */
export interface Artifact {
  /** `artifact/v2` or `artifact/v3`. */
  schema: string;
  id: string;
  item: string;
  column: string;
  step: number;
  station: { kind: string; name: string; version: string };
  runner: { kind: string; id: string; runUrl: string | null };
  /** Absent only when the run broke before a model was chosen. */
  modelName: string | null;
  startedAt: Date;
  finishedAt: Date;
  /** `pass`, `fail`, `needs_human` or `error`. */
  verdict: string;
  summary: string;
  body: string;
  files: FileRef[];
  links: Link[];
  cost: { tokensIn: number; tokensOut: number; usdMicros: number };
  /** v3: what it asks of the next station on the item. */
  next: ThinkingChoice | null;
  /** v3: the decisions it asks staff. */
  decisions: ArtifactDecision[];
  /**
   * v3, an `error` run's only: why it ended, when its runner could tell: the
   * runner's trouble or the run's budget (`causeLabel`).
   */
  cause: string | null;
}

/** A decision as the artifact asks it; the board keeps the answer, not the artifact. */
export interface ArtifactDecision {
  id: string;
  question: string;
  why: string | null;
  options: DecisionOption[];
  other: boolean;
}

export const decodeArtifact = (j: Json): Artifact => {
  const model = objOrNull(j, 'model');
  const station = obj(j, 'station', 'Artifact');
  const runner = obj(j, 'runner', 'Artifact');
  const cost = objOrNull(j, 'cost') ?? {};
  return {
    schema: strOrNull(j, 'schema') ?? 'artifact/v2',
    id: str(j, 'id', 'Artifact'),
    item: str(j, 'item', 'Artifact'),
    column: strOrNull(j, 'column') ?? '',
    step: intOrNull(j, 'step') ?? 0,
    station: {
      kind: str(station, 'kind', 'StationRef'),
      name: strOrNull(station, 'name') ?? '',
      version: strOrNull(station, 'version') ?? '',
    },
    runner: {
      kind: str(runner, 'kind', 'RunnerRef'),
      id: str(runner, 'id', 'RunnerRef'),
      runUrl: strOrNull(runner, 'run_url'),
    },
    modelName: model ? strOrNull(model, 'name') : null,
    startedAt: time(j, 'started_at', 'Artifact'),
    finishedAt: time(j, 'finished_at', 'Artifact'),
    verdict: str(j, 'verdict', 'Artifact'),
    summary: strOrNull(j, 'summary') ?? '',
    body: strOrNull(j, 'body') ?? '',
    files: list(j, 'files', decodeFileRef),
    links: list(j, 'links', decodeLink),
    cost: {
      tokensIn: intOrNull(cost, 'tokens_in') ?? 0,
      tokensOut: intOrNull(cost, 'tokens_out') ?? 0,
      usdMicros: intOrNull(cost, 'usd_micros') ?? 0,
    },
    next: thinkingChoice(objOrNull(j, 'next')),
    decisions: list(j, 'decisions', (d) => ({
      id: str(d, 'id', 'ArtifactDecision'),
      question: str(d, 'question', 'ArtifactDecision'),
      why: strOrNull(d, 'why'),
      options: list(d, 'options', decodeDecisionOption),
      other: bool(d, 'other', true),
    })),
    cause: strOrNull(j, 'cause'),
  };
};
