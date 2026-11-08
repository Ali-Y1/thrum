import { type Json, bool, intOrNull, list, obj, objOrNull, str, strOrNull, time } from './decode';
import { type Item, stationRun } from './items';

// ---- Decisions, staff only ---------------------------------------------

/** One choice a station offers. */
export interface DecisionOption {
  label: string;
  /** What choosing it does. */
  effect: string | null;
  recommended: boolean;
}

export const decodeDecisionOption = (j: Json): DecisionOption => ({
  label: str(j, 'label', 'DecisionOption'),
  effect: strOrNull(j, 'effect'),
  recommended: bool(j, 'recommended'),
});

/** How staff answered: an option's index or their own text, with an optional note. */
export interface DecisionAnswer {
  choice: number | null;
  other: string | null;
  note: string | null;
  by: string | null;
  at: Date;
}

/** A question a station asked staff, with its choices. */
export interface Decision {
  id: string;
  /** The station's own id for it, unique in its artifact: `adr-number`. */
  key: string;
  station: string;
  artifactId: string;
  question: string;
  why: string | null;
  options: DecisionOption[];
  /** A free-text answer is allowed. */
  other: boolean;
  /** The station holds the item until it is answered; otherwise it is answered before approving. */
  blocking: boolean;
  /** `open`, `answered` or `dropped`. */
  status: string;
  answer: DecisionAnswer | null;
  askedAt: Date;
}

export const decodeDecision = (j: Json): Decision => {
  const a = objOrNull(j, 'answer');
  const by = a ? objOrNull(a, 'by') : null;
  return {
    id: str(j, 'id', 'Decision'),
    key: strOrNull(j, 'key') ?? '',
    station: str(j, 'station', 'Decision'),
    artifactId: strOrNull(j, 'artifact_id') ?? '',
    question: str(j, 'question', 'Decision'),
    why: strOrNull(j, 'why'),
    options: list(j, 'options', decodeDecisionOption),
    other: bool(j, 'other', true),
    blocking: bool(j, 'blocking'),
    status: strOrNull(j, 'status') ?? 'open',
    answer: a
      ? {
          choice: intOrNull(a, 'choice'),
          other: strOrNull(a, 'other'),
          note: strOrNull(a, 'note'),
          by: by ? strOrNull(by, 'name') : null,
          at: time(a, 'at', 'DecisionAnswer'),
        }
      : null,
    askedAt: time(j, 'asked_at', 'Decision'),
  };
};

/** A decision of the org's list, with the item that asks it. */
export interface OrgDecision extends Decision {
  item: { key: string; title: string; state: string };
}

export const decodeOrgDecision = (j: Json): OrgDecision => {
  const item = obj(j, 'item', 'Decision');
  return {
    ...decodeDecision(j),
    item: {
      key: str(item, 'key', 'DecisionItem'),
      title: strOrNull(item, 'title') ?? '',
      state: strOrNull(item, 'state') ?? '',
    },
  };
};

/** What the org's list shows: `open`, `answered` or `dropped`. */
export const decisionStatuses = ['open', 'answered', 'dropped'] as const;

export const isOpenDecision = (d: Decision): boolean => d.status === 'open';

/** The answer as one line: the chosen option's label, or the text staff wrote. */
export function answerText(d: Decision): string | null {
  const a = d.answer;
  if (a == null) return null;
  if (a.choice != null) return d.options[a.choice]?.label ?? `option ${a.choice + 1}`;
  return a.other;
}

/**
 * The open, non-blocking decisions that stand before approving [station] on [item]:
 * those of the artifact up for approval (of the station, when none ran yet).
 */
export function decisionsBeforeApproving(item: Item, station: string): Decision[] {
  const run = stationRun(item, station);
  return item.decisions.filter(
    (d) =>
      isOpenDecision(d) &&
      !d.blocking &&
      d.station === station &&
      (run == null || d.artifactId === '' || d.artifactId === run.artifactId),
  );
}

/** What staff send: exactly one of an option's index (from 0) and their own text. */
export interface DecisionReply {
  choice?: number;
  other?: string;
  note?: string;
  /** Propose a lesson for the station that asked ("Apply to future items"). */
  lesson?: boolean;
}
