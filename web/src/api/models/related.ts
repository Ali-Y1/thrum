import { type Json, bool, boolOrNull, intOrNull, list, numOrNull, obj, objOrNull, str, strOrNull, time, timeOrNull } from './decode';

// ---- Related items by meaning ------------------------------------------

/** How embedding stands for an org (GET /orgs/{key}/embeddings, staff). */
export interface EmbeddingsStatus {
  /** The board embeds items (THRUM_EMBEDDINGS_URL and _MODEL set). */
  on: boolean;
  model: string | null;
  minSimilarity: number;
  /** The org's items that are embedded: not epics, not parts. */
  items: number;
  /** Those with a vector of the current model and text. */
  embedded: number;
  /** The refresh waits after a failed call until then. */
  pausedUntil: Date | null;
  /** Set while the org's calls fail. */
  failing: { since: Date; cause: string } | null;
}

export const decodeEmbeddingsStatus = (j: Json): EmbeddingsStatus => {
  const failing = objOrNull(j, 'failing');
  return {
    on: bool(j, 'on'),
    model: strOrNull(j, 'model'),
    minSimilarity: numOrNull(j, 'min_similarity') ?? 0,
    items: intOrNull(j, 'items') ?? 0,
    embedded: intOrNull(j, 'embedded') ?? 0,
    pausedUntil: timeOrNull(j, 'paused_until'),
    failing:
      failing == null ? null : { since: time(failing, 'since', 'Embeddings'), cause: str(failing, 'cause', 'Embeddings') },
  };
};

// ---- Related items tuning --------------------------------------------

/** One setting's score on the org's marks: right among those given, and found. */
export interface TuningScore {
  floor: number | null;
  identifiersFirst: boolean;
  rightAmongGiven: number | null;
  foundShare: number | null;
}

/** The balance of right among those given and found; null when unknown. */
export const tuningF1 = (s: TuningScore | null): number | null => {
  if (s == null || s.rightAmongGiven == null || s.foundShare == null) return null;
  const sum = s.rightAmongGiven + s.foundShare;
  return sum > 0 ? (2 * s.rightAmongGiven * s.foundShare) / sum : null;
};

const decodeTuningScore = (j: Json | null): TuningScore | null =>
  j == null
    ? null
    : {
        floor: numOrNull(j, 'floor'),
        identifiersFirst: bool(j, 'identifiers_first', true),
        rightAmongGiven: numOrNull(j, 'right_among_given'),
        foundShare: numOrNull(j, 'found_share'),
      };

export type RelatedTuningStatus = 'running' | 'proposed' | 'no_better' | 'failed' | 'accepted' | 'rejected' | 'stale';

/** One run: the judge marks candidates, the eval scores every setting, the best is proposed. */
export interface RelatedTuning {
  id: string;
  status: RelatedTuningStatus;
  startedAt: Date;
  finishedAt: Date | null;
  /** Progress while running: items judged of those to judge. */
  toJudge: number;
  judged: number;
  costUsdMicros: number;
  baseMinSimilarity: number;
  baseIdentifiers: boolean;
  /** What it proposes; null unless it found a better setting. */
  minSimilarity: number | null;
  identifiersFirst: boolean | null;
  base: TuningScore | null;
  best: TuningScore | null;
  cause: string | null;
  decidedBy: string | null;
  /** While it runs: its judge waits for a runner (`queued`) or a runner judges (`leased`). */
  judge: 'queued' | 'leased' | null;
}

const TUNING_STATUSES: RelatedTuningStatus[] = ['running', 'proposed', 'no_better', 'failed', 'accepted', 'rejected', 'stale'];

export const decodeRelatedTuning = (j: Json): RelatedTuning => {
  const status = str(j, 'status', 'RelatedTuning') as RelatedTuningStatus;
  const scores = objOrNull(j, 'scores');
  return {
    id: str(j, 'id', 'RelatedTuning'),
    status: TUNING_STATUSES.includes(status) ? status : 'failed',
    startedAt: time(j, 'started_at', 'RelatedTuning'),
    finishedAt: timeOrNull(j, 'finished_at'),
    toJudge: intOrNull(j, 'to_judge') ?? 0,
    judged: intOrNull(j, 'judged') ?? 0,
    costUsdMicros: intOrNull(j, 'cost_usd_micros') ?? 0,
    baseMinSimilarity: numOrNull(j, 'base_min_similarity') ?? 0,
    baseIdentifiers: bool(j, 'base_identifiers', true),
    minSimilarity: numOrNull(j, 'min_similarity'),
    identifiersFirst: boolOrNull(j, 'identifiers_first'),
    base: scores == null ? null : decodeTuningScore(objOrNull(scores, 'base')),
    best: scores == null ? null : decodeTuningScore(objOrNull(scores, 'best')),
    cause: strOrNull(j, 'cause'),
    decidedBy: strOrNull(j, 'decided_by'),
    judge: strOrNull(j, 'judge') === 'queued' ? 'queued' : strOrNull(j, 'judge') === 'leased' ? 'leased' : null,
  };
};

/** Where related items stand for an org (GET /orgs/{key}/related/tuning, staff). */
export interface RelatedTuningView {
  embeddings: boolean;
  setting: { minSimilarity: number; identifiersFirst: boolean; tuned: boolean };
  defaultMinSimilarity: number;
  /** Newest first. */
  tunings: RelatedTuning[];
}

export const decodeRelatedTuningView = (j: Json): RelatedTuningView => {
  const setting = obj(j, 'setting', 'RelatedTuningView');
  return {
    embeddings: bool(j, 'embeddings'),
    setting: {
      minSimilarity: numOrNull(setting, 'min_similarity') ?? 0,
      identifiersFirst: bool(setting, 'identifiers_first', true),
      tuned: bool(setting, 'tuned'),
    },
    defaultMinSimilarity: numOrNull(j, 'default_min_similarity') ?? 0,
    tunings: list(j, 'tunings', decodeRelatedTuning),
  };
};
