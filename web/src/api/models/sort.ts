import { type Json, bool, int, intOrNull, list, obj, objOrNull, str, strOrNull, time, timeOrNull } from './decode';
import { type Entry } from './items';

// ---- Sort ----------------------------------------------------------

/** An org's sort file, as `GET /orgs/{key}/sort` answers. Staff only. */
export interface SortSettings {
  /** The saved version; null when staff never saved one. */
  version: number | null;
  /** The file as JSON; null when the org has none, and is never sorted. */
  file: Json | null;
  createdAt: Date | null;
  createdBy: string | null;
  /** The board holds THRUM_OPENROUTER_KEY for the org. */
  key: boolean;
  /** Proposals of a tuned file waiting for staff: the sort needs them. */
  openProposals: number;
}

export const decodeSortSettings = (j: Json): SortSettings => {
  const at = strOrNull(j, 'created_at');
  return {
    version: typeof j['version'] === 'number' ? j['version'] : null,
    file: objOrNull(j, 'file'),
    createdAt: at == null ? null : new Date(at),
    createdBy: strOrNull(j, 'created_by'),
    key: bool(j, 'key'),
    openProposals: intOrNull(j, 'open_proposals') ?? 0,
  };
};

// ---- Sort tuning -----------------------------------------------------

export type SortProposalStatus = 'proposed' | 'accepted' | 'rejected' | 'stale';

/** One file's score on some replayed examples. */
export interface SortScore {
  agree: number;
  autoSet: number;
  autoSetAgree: number;
}

export interface SortScoreRow {
  /** `label:<group>`, `priority`, `complexity`, or `all` (last). */
  question: string;
  examples: number;
  current: SortScore;
  draft: SortScore;
}

/** An example the current file got right and the draft gets wrong. */
export interface SortRegression {
  item: string;
  question: string;
  source: string;
  truth: string;
  draft: string | null;
}

/** A draft of the org's next sort file that scored higher on the replay. */
export interface SortProposal {
  id: string;
  status: SortProposalStatus;
  baseVersion: number;
  base: Json | null;
  draft: Json;
  scores: SortScoreRow[];
  regressions: SortRegression[];
  reasons: { change: string; reason: string }[];
  examples: number;
  costUsdMicros: number;
  createdAt: Date;
  decidedBy: string | null;
  decidedAt: Date | null;
  note: string | null;
  edited: boolean;
  acceptedVersion: number | null;
}

const decodeSortScore = (j: Json | null): SortScore => ({
  agree: j == null ? 0 : (intOrNull(j, 'agree') ?? 0),
  autoSet: j == null ? 0 : (intOrNull(j, 'auto_set') ?? 0),
  autoSetAgree: j == null ? 0 : (intOrNull(j, 'auto_set_agree') ?? 0),
});

const proposalStatuses: readonly SortProposalStatus[] = ['proposed', 'accepted', 'rejected', 'stale'];

export const decodeSortProposal = (j: Json): SortProposal => {
  const status = str(j, 'status', 'SortProposal');
  return {
    id: str(j, 'id', 'SortProposal'),
    status: proposalStatuses.includes(status as SortProposalStatus) ? (status as SortProposalStatus) : 'stale',
    baseVersion: int(j, 'base_version', 'SortProposal'),
    base: objOrNull(j, 'base'),
    draft: obj(j, 'draft', 'SortProposal'),
    scores: list(j, 'scores', (r) => ({
      question: str(r, 'question', 'SortScoreRow'),
      examples: intOrNull(r, 'examples') ?? 0,
      current: decodeSortScore(objOrNull(r, 'current')),
      draft: decodeSortScore(objOrNull(r, 'draft')),
    })),
    regressions: list(j, 'regressions', (r) => ({
      item: strOrNull(r, 'item') ?? '',
      question: strOrNull(r, 'question') ?? '',
      source: strOrNull(r, 'source') ?? '',
      truth: strOrNull(r, 'truth') ?? '',
      draft: strOrNull(r, 'draft'),
    })),
    reasons: list(j, 'reasons', (r) => ({ change: strOrNull(r, 'change') ?? '', reason: strOrNull(r, 'reason') ?? '' })),
    examples: intOrNull(j, 'examples') ?? 0,
    costUsdMicros: intOrNull(j, 'cost_usd_micros') ?? 0,
    createdAt: time(j, 'created_at', 'SortProposal'),
    decidedBy: strOrNull(j, 'decided_by'),
    decidedAt: timeOrNull(j, 'decided_at'),
    note: strOrNull(j, 'note'),
    edited: bool(j, 'edited'),
    acceptedVersion: intOrNull(j, 'accepted_version'),
  };
};

/** One line of a diff: kept, removed from the first text, or added in the second. */
export interface DiffLine {
  kind: 'same' | 'removed' | 'added';
  text: string;
}

/** The lines of [a] and [b], kept, removed and added (a longest common subsequence). */
export function lineDiff(a: string, b: string): DiffLine[] {
  const x = a.split('\n');
  const y = b.split('\n');
  const lcs: number[][] = Array.from({ length: x.length + 1 }, () => new Array<number>(y.length + 1).fill(0));
  for (let i = x.length - 1; i >= 0; i--) {
    for (let j = y.length - 1; j >= 0; j--) {
      lcs[i]![j] = x[i] === y[j] ? lcs[i + 1]![j + 1]! + 1 : Math.max(lcs[i + 1]![j]!, lcs[i]![j + 1]!);
    }
  }
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < x.length || j < y.length) {
    if (i < x.length && j < y.length && x[i] === y[j]) {
      out.push({ kind: 'same', text: x[i]! });
      i++;
      j++;
    } else if (i < x.length && (j === y.length || lcs[i + 1]![j]! >= lcs[i]![j + 1]!)) {
      out.push({ kind: 'removed', text: x[i]! });
      i++;
    } else {
      out.push({ kind: 'added', text: y[j]! });
      j++;
    }
  }
  return out;
}

/** Whether a timeline entry is the board's sort's: its run, or a mark it set. */
export const isSortEntry = (e: Entry): boolean => e.data['by'] === 'sort' || e.data['station'] === 'sort';
