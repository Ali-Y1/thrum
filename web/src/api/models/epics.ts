import { type Json, bool, intOrNull, list, objOrNull, str, strOrNull } from './decode';
import { decodeOpenJob, decodeWaiting, type ItemSummary, type OpenJob, type PartWait, type Waiting, waitingFor, workingJob } from './items';
import { humanize, lifecycleStates, stateLabel } from './lifecycle';

// ---- Epics, staff only ---------------------------------------------------

/** The epic an item belongs to, as the item names it. */
export interface EpicRef {
  key: string;
  title: string;
}

export function epicRef(j: Json | null): EpicRef | null {
  if (!j || typeof j['key'] !== 'string') return null;
  return { key: j['key'], title: strOrNull(j, 'title') ?? '' };
}

/** How far an epic's members are: counted on every read, never stored. */
export interface EpicProgress {
  total: number;
  closedDone: number;
  closedWontDo: number;
  /** Open members per column, plan to ship. */
  byState: Record<string, number>;
  /** Members a station holds: needs human, fail or error. */
  held: number;
  /** Members with a queued or leased job. */
  working: number;
  /** Open members that wait for the reader, among those the reader sees. */
  needsYou: number;
}

export function epicProgress(j: Json | null): EpicProgress | null {
  if (!j) return null;
  const by = objOrNull(j, 'by_state') ?? {};
  const byState: Record<string, number> = {};
  for (const [k, v] of Object.entries(by)) if (typeof v === 'number') byState[k] = Math.trunc(v);
  return {
    total: intOrNull(j, 'total') ?? 0,
    closedDone: intOrNull(j, 'closed_done') ?? 0,
    closedWontDo: intOrNull(j, 'closed_wont_do') ?? 0,
    byState,
    held: intOrNull(j, 'held') ?? 0,
    working: intOrNull(j, 'working') ?? 0,
    needsYou: intOrNull(j, 'needs_you') ?? 0,
  };
}

export const epicClosed = (p: EpicProgress): number => p.closedDone + p.closedWontDo;

/** `3 of 10 closed · 2 in Build · 1 held`; the columns in board order, zeros left out. */
export function progressLine(p: EpicProgress): string {
  const known: readonly string[] = lifecycleStates;
  const columns = [...known, ...Object.keys(p.byState).filter((s) => !known.includes(s))];
  return [
    `${epicClosed(p)} of ${p.total} closed`,
    ...columns.flatMap((s) => ((p.byState[s] ?? 0) > 0 ? [`${p.byState[s]} in ${stateLabel(s)}`] : [])),
    p.held > 0 ? `${p.held} held` : null,
    p.working > 0 ? `${p.working} working` : null,
  ]
    .filter(Boolean)
    .join(' · ');
}

/** The states of an epic: not a column. */
export const epicStates = ['open', 'done', 'wont_do'] as const;

export const epicStateLabel = (state: string): string =>
  state === 'open' ? 'Open' : state === 'done' ? 'Done' : state === 'wont_do' ? "Won't do" : humanize(state);

export const isEpic = (i: { kind: string }): boolean => i.kind === 'epic';

/** One member of an epic as the epic's page shows it, in board order. */
export interface EpicMember {
  key: string;
  title: string;
  kind: string;
  state: string;
  outcome: string | null;
  /** What it waits for in its column, as an item's `waiting`: held, an approval, … */
  waiting: Waiting | null;
  /** It, or one of its parts, waits for the reader and no station works on it. */
  needsYou: boolean;
  /** Its blockers and how far each must get: the graph's edges. */
  waits: PartWait[];
  blocked: boolean;
  working: boolean;
  jobs: OpenJob[];
  /** How many parts it was split into. */
  parts: number;
}

export const decodeEpicMember = (j: Json): EpicMember => ({
  key: str(j, 'key', 'EpicMember'),
  title: strOrNull(j, 'title') ?? '',
  kind: strOrNull(j, 'kind') ?? 'task',
  state: str(j, 'state', 'EpicMember'),
  outcome: strOrNull(j, 'outcome'),
  waiting: decodeWaiting(objOrNull(j, 'waiting')),
  needsYou: bool(j, 'needs_you'),
  waits: list(j, 'waits', (w) => ({
    key: str(w, 'key', 'EpicWait'),
    until: strOrNull(w, 'until') ?? 'merged',
    reached: bool(w, 'reached'),
  })),
  blocked: bool(j, 'blocked'),
  working: bool(j, 'working'),
  jobs: list(j, 'jobs', decodeOpenJob),
  parts: intOrNull(j, 'parts') ?? 0,
});

/** An epic's card on the board, with the members the list holds, in its order. */
export interface EpicGroup {
  epic: ItemSummary;
  members: ItemSummary[];
}

/**
 * Splits the board's list: each epic with its members, and the loose items. A member
 * whose epic is not in the list (another filter) stays loose; one whose epic is,
 * is shown only under it.
 */
export function groupByEpic(items: ItemSummary[]): { epics: EpicGroup[]; loose: ItemSummary[] } {
  const groups = new Map<string, EpicGroup>();
  for (const i of items) if (isEpic(i)) groups.set(i.key, { epic: i, members: [] });
  const loose: ItemSummary[] = [];
  for (const i of items) {
    if (isEpic(i)) continue;
    const group = i.epic ? groups.get(i.epic.key) : undefined;
    if (group) group.members.push(i);
    else loose.push(i);
  }
  return { epics: [...groups.values()], loose };
}

/** Whether an epic's members stand in the board's columns: in them unless the reader grouped it. */
export const epicInColumns = (epic: ItemSummary): boolean => epic.inColumns ?? true;

/** The epic colours' slots: both apps draw the same six, light and dark. */
export const epicSlots = 6;

/** An epic's colour slot: the number after the org prefix (`AC-25` → 25), modulo six. */
export function epicSlot(key: string): number {
  const n = /^[^-]+-(\d+)/.exec(key);
  return n ? Number(n[1]) % epicSlots : 0;
}

/** An epic that is done, or closed as won't do. */
export const isFinishedEpic = (i: ItemSummary): boolean => isEpic(i) && (i.state === 'done' || i.state === 'wont_do');

/** What the board left out: finished epics, and items closed before `before`. */
export interface HiddenWork {
  epics: number;
  closed: number;
  before: Date;
}

/**
 * The board's list without its finished work: no finished epic but the one chosen,
 * no item closed more than [days] before [now] (one closed at a time the board does not say
 * reads as long ago). A hidden epic's members stay, and so stand in their columns. [hidden]
 * counts only what the epic filter would have shown.
 */
export function withoutFinished(
  list: ItemSummary[],
  filter: EpicFilter,
  days: number,
  now: Date,
): { list: ItemSummary[]; hidden: HiddenWork } {
  const before = new Date(now.getTime() - days * 86_400_000);
  const hidden: HiddenWork = { epics: 0, closed: 0, before };
  const inView = (i: ItemSummary) =>
    filter.kind === 'all' || (filter.kind === 'none' ? i.epic == null : i.epic?.key === filter.key);
  const kept = list.filter((i) => {
    if (isEpic(i)) {
      if (!isFinishedEpic(i) || (filter.kind === 'one' && filter.key === i.key)) return true;
      if (filter.kind === 'all') hidden.epics++;
      return false;
    }
    if (i.state !== 'close' || (i.closedAt != null && i.closedAt >= before)) return true;
    if (inView(i)) hidden.closed++;
    return false;
  });
  return { list: kept, hidden };
}

/** The board's epic filter, from the address: every item, items in no epic, or one epic's. */
export type EpicFilter = { kind: 'all' } | { kind: 'none' } | { kind: 'one'; key: string };

export function epicFilter(param: string | null): EpicFilter {
  const v = param?.trim();
  if (!v) return { kind: 'all' };
  if (v === 'none') return { kind: 'none' };
  return { kind: 'one', key: v };
}

/** What the board shows: the epics' lane, the cards in the columns, and the grouped members per column. */
export interface BoardShown {
  epics: EpicGroup[];
  cards: ItemSummary[];
  /** Per state: the grouped epics with members in that column, each with how many, in the lane's order. */
  grouped: Map<string, { key: string; count: number }[]>;
  /** One epic is chosen: its cards carry no epic tag. */
  single: boolean;
}

/**
 * Splits the board's list as the reader chose. All: every epic in the lane, the
 * loose items and the members of the epics in the columns as cards, the grouped members counted
 * per column. One epic: that epic alone and its members as cards, whatever the choice. None: no
 * lane, only items in no epic. [list] keeps the board's order; [mine] keeps only what needs the reader.
 * [flat], with every item: no lane, and every member a card in its column, whatever
 * was chosen per epic.
 */
export function boardShown(list: ItemSummary[], filter: EpicFilter, mine = false, flat = false): BoardShown {
  const all = groupByEpic(list);
  const { epics, loose } = mine ? needsYouOnly(all) : all;
  const order = new Map(list.map((i, n) => [i.key, n]));
  const inOrder = (items: ItemSummary[]) => [...items].sort((a, b) => order.get(a.key)! - order.get(b.key)!);
  const grouped = new Map<string, { key: string; count: number }[]>();
  if (filter.kind === 'none') {
    return { epics: [], cards: loose.filter((i) => i.epic == null), grouped, single: false };
  }
  if (filter.kind === 'one') {
    const chosen = epics.filter((g) => g.epic.key === filter.key);
    const members = [...chosen.flatMap((g) => g.members), ...loose.filter((i) => i.epic?.key === filter.key)];
    return { epics: chosen, cards: inOrder(members), grouped, single: true };
  }
  const cards = [...loose];
  if (flat) {
    for (const g of epics) cards.push(...g.members);
    return { epics: [], cards: inOrder(cards), grouped, single: false };
  }
  for (const g of epics) {
    if (epicInColumns(g.epic)) {
      cards.push(...g.members);
      continue;
    }
    const byState = new Map<string, number>();
    for (const m of g.members) byState.set(m.state, (byState.get(m.state) ?? 0) + 1);
    for (const [state, count] of byState) grouped.set(state, [...(grouped.get(state) ?? []), { key: g.epic.key, count }]);
  }
  return { epics, cards: inOrder(cards), grouped, single: false };
}

/**
 * The board's "Needs you" filter: the loose items that wait for the reader, and
 * each epic with only its members that do; an epic stays while its progress says one of its
 * members needs the reader, even when that member is not in the list.
 */
export function needsYouOnly(g: { epics: EpicGroup[]; loose: ItemSummary[] }): {
  epics: EpicGroup[];
  loose: ItemSummary[];
} {
  return {
    epics: g.epics
      .map((e) => ({ epic: e.epic, members: e.members.filter((m) => m.needsYou) }))
      .filter((e) => e.members.length > 0 || (e.epic.progress?.needsYou ?? 0) > 0),
    loose: g.loose.filter((i) => i.needsYou),
  };
}

// ---- How an epic reads: who it needs, what moves, what waits (design only) -------------

/** A member as the epic's card and page show it, from the board's list or the epic's detail. */
export interface MemberView {
  key: string;
  title: string;
  kind: string;
  state: string;
  outcome: string | null;
  waiting: Waiting | null;
  /** It waits for the reader. */
  needsYou: boolean;
  blocked: boolean;
  /** The waits that still hold it: `AC-4 until merged`. */
  holding: { key: string; until: string }[];
  job: OpenJob | null;
  working: boolean;
  /** How many parts it was split into. */
  parts: number;
}

export const memberFromSummary = (i: ItemSummary): MemberView => ({
  key: i.key,
  title: i.title,
  kind: i.kind,
  state: i.state,
  outcome: i.outcome,
  waiting: i.waiting,
  needsYou: i.needsYou,
  blocked: i.blocked,
  holding: waitingFor(i).map((w) => ({ key: w.key, until: w.until })),
  job: workingJob(i.jobs),
  working: i.jobs.length > 0,
  parts: i.parts.length,
});

export const memberFromDetail = (m: EpicMember): MemberView => ({
  key: m.key,
  title: m.title,
  kind: m.kind,
  state: m.state,
  outcome: m.outcome,
  waiting: m.waiting,
  needsYou: m.needsYou,
  blocked: m.blocked,
  holding: m.waits.filter((w) => !w.reached).map((w) => ({ key: w.key, until: w.until })),
  job: workingJob(m.jobs),
  working: m.working || m.jobs.length > 0,
  parts: m.parts,
});

/** The epic page's groups, in the order they show. */
export const memberGroups = ['needsYou', 'moving', 'waiting', 'done'] as const;
export type MemberGroup = (typeof memberGroups)[number];

export const memberGroupLabels: Record<MemberGroup, string> = {
  needsYou: 'Needs you',
  moving: 'Moving',
  waiting: 'Waiting on someone else',
  done: 'Done',
};

/**
 * Where a member stands: closed is done; a station on it moves it; what the board says
 * waits for the reader needs you; a blocker, or a person other than the reader,
 * makes it wait; anything else moves.
 */
export function memberGroup(m: MemberView): MemberGroup {
  if (m.outcome != null || m.state === 'close') return 'done';
  if (m.job != null || m.working) return 'moving';
  if (m.needsYou) return 'needsYou';
  if (m.blocked || m.waiting?.on != null) return 'waiting';
  return 'moving';
}

/** How many of [members] still wait for each member. */
export function dependentCounts(members: MemberView[]): Map<string, number> {
  const keys = new Set(members.map((m) => m.key));
  const counts = new Map<string, number>();
  for (const m of members) {
    for (const k of new Set(m.holding.map((w) => w.key))) {
      if (k !== m.key && keys.has(k)) counts.set(k, (counts.get(k) ?? 0) + 1);
    }
  }
  return counts;
}

/**
 * The members per group, each in the order given (board order), except that those
 * that need you come most-waited-on first: a member others wait for unblocks them.
 */
export function groupMembers<T extends MemberView>(members: T[]): Record<MemberGroup, T[]> {
  const out: Record<MemberGroup, T[]> = { needsYou: [], moving: [], waiting: [], done: [] };
  for (const m of members) out[memberGroup(m)].push(m);
  const dependents = dependentCounts(members);
  const order = new Map(members.map((m, i) => [m.key, i]));
  out.needsYou.sort(
    (a, b) => (dependents.get(b.key) ?? 0) - (dependents.get(a.key) ?? 0) || order.get(a.key)! - order.get(b.key)!,
  );
  return out;
}

/** The members "needs you" first, then moving, waiting and done. */
export const membersByUrgency = <T extends MemberView>(members: T[]): T[] => {
  const g = groupMembers(members);
  return memberGroups.flatMap((k) => g[k]);
};

/** An epic's counts in words: who it needs, what moves, what waits, how many are closed. */
export interface EpicCounts {
  total: number;
  needYou: number;
  moving: number;
  waiting: number;
  closed: number;
}

/**
 * The counts of an epic from its progress and the members at hand (a board list may
 * hold only some). "Needs you" is the board's, per reader: the progress
 * counts every member the reader sees, a held part included.
 */
export function epicCounts(progress: EpicProgress | null, members: MemberView[]): EpicCounts {
  const groups = groupMembers(members);
  const total = Math.max(progress?.total ?? 0, members.length);
  const closed = progress ? epicClosed(progress) : groups.done.length;
  const open = Math.max(0, total - closed);
  const needYou = Math.min(open, Math.max(progress?.needsYou ?? 0, groups.needsYou.length));
  const waiting = Math.min(open - needYou, groups.waiting.length);
  return { total, needYou, moving: Math.max(0, open - needYou - waiting), waiting, closed };
}

/** `9 need you · 1 moving · 0 of 10 done`; zero counts left out, the done count always there. */
export function countsLine(c: EpicCounts): string {
  if (c.total === 0) return 'No members yet';
  return [
    c.needYou > 0 ? `${c.needYou} need${c.needYou === 1 ? 's' : ''} you` : null,
    c.moving > 0 ? `${c.moving} moving` : null,
    c.waiting > 0 ? `${c.waiting} waiting` : null,
    `${c.closed} of ${c.total} done`,
  ]
    .filter(Boolean)
    .join(' · ');
}

/** One segment of an epic's bar: a column, or the closed members. */
export interface BarSegment {
  key: string;
  label: string;
  count: number;
  /** The colour token: the column's; closed takes Close's. */
  tone: string;
}

/** The bar's segments, furthest first: closed, then Ship back to Plan; zeros left out. */
export function barSegments(p: EpicProgress): BarSegment[] {
  const known: readonly string[] = lifecycleStates;
  const open = [...known.filter((s) => s !== 'close'), ...Object.keys(p.byState).filter((s) => !known.includes(s))];
  return [
    { key: 'closed', label: 'closed', count: epicClosed(p), tone: 'state-close' },
    ...[...open].reverse().map((s) => ({
      key: s,
      label: `in ${stateLabel(s)}`,
      count: p.byState[s] ?? 0,
      tone: known.includes(s) ? `state-${s}` : 'outline',
    })),
  ].filter((s) => s.count > 0);
}

/** A leading `[api 1/2] ` of a part's title: the part's tag says it already. */
