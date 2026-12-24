import { type Json, bool, boolOrNull, int, intOrNull, list, obj, objOrNull, str, stringMap, strings, strOrNull, time, timeOrNull } from './decode';
import { type Decision, decodeDecision } from './decisions';
import { decodeEpicMember, type EpicMember, epicProgress, type EpicProgress, epicRef, type EpicRef } from './epics';
import { type Space, spaceOrNull } from './identity';
import { humanize, outcomeLabel, stateLabel, stationLabel, verdictLabel } from './lifecycle';
import { type ProjectRef } from './orgs';

// ---- Items ------------------------------------------------------------------

/** What an item waits for inside its column when no station works on it. */
export interface Waiting {
  /** `reporter`, `held`, `blocked`, `approval`, `tester` or `merge`. */
  kind: string;
  /** The station that holds it, or whose output waits for approval. */
  station: string | null;
  /** How the held station's last run ended. */
  verdict: string | null;
  /**
   * Who must act: `reporter`, `staff` or `tester`; null for `blocked`, which
   * waits for another item. Whether that is the reader is the item's `needsYou`.
   */
  on: string | null;
  /**
   * A merge's, staff only: the CI jobs that failed again on its head after the
   * board reran them once. Absent when none.
   */
  ciFailed?: string[];
  /**
   * A merge's in a project with `merge_after_review`, staff only: whether the board
   * merges it and once what, or why staff do. Absent otherwise.
   */
  board?: BoardMerge;
}

/** docs/api.md `BoardMerge`. */
export interface BoardMerge {
  merges: boolean;
  because: string;
  /** The contract files its pull requests touch, when they are why staff merge it. */
  contractFiles: number | null;
}

export const decodeWaiting = (w: Json | null): Waiting | null => {
  if (!w) return null;
  const ciFailed = strings(w, 'ci_failed');
  const b = objOrNull(w, 'board');
  return {
    kind: str(w, 'kind', 'Waiting'),
    station: strOrNull(w, 'station'),
    verdict: strOrNull(w, 'verdict'),
    on: strOrNull(w, 'on'),
    ...(ciFailed.length > 0 ? { ciFailed } : {}),
    ...(b
      ? {
          board: {
            merges: bool(b, 'merges'),
            because: strOrNull(b, 'because') ?? '',
            contractFiles: intOrNull(b, 'contract_files'),
          },
        }
      : {}),
  };
};

/**
 * What a merge wait says of the board's merge: "The board merges this when …", or
 * "Waits for you: touches 2 contract files". Null without one.
 */
export function boardMergeLabel(w: Waiting): string | null {
  const b = w.board;
  if (!b) return null;
  if (b.merges) return `The board merges this when ${b.because}`;
  if (b.contractFiles) return `Waits for you: touches ${b.contractFiles} contract file${b.contractFiles === 1 ? '' : 's'}`;
  return `Waits for you: ${b.because}`;
}

/** Who a wait is for, after "waiting for": `the reporter`, `staff`, `a tester`. */
export const waitsOnLabel = (on: string | null): string =>
  on === 'reporter' ? 'the reporter' : on === 'staff' ? 'staff' : on === 'tester' ? 'a tester' : 'someone';

/**
 * What the card says, to the reader: what waits for them when [needsYou], else who
 * it waits for. Null for `blocked`, which the card says with its links.
 */
export function waitingLabel(w: Waiting, needsYou: boolean): string | null {
  switch (w.kind) {
    case 'reporter':
      return needsYou ? 'Waits for your answer' : 'Waiting for the reporter';
    case 'held': {
      const held =
        `Held by the ${stationLabel(w.station ?? 'station').toLowerCase()}: ` +
        verdictLabel(w.verdict ?? 'fail');
      return needsYou ? held : `${held} · waiting for staff`;
    }
    case 'approval':
      return needsYou
        ? `${stationLabel(w.station ?? 'plan')} to approve`
        : `${stationLabel(w.station ?? 'plan')} waiting for staff`;
    case 'tester':
      return needsYou ? 'Waits for your test' : 'Waiting for a tester';
    case 'merge': {
      // The board merges it itself.
      if (w.board?.merges) return boardMergeLabel(w);
      const merge = needsYou ? 'Waits for you to merge' : 'Waiting for staff to merge';
      // CI failed again after the board's one rerun.
      return w.ciFailed?.length ? `${merge} · CI failed again: ${w.ciFailed.join(', ')}` : merge;
    }
    default:
      return null;
  }
}

/** A station run waiting for a runner (`queued`) or held by one (`leased`). */
export interface OpenJob {
  station: string;
  status: string;
  createdAt: Date;
  /** The runner's name, or the person whose Claude Code session took it. */
  by: string | null;
  /** A person's own session holds it (the thrum plugin), not a runner. */
  claimed: boolean;
}

export const decodeOpenJob = (j: Json): OpenJob => ({
  station: str(j, 'station', 'OpenJob'),
  status: str(j, 'status', 'OpenJob'),
  createdAt: time(j, 'created_at', 'OpenJob'),
  by: strOrNull(j, 'by'),
  claimed: bool(j, 'claimed'),
});

export const isRunning = (j: OpenJob): boolean => j.status === 'leased';

/** The first station running, else the first one waiting. */
export function workingJob(jobs: OpenJob[]): OpenJob | null {
  return jobs.find(isRunning) ?? jobs[0] ?? null;
}

/** A part's place in its repository's stack: `[api 1/2]`. */
export interface StackPlace {
  index: number;
  size: number;
}

function stackPlace(j: Json | null): StackPlace | null {
  if (!j) return null;
  const index = intOrNull(j, 'index');
  const size = intOrNull(j, 'size');
  return index == null || size == null ? null : { index, size };
}

/** `api 1/2`; the repository alone when the part has no stack place. */
export const stackLabel = (repository: string, stack: StackPlace | null): string =>
  stack == null ? repository : `${repository} ${stack.index}/${stack.size}`;

/** The item a part belongs to, and the part's share of its work. */
export interface PartOf {
  key: string;
  title: string;
  number: number;
  repository: string;
  /** Markdown: the spec's tasks that belong to this part. */
  tasks: string;
  stack: StackPlace | null;
  /** The part it stacks on got commits since its last passing build. */
  behind: boolean;
  /** The branch it builds on while that part is unmerged; null: the default. */
  base: string | null;
}

/** One edge of the parts' graph, and how it waits: `stack` or `merged`. */
export interface PartWait {
  key: string;
  until: string;
  reached: boolean;
}

export interface Link {
  /** `pull_request`, `commit`, `run`, `release`, `item` or `other`. */
  kind: string;
  url: string;
  title: string | null;
}

export const decodeLink = (j: Json): Link => ({
  kind: strOrNull(j, 'kind') ?? 'other',
  url: str(j, 'url', 'Link'),
  title: strOrNull(j, 'title'),
});

/** A part staff file by hand (`POST /items/{key}/parts`); `after` names parts by number. */
export interface SplitPart {
  title: string;
  repository: string;
  tasks: string;
  /** A bare number waits for that part to be merged; `stack` builds on its passed build. */
  after: (number | { part: number; wait: 'stack' | 'merged' })[];
  /** A pull request the item links, which this part takes over. */
  pullRequest?: string;
}

/** One part of a split item, as it stands. */
export interface PartLine {
  key: string;
  title: string;
  number: number;
  repository: string;
  state: string;
  outcome: string | null;
  /** The keys of the sibling parts it waits for: the graph's edges. */
  after: string[];
  /** The same edges with how each waits; empty from an older board. */
  waits: PartWait[];
  blocked: boolean;
  working: boolean;
  jobs: OpenJob[];
  stack: StackPlace | null;
  branch: string | null;
  base: string | null;
  behind: boolean;
  pullRequest: Link | null;
  /** What it waits for, as its own card says: `merge` once its check and review passed. */
  waiting: Waiting | null;
  /** It waits for the reader, and nothing works on it. */
  needsYou: boolean;
}

export const decodePartLine = (j: Json): PartLine => {
  const pr = objOrNull(j, 'pull_request');
  return {
    key: str(j, 'key', 'Part'),
    title: strOrNull(j, 'title') ?? '',
    number: intOrNull(j, 'number') ?? 0,
    repository: strOrNull(j, 'repository') ?? '',
    state: str(j, 'state', 'Part'),
    outcome: strOrNull(j, 'outcome'),
    after: strings(j, 'after'),
    waits: list(j, 'waits', (w) => ({
      key: str(w, 'key', 'PartWait'),
      until: strOrNull(w, 'until') ?? 'merged',
      reached: bool(w, 'reached'),
    })),
    blocked: bool(j, 'blocked'),
    working: bool(j, 'working'),
    jobs: list(j, 'jobs', decodeOpenJob),
    stack: stackPlace(objOrNull(j, 'stack')),
    branch: strOrNull(j, 'branch'),
    base: strOrNull(j, 'base'),
    behind: bool(j, 'behind'),
    pullRequest: pr && typeof pr['url'] === 'string' ? decodeLink(pr) : null,
    waiting: decodeWaiting(objOrNull(j, 'waiting')),
    needsYou: bool(j, 'needs_you'),
  };
};

/** `api 1/2`, or the repository alone outside a stack. */
export const partPlace = (p: { repository: string; stack: StackPlace | null }): string =>
  stackLabel(p.repository, p.stack);

/** The edges a part waits on: its waits, else `after` read as `merged` waits. */
export const partEdges = (p: PartLine): PartWait[] =>
  p.waits.length > 0 ? p.waits : p.after.map((key) => ({ key, until: 'merged', reached: false }));

/** The waits that still hold it. */
export const partHolding = (p: PartLine): PartWait[] => p.waits.filter((w) => !w.reached);

/** Merged: in Test, Ship, or closed as done. */
export const isMerged = (p: { state: string; outcome: string | null }): boolean =>
  p.state === 'test' || p.state === 'ship' || (p.state === 'close' && p.outcome === 'done');

/** A "blocked by" link: the item's build waits until [key] gets to [until]. */
export interface WaitLink {
  key: string;
  title: string;
  /** Where the blocker stands. */
  state: string;
  /** `stack`, `merged`, `verified` or `released`. */
  until: string;
  reached: boolean;
  /** Who made the link, for staff; null for one the board made at a split. */
  setBy: WaitSetBy | null;
  /** Why, in the words of the station that declared it; for staff. */
  reason: string | null;
  /** On a part: the item whose link this is; it is dropped there. */
  via: string | null;
}

/** Who made a wait: a person, or the agent of the plan or spec that declared it. */
export interface WaitSetBy {
  /** `staff` or `agent`. */
  kind: string;
  name: string | null;
  /** `plan` or `spec`, for an agent. */
  station: string | null;
}

const decodeWaitLink = (w: Json): WaitLink => {
  const by = objOrNull(w, 'set_by');
  return {
    key: str(w, 'key', 'Wait'),
    title: strOrNull(w, 'title') ?? '',
    state: str(w, 'state', 'Wait'),
    until: str(w, 'until', 'Wait'),
    reached: bool(w, 'reached'),
    setBy: by ? { kind: str(by, 'kind', 'Wait.set_by'), name: strOrNull(by, 'name'), station: strOrNull(by, 'station') } : null,
    reason: strOrNull(w, 'reason'),
    via: strOrNull(w, 'via'),
  };
};

/** Who made a wait, as the item page says it under the link: `Set by the plan station`. */
export const waitSetByLabel = (w: WaitLink): string | null => {
  if (!w.setBy) return null;
  if (w.setBy.kind === 'agent') return `Set by the ${(w.setBy.station ?? 'a').toLowerCase()} station`;
  return `Set by ${w.setBy.name ?? 'staff'}`;
};

/** What a link may wait for, in order. */
export const untilChoices = ['stack', 'merged', 'verified', 'released'] as const;

/** What a link waits for, as a sentence's end: `until merged`. */
export const untilLabel = (until: string): string =>
  until === 'stack' ? 'until its build passes (a stack)' : `until ${humanize(until).toLowerCase()}`;

export interface ItemSummary {
  key: string;
  title: string;
  /** `bug`, `feature` or `task`. */
  kind: string;
  state: string;
  outcome: string | null;
  waiting: Waiting | null;
  /** It waits for the reader; false for an epic, whose progress counts its members. */
  needsYou: boolean;
  project: ProjectRef;
  /** Null for an internal item (filed by staff). */
  space: Space | null;
  reporter: { id: string; name: string } | null;
  jobs: OpenJob[];
  partOf: PartOf | null;
  parts: PartLine[];
  blockedBy: WaitLink[];
  blocked: boolean;
  branch: string | null;
  /** Staff only: its open decisions; 0 for others. */
  decisionsOpen: number;
  /** Staff only: the epic it belongs to; null for others and for an item in none. */
  epic: EpicRef | null;
  /** An epic's progress, derived from its members; null for any other kind. */
  progress: EpicProgress | null;
  /**
   * An epic's: the reader's choice, its members in the board's columns (true until
   * they choose) or grouped on its card; null for any other kind.
   */
  inColumns: boolean | null;
  /** Staff only: `urgent`, `high`, `normal` or `low`; a part shows its parent's. Null for others. */
  priority: string | null;
  /** Staff only: what staff tagged it with, sorted; empty for others. */
  labels: string[];
  createdAt: Date;
  updatedAt: Date;
  /** When it reached Close; null while it is open, and for an epic. */
  closedAt: Date | null;
  /**
   * Staff only: the person whose own session drives it; no runner takes its jobs
   * while it holds. Null for others, and while nobody drives it.
   */
  driven: Driven | null;
}

/** Who drives an item from their own session, and until when unless their work renews it. */
export interface Driven {
  by: string;
  since: Date;
  until: Date;
}

function decodeDriven(j: Json | null): Driven | null {
  if (!j || typeof j['by'] !== 'string') return null;
  return { by: j['by'], since: time(j, 'since', 'Drive'), until: time(j, 'until', 'Drive') };
}

/** Most urgent first, as the board sorts. */
export const priorities = ['urgent', 'high', 'normal', 'low'] as const;

export const decodeItemSummary = (j: Json): ItemSummary => {
  const waiting = objOrNull(j, 'waiting');
  const reporter = objOrNull(j, 'reporter');
  const project = obj(j, 'project', 'Item');
  const partOf = objOrNull(j, 'part_of');
  return {
    key: str(j, 'key', 'Item'),
    title: str(j, 'title', 'Item'),
    kind: str(j, 'kind', 'Item'),
    state: str(j, 'state', 'Item'),
    outcome: strOrNull(j, 'outcome'),
    waiting: decodeWaiting(waiting),
    needsYou: bool(j, 'needs_you'),
    project: {
      slug: str(project, 'slug', 'Project'),
      name: strOrNull(project, 'name') ?? str(project, 'slug', 'Project'),
    },
    space: spaceOrNull(j, 'space'),
    reporter: reporter
      ? { id: str(reporter, 'id', 'PersonRef'), name: strOrNull(reporter, 'name') ?? '' }
      : null,
    jobs: list(j, 'jobs', decodeOpenJob),
    partOf: partOf
      ? {
          key: str(partOf, 'key', 'Part of'),
          title: strOrNull(partOf, 'title') ?? '',
          number: intOrNull(partOf, 'number') ?? 0,
          repository: strOrNull(partOf, 'repository') ?? '',
          tasks: strOrNull(partOf, 'tasks') ?? '',
          stack: stackPlace(objOrNull(partOf, 'stack')),
          behind: bool(partOf, 'behind'),
          base: strOrNull(partOf, 'base'),
        }
      : null,
    parts: list(j, 'parts', decodePartLine),
    blockedBy: list(j, 'blocked_by', decodeWaitLink),
    blocked: bool(j, 'blocked'),
    branch: strOrNull(j, 'branch'),
    decisionsOpen: intOrNull(j, 'decisions_open') ?? 0,
    epic: epicRef(objOrNull(j, 'epic')),
    progress: epicProgress(objOrNull(j, 'progress')),
    inColumns: boolOrNull(j, 'in_columns'),
    priority: strOrNull(j, 'priority'),
    labels: strings(j, 'labels'),
    createdAt: time(j, 'created_at', 'Item'),
    updatedAt: time(j, 'updated_at', 'Item'),
    closedAt: timeOrNull(j, 'closed_at'),
    driven: decodeDriven(objOrNull(j, 'driven')),
  };
};

/** The links that still hold it. */
export const waitingFor = (i: ItemSummary): WaitLink[] => i.blockedBy.filter((w) => !w.reached);

const stackPrefix = /^\s*\[\s*([^\]\s]+)\s+\d+\s*\/\s*\d+\s*\]\s*/;

/** A part's own title, without a leading `[repo i/n]`. */
export const partTitle = (p: { title: string }): string => {
  const stripped = p.title.replace(stackPrefix, '');
  return stripped.trim() === '' ? p.title : stripped;
};

/**
 * The repository's short name for a part's tag: the name its title's `[api 1/2]`
 * gives, else the repository without its owner and without the leading words its
 * siblings share (`acme-api`, `acme-web` → `api`, `web`).
 */
export function repoShortName(p: { title: string; repository: string }, siblings: { repository: string }[] = []): string {
  const fromTitle = stackPrefix.exec(p.title)?.[1];
  if (fromTitle) return fromTitle;
  const base = (r: string) => r.slice(r.lastIndexOf('/') + 1);
  const name = base(p.repository);
  const names = [...new Set(siblings.map((s) => base(s.repository)).filter(Boolean))];
  if (names.length < 2 || !names.includes(name)) return name;
  const words = names.map((n) => n.split('-'));
  let shared = 0;
  while (words.every((w) => w.length > shared + 1 && w[shared] === words[0][shared])) shared++;
  return shared === 0 ? name : name.split('-').slice(shared).join('-');
}

/** `1/2 api`, or the short name alone outside a stack. */
export const partTag = (p: PartLine, siblings: PartLine[] = []): string => {
  const name = repoShortName(p, siblings);
  return p.stack == null ? name : `${p.stack.index}/${p.stack.size} ${name}`;
};

/** How many of its parts are merged (in Test or past it). */
export const partsMerged = (i: ItemSummary): number => i.parts.filter(isMerged).length;

export const openJob = (i: ItemSummary, station: string): OpenJob | null =>
  i.jobs.find((j) => j.station === station) ?? null;

/** The item contract: directive, context, verification (PLAN section 6). */
export interface Contract {
  directive: string;
  context: string;
  verification: string;
}

/** A move the caller may ask for now. */
export interface Move {
  to: string;
  /** Stations whose latest artifact must have passed: approving a plan or a spec. */
  requires: string[];
  /** Every requirement is met. */
  ready: boolean;
  /** The caller must say why: closing as won't do, failing a test, going back. */
  reason: boolean;
}

export const isApproval = (m: Move): boolean => m.requires.length > 0;

/** The latest artifact of one station on an item. */
export interface StationRun {
  station: string;
  artifactId: string;
  verdict: string;
  summary: string;
  at: Date;
  /** Staff approved this very artifact. */
  approved: boolean;
}

export interface Actor {
  /** An actor kind (`reporter`, `tester`, `staff`, `agent`, `forge`) or `system`. */
  kind: string;
  name: string | null;
}

export function actorName(a: Actor): string {
  if (a.name) return a.name;
  switch (a.kind) {
    case 'forge':
      return 'GitHub';
    case 'system':
      return 'thrum';
    case 'agent':
      return 'An agent';
    default:
      return humanize(a.kind);
  }
}

/** One timeline entry; data depends on kind (the table in docs/api.md). */
export interface Entry {
  id: number;
  at: Date;
  kind: string;
  actor: Actor;
  data: Json;
}

export const decodeEntry = (j: Json): Entry => {
  const actor = objOrNull(j, 'actor') ?? {};
  return {
    id: int(j, 'id', 'Entry'),
    at: time(j, 'at', 'Entry'),
    kind: str(j, 'kind', 'Entry'),
    actor: { kind: strOrNull(actor, 'kind') ?? 'system', name: strOrNull(actor, 'name') },
    data: objOrNull(j, 'data') ?? {},
  };
};

/** A data field as text, or null. */
export function entryStr(e: Entry, key: string): string | null {
  const v = e.data[key];
  return v == null ? null : String(v);
}

export function entryInt(e: Entry, key: string): number | null {
  const v = e.data[key];
  return typeof v === 'number' ? Math.trunc(v) : null;
}

export const entryStrings = (e: Entry, key: string): string[] => strings(e.data, key);

/** A model and an effort, either half absent. */
export interface ThinkingChoice {
  model: string | null;
  effort: string | null;
}

export function thinkingChoice(j: Json | null): ThinkingChoice | null {
  return j ? { model: strOrNull(j, 'model'), effort: strOrNull(j, 'effort') } : null;
}

export const isEmptyChoice = (c: ThinkingChoice): boolean => c.model == null && c.effort == null;

/** `sonnet · medium`; [none] for an absent half. */
export const describeChoice = (c: ThinkingChoice, none = 'default'): string =>
  `${c.model ?? none} · ${c.effort ?? none}`;

/** What a station's next run on an item gets, and where it came from. */
export interface Thinking {
  station: string;
  model: string | null;
  effort: string | null;
  /** `step`, `artifact`, `sort` or `staff`. */
  chosenBy: string;
  /** An artifact asked above the step: it runs at the step's ceiling. */
  capped: boolean;
  ask: ThinkingChoice | null;
  artifactId: string | null;
  /** Staff's override, not capped. */
  staff: ThinkingChoice | null;
  /** What the board's sort chose from the item's complexity; the step caps it. */
  sort: ThinkingChoice | null;
}

export const hasOverride = (t: Thinking): boolean => t.staff != null && !isEmptyChoice(t.staff);

/** Where the model and effort came from, as the row says it. */
export function thinkingSource(t: Thinking): string {
  switch (t.chosenBy) {
    case 'staff':
      return 'set by staff';
    case 'artifact':
      return 'asked by an earlier station';
    case 'sort':
      return 'chosen by the sort';
    case 'step':
      return 'from the workflow step';
    default:
      return humanize(t.chosenBy);
  }
}

export interface Item extends ItemSummary {
  body: string;
  contract: Contract | null;
  /** What the product's Report button captured. */
  context: Record<string, string>;
  links: Link[];
  moves: Move[];
  /** The latest artifact of each station that ran, in life-cycle order. */
  stations: StationRun[];
  /** What staff approved on the way: station → artifact id. */
  approved: Record<string, string>;
  /** Stations the caller may send back (run again) now. */
  reruns: string[];
  /** The stations of its column, in the order they run there. */
  columnStations: string[];
  /** Staff only: what each station's next run on it gets; empty for others. */
  thinking: Thinking[];
  /** Staff only: what its stations asked, open first; empty for others. */
  decisions: Decision[];
  /** An epic's members, in board order; empty for any other kind. */
  members: EpicMember[];
  timeline: Entry[];
  /** The shipped item it follows up; null when none, or the caller cannot see it. */
  followsUp: FollowUpRef | null;
  /** The follow-ups filed from it that the caller sees, oldest first. */
  followUps: FollowUpRef[];
  /** The caller may report a problem with it: it is in Ship or closed as done. */
  canFollowUp: boolean;
  /** The item it was closed as a duplicate of; null when none. */
  duplicateOf: DuplicateOf | null;
  /** Its duplicates the caller sees, oldest first: who also reported it. */
  duplicates: AlsoReported[];
}

/**
 * The original of an item closed as a duplicate. [key] and [title] are null when
 * the caller cannot see it: another space's item, or an internal one.
 */
export interface DuplicateOf {
  key: string | null;
  title: string | null;
  state: string;
  outcome: string | null;
  releasedVersion: string | null;
}

/** One duplicate of an item: who also reported it. */
export interface AlsoReported {
  key: string;
  title: string;
  /** The duplicate's reporter's name. */
  reporter: string | null;
  /** Its space's name; null for an internal one. */
  space: string | null;
  /** When it was ruled a duplicate. */
  at: Date;
}

/** Where an item's original stands, for the line that names it: "In Build", "Released in v1.5.0". */
export function duplicateStanding(original: DuplicateOf): string {
  if (original.releasedVersion) return `Released in ${original.releasedVersion}`;
  if (original.state === 'close') return original.outcome === 'wont_do' ? "Closed as won't do" : 'Done';
  return `In ${stateLabel(original.state)}`;
}

const decodeDuplicateOf = (j: Json): DuplicateOf => ({
  key: strOrNull(j, 'key'),
  title: strOrNull(j, 'title'),
  state: str(j, 'state', 'DuplicateOf'),
  outcome: strOrNull(j, 'outcome'),
  releasedVersion: strOrNull(j, 'released_version'),
});

const decodeAlsoReported = (j: Json): AlsoReported => ({
  key: str(j, 'key', 'AlsoReported'),
  title: str(j, 'title', 'AlsoReported'),
  reporter: strOrNull(j, 'reporter'),
  space: strOrNull(j, 'space'),
  at: time(j, 'at', 'AlsoReported'),
});

/** An item at the other end of a follow-up. */
export interface FollowUpRef {
  key: string;
  title: string;
  state: string;
  outcome: string | null;
  /** The release that closed it, by tag. */
  releasedVersion: string | null;
}

const decodeFollowUpRef = (j: Json): FollowUpRef => ({
  key: str(j, 'key', 'FollowUp'),
  title: str(j, 'title', 'FollowUp'),
  state: str(j, 'state', 'FollowUp'),
  outcome: strOrNull(j, 'outcome'),
  releasedVersion: strOrNull(j, 'released_version'),
});

/** The title a report of a problem with [origin] starts with. */
export const followUpTitle = (origin: { title: string }): string => `Problem after release: ${origin.title}`;

/** Where [origin] stands, for the line that names it: "released in v1.5.0", "in Ship". */
export function shippedAs(origin: FollowUpRef): string {
  if (origin.releasedVersion) return `released in ${origin.releasedVersion}`;
  if (origin.state === 'close') return outcomeLabel(origin.outcome ?? 'done').toLowerCase();
  return `in ${stateLabel(origin.state)}`;
}

export const decodeItem = (j: Json): Item => {
  const contract = objOrNull(j, 'contract');
  const origin = objOrNull(j, 'follows_up');
  const original = objOrNull(j, 'duplicate_of');
  return {
    ...decodeItemSummary(j),
    body: strOrNull(j, 'body') ?? '',
    contract: contract
      ? {
          directive: strOrNull(contract, 'directive') ?? '',
          context: strOrNull(contract, 'context') ?? '',
          verification: strOrNull(contract, 'verification') ?? '',
        }
      : null,
    context: stringMap(j, 'context'),
    links: list(j, 'links', decodeLink),
    moves: list(j, 'moves', (m) => ({
      to: str(m, 'to', 'Move'),
      requires: strings(m, 'requires'),
      ready: bool(m, 'ready', true),
      reason: bool(m, 'reason'),
    })),
    stations: list(j, 'stations', (s) => ({
      station: str(s, 'station', 'StationRun'),
      artifactId: str(s, 'artifact_id', 'StationRun'),
      verdict: str(s, 'verdict', 'StationRun'),
      summary: strOrNull(s, 'summary') ?? '',
      at: time(s, 'at', 'StationRun'),
      approved: bool(s, 'approved'),
    })),
    approved: stringMap(j, 'approved'),
    reruns: strings(j, 'reruns'),
    columnStations: strings(j, 'column_stations'),
    thinking: list(j, 'thinking', (t) => ({
      station: str(t, 'station', 'Thinking'),
      model: strOrNull(t, 'model'),
      effort: strOrNull(t, 'effort'),
      chosenBy: strOrNull(t, 'chosen_by') ?? 'step',
      capped: bool(t, 'capped'),
      ask: thinkingChoice(objOrNull(t, 'ask')),
      artifactId: strOrNull(t, 'artifact_id'),
      staff: thinkingChoice(objOrNull(t, 'staff')),
      sort: thinkingChoice(objOrNull(t, 'sort')),
    })),
    decisions: list(j, 'decisions', decodeDecision),
    members: list(j, 'members', decodeEpicMember),
    timeline: list(j, 'timeline', decodeEntry),
    followsUp: origin ? decodeFollowUpRef(origin) : null,
    followUps: list(j, 'follow_ups', decodeFollowUpRef),
    canFollowUp: bool(j, 'can_follow_up'),
    duplicateOf: original ? decodeDuplicateOf(original) : null,
    duplicates: list(j, 'duplicates', decodeAlsoReported),
  };
};

export const stationRun = (i: Item, station: string): StationRun | null =>
  i.stations.find((s) => s.station === station) ?? null;

/**
 * The station a person's Claude Code session would claim now: the one queued, else
 * the one held, else the column's first that has not passed. None while a runner or a session
 * works on it (the claim is 409), while the chat waits for the reporter, and for an item split
 * into parts past Spec: its parts are built, checked and reviewed, never the item.
 */
export function claimableStation(i: Item): string | null {
  if (i.jobs.some(isRunning) || i.waiting?.kind === 'reporter') return null;
  if (i.parts.length > 0 && i.state !== 'plan' && i.state !== 'spec') return null;
  const queued = i.jobs.find((j) => i.columnStations.includes(j.station));
  if (queued) return queued.station;
  if (i.waiting?.kind === 'held' && i.waiting.station) return i.waiting.station;
  return i.columnStations.find((s) => stationRun(i, s)?.verdict !== 'pass') ?? null;
}

/** The thrum plugin's command that answers the claimable station from a person's session. */
export function sessionCommand(i: Item): string | null {
  const station = claimableStation(i);
  if (station == null) return null;
  return station === 'build' ? `/thrum:build ${i.key}` : `/thrum:station ${i.key} ${station}`;
}
