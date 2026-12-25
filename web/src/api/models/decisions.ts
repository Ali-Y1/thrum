import { type Json, bool, intOrNull, list, obj, objOrNull, str, strOrNull, time, timeOrNull } from './decode';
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
  /** The board took the likeliest option after nobody answered; `by` is null. */
  settled: boolean;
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
  /**
   * An open label decision of the sort: the board answers it then with its recommended option
   * unless staff answer first. Null for every other decision.
   */
  settlesAt: Date | null;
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
          settled: bool(a, 'settled'),
        }
      : null,
    askedAt: time(j, 'asked_at', 'Decision'),
    settlesAt: timeOrNull(j, 'settles_at'),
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

/** Open, and the board settles it by itself unless staff answer first. */
export const settlesItself = (d: Decision): boolean => isOpenDecision(d) && d.settlesAt != null;

/**
 * Open, and only staff answer it: what `decisions_open` counts, the ones the board settles left
 * out.
 */
export const awaitsStaff = (d: Decision): boolean => isOpenDecision(d) && d.settlesAt == null;

/** An open decision with the option its station recommends: what "Take the recommended" answers. */
export interface RecommendedAnswer<D extends Decision = Decision> {
  decision: D;
  /** The option's index, as the answer sends it. */
  choice: number;
  option: DecisionOption;
}

/** The open decisions among [decisions] that have a recommended option, each with it, in their order. */
export function recommendedAnswers<D extends Decision>(decisions: D[]): RecommendedAnswer<D>[] {
  const out: RecommendedAnswer<D>[] = [];
  for (const decision of decisions) {
    if (!isOpenDecision(decision)) continue;
    const choice = decision.options.findIndex((o) => o.recommended);
    if (choice >= 0) out.push({ decision, choice, option: decision.options[choice]! });
  }
  return out;
}

/** [decisions] by the item that asks them: the items in the order they first appear, each with its decisions in theirs. */
export function decisionsByItem(decisions: OrgDecision[]): { item: OrgDecision['item']; decisions: OrgDecision[] }[] {
  const groups = new Map<string, { item: OrgDecision['item']; decisions: OrgDecision[] }>();
  for (const d of decisions) {
    const group = groups.get(d.item.key);
    if (group) group.decisions.push(d);
    else groups.set(d.item.key, { item: d.item, decisions: [d] });
  }
  return [...groups.values()];
}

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
