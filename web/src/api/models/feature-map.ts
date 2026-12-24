import { type Json, bool, intOrNull, list, obj, objOrNull, str, strings, strOrNull, time, timeOrNull } from './decode';
import { idOf } from './chat';
import { n0 } from './insights';
import { humanize } from './lifecycle';

// ---- Feature map --------------------------------------

/** The fields of an entry staff may change (docs/api.md `EntryEdit`), in the order a page shows them. */
export const mapFields = [
  'title',
  'kind',
  'area',
  'parent',
  'step',
  'url',
  'menu',
  'summary',
  'notes',
  'fields',
  'actions',
  'shortcuts',
  'api',
] as const;
export type MapField = (typeof mapFields)[number];

const mapFieldLabels: Record<MapField, string> = {
  title: 'Title',
  kind: 'Kind',
  area: 'Area',
  parent: 'Inside',
  step: 'Step from there',
  url: 'Address',
  menu: 'Menu',
  summary: 'What it shows',
  notes: 'Notes',
  fields: 'Fields',
  actions: 'Actions',
  shortcuts: 'Shortcuts',
  api: 'API calls',
};

/** A field's name as a page says it: `url` → `Address`. */
export const mapFieldLabel = (field: string): string => mapFieldLabels[field as MapField] ?? humanize(field);

/** What a screen is: a page of its own, or something inside another screen. */
export const screenKinds = ['page', 'record', 'tab', 'dialog', 'form'] as const;
export type ScreenKind = (typeof screenKinds)[number];

const screenKindLabels: Record<ScreenKind, string> = {
  page: 'Page',
  record: 'Record',
  tab: 'Tab',
  dialog: 'Dialog',
  form: 'Form',
};
export const screenKindLabel = (kind: string): string => screenKindLabels[kind as ScreenKind] ?? humanize(kind);

/** The control an action is. */
export const actionKinds = ['menu', 'button', 'tab', 'tile', 'row', 'link', 'shortcut'] as const;
export type ActionKind = (typeof actionKinds)[number];

/** The methods an entry's API call may name. */
export const httpMethods = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE'] as const;

/** A key combination and what it does on the screen. */
export interface MapShortcut {
  keys: string;
  does: string;
}

/** An API call the screen was seen to make. */
export interface MapApiCall {
  method: string;
  path: string;
}

/** docs/api.md `MapProposal`: what a run saw of a field staff changed, kept beside staff's value. */
export interface MapProposal {
  field: string;
  /** The field's type: a string, or a list of labels, of actions, of shortcuts, of API calls or of steps. */
  value: unknown;
  /** The item whose verify saw it, or the survey. */
  item: string | null;
  survey: string | null;
  at: Date;
}

/** The last run that reached an entry or saw an action: a verify of an item, or a survey. */
export interface MapSeen {
  at: Date;
  item: string | null;
  survey: string | null;
}

/** An entry's picture; `…/screenshot` serves it. */
export interface MapScreenshot {
  name: string;
  mediaType: string;
  bytes: number;
}

/** docs/api.md `ActionEdit`: an action as staff write it. */
export interface ActionEdit {
  label: string;
  kind: string;
  /** The entry it leads to, by its slug; null: it stays on its entry, or nobody took it yet. */
  to: string | null;
  /** The state it leaves that entry in, named. */
  state: string | null;
  changes_data: boolean;
  /** What a person must know before it works. */
  condition: string | null;
}

/** docs/api.md `MapAction`: a control of a screen, where it leads and whether a run saw it. */
export interface MapAction {
  label: string;
  kind: string;
  to: string | null;
  state: string | null;
  /** It saves, submits, deletes, approves or sends. */
  changesData: boolean;
  condition: string | null;
  /** `seen` or `stale`. */
  status: string;
  statusReason: string | null;
  seen: MapSeen | null;
}

/** docs/api.md `MapEntry`: one screen of a project's app. */
export interface MapEntry {
  slug: string;
  title: string;
  /** `page`, `record`, `tab`, `dialog` or `form`. */
  kind: string;
  area: string | null;
  /** The entry it lives in, by its slug. */
  parent: string | null;
  /** How it is reached from its parent. */
  step: string | null;
  /** A path from the app's base address: `/accounting/invoices`. */
  url: string | null;
  /** The labels clicked in order. */
  menu: string[];
  /** What it shows. */
  summary: string | null;
  notes: string | null;
  fields: string[];
  actions: MapAction[];
  shortcuts: MapShortcut[];
  api: MapApiCall[];
  /** `seen` or `stale`. */
  status: string;
  /** Why it is stale. */
  statusReason: string | null;
  screenshot: MapScreenshot | null;
  seen: MapSeen | null;
  /** The fields staff changed; a run does not overwrite them. */
  staffFields: string[];
  proposals: MapProposal[];
  editedBy: string | null;
  editedAt: Date | null;
  createdAt: Date;
  updatedAt: Date;
  /** The map's version at its last change. */
  version: number;
}

const decodeShortcut = (j: Json): MapShortcut => ({
  keys: str(j, 'keys', 'Shortcut'),
  does: str(j, 'does', 'Shortcut'),
});

const decodeApiCall = (j: Json): MapApiCall => ({
  method: str(j, 'method', 'ApiCall'),
  path: str(j, 'path', 'ApiCall'),
});

const decodeMapProposal = (j: Json): MapProposal => ({
  field: str(j, 'field', 'MapProposal'),
  value: j['value'] ?? null,
  item: strOrNull(j, 'item'),
  survey: strOrNull(j, 'survey'),
  at: time(j, 'at', 'MapProposal'),
});

const decodeMapSeen = (j: Json | null): MapSeen | null =>
  j ? { at: time(j, 'at', 'MapSeen'), item: strOrNull(j, 'item'), survey: strOrNull(j, 'survey') } : null;

const decodeMapAction = (j: Json): MapAction => ({
  label: str(j, 'label', 'MapAction'),
  kind: strOrNull(j, 'kind') ?? 'button',
  to: strOrNull(j, 'to'),
  state: strOrNull(j, 'state'),
  changesData: bool(j, 'changes_data'),
  condition: strOrNull(j, 'condition'),
  status: strOrNull(j, 'status') ?? 'seen',
  statusReason: strOrNull(j, 'status_reason'),
  seen: decodeMapSeen(objOrNull(j, 'seen')),
});

export const decodeMapEntry = (j: Json): MapEntry => {
  const shot = objOrNull(j, 'screenshot');
  return {
    slug: str(j, 'slug', 'MapEntry'),
    title: str(j, 'title', 'MapEntry'),
    kind: strOrNull(j, 'kind') ?? 'page',
    area: strOrNull(j, 'area'),
    parent: strOrNull(j, 'parent'),
    step: strOrNull(j, 'step'),
    url: strOrNull(j, 'url'),
    menu: strings(j, 'menu'),
    summary: strOrNull(j, 'summary'),
    notes: strOrNull(j, 'notes'),
    fields: strings(j, 'fields'),
    actions: list(j, 'actions', decodeMapAction),
    shortcuts: list(j, 'shortcuts', decodeShortcut),
    api: list(j, 'api', decodeApiCall),
    status: str(j, 'status', 'MapEntry'),
    statusReason: strOrNull(j, 'status_reason'),
    screenshot: shot
      ? {
          name: str(shot, 'name', 'MapScreenshot'),
          mediaType: strOrNull(shot, 'media_type') ?? 'application/octet-stream',
          bytes: intOrNull(shot, 'bytes') ?? 0,
        }
      : null,
    seen: decodeMapSeen(objOrNull(j, 'seen')),
    staffFields: strings(j, 'staff_fields'),
    proposals: list(j, 'proposals', decodeMapProposal),
    editedBy: strOrNull(j, 'edited_by'),
    editedAt: timeOrNull(j, 'edited_at'),
    createdAt: time(j, 'created_at', 'MapEntry'),
    updatedAt: time(j, 'updated_at', 'MapEntry'),
    version: intOrNull(j, 'version') ?? 0,
  };
};

/** docs/api.md `MapFlowStep`: one step of a flow, read against the map. */
export interface MapFlowStep {
  /** The screen the step happens on, by its slug. */
  entry: string;
  /** That screen's title; null when it is no longer in the map. */
  entryTitle: string | null;
  /** The action of that screen it takes, by its label. */
  action: string | null;
  /** What is done when no action is taken, or what to mind. */
  note: string | null;
  /** The action's kind, where it leads and whether it changes data, from the map. */
  kind: string | null;
  to: string | null;
  state: string | null;
  changesData: boolean;
  /** Why the step no longer holds. */
  stale: string | null;
}

/** docs/api.md `MapFlow`: a named path through the map's actions. */
export interface MapFlow {
  slug: string;
  title: string;
  summary: string | null;
  steps: MapFlowStep[];
  /** `seen`, or `stale` when a step no longer holds. */
  status: string;
  /** The verify that last walked it, and the item it walked it for. */
  walked: { at: Date; item: string | null } | null;
  staffFields: string[];
  proposals: MapProposal[];
  editedBy: string | null;
  editedAt: Date | null;
  createdAt: Date;
  updatedAt: Date;
  version: number;
}

const decodeMapFlowStep = (j: Json): MapFlowStep => ({
  entry: str(j, 'entry', 'MapFlowStep'),
  entryTitle: strOrNull(j, 'entry_title'),
  action: strOrNull(j, 'action'),
  note: strOrNull(j, 'note'),
  kind: strOrNull(j, 'kind'),
  to: strOrNull(j, 'to'),
  state: strOrNull(j, 'state'),
  changesData: bool(j, 'changes_data'),
  stale: strOrNull(j, 'stale'),
});

export const decodeMapFlow = (j: Json): MapFlow => {
  const walked = objOrNull(j, 'walked');
  return {
    slug: str(j, 'slug', 'MapFlow'),
    title: str(j, 'title', 'MapFlow'),
    summary: strOrNull(j, 'summary'),
    steps: list(j, 'steps', decodeMapFlowStep),
    status: strOrNull(j, 'status') ?? 'seen',
    walked: walked ? { at: time(walked, 'at', 'MapFlow'), item: strOrNull(walked, 'item') } : null,
    staffFields: strings(j, 'staff_fields'),
    proposals: list(j, 'proposals', decodeMapProposal),
    editedBy: strOrNull(j, 'edited_by'),
    editedAt: timeOrNull(j, 'edited_at'),
    createdAt: time(j, 'created_at', 'MapFlow'),
    updatedAt: time(j, 'updated_at', 'MapFlow'),
    version: intOrNull(j, 'version') ?? 0,
  };
};

/** docs/api.md `BacklogItem`: something a survey saw a way to and did not open. */
export interface BacklogItem {
  label: string;
  /** Where it was seen: a menu, or a screen and its control. */
  where: string | null;
  /** Why it was not opened. */
  reason: string | null;
}

const decodeBacklogItem = (j: Json): BacklogItem => ({
  label: str(j, 'label', 'BacklogItem'),
  where: strOrNull(j, 'where'),
  reason: strOrNull(j, 'reason'),
});

/**
 * docs/api.md `SurveySettings`, as staff write it and the board answers it (with its defaults).
 * A form sends it back whole, the fields it does not show included.
 */
export interface SurveySettings {
  /** Five cron fields; none: by hand only. */
  schedule?: string | null;
  timezone?: string;
  model?: string;
  effort?: string;
  max_usd_micros?: number;
  max_turns?: number;
  timeout_seconds?: number;
  queue_seconds?: number;
  /** The labels a survey's runner needs; null (never set): the verify step's, kept so by a save; []: any runner. */
  runner_labels?: string[] | null;
  [field: string]: unknown;
}

/** docs/api.md `SurveyRun`: one walk of the project's app; `report` only from `/feature-surveys/{id}`. */
export interface SurveyRun {
  id: string;
  project: string;
  /** `queued`, `running`, `done`, `failed`, `expired` or `skipped`. */
  status: string;
  /** `schedule` or `manual`. */
  trigger: string;
  startedBy: string | null;
  summary: string | null;
  report: string | null;
  cause: string | null;
  /** The screens it reached, added, found stale, and the proposals it left. */
  seen: number;
  added: number;
  stale: number;
  proposed: number;
  /** What it saw a way to and did not open: the backlog it left. */
  notOpened: number;
  costUsdMicros: number;
  createdAt: Date;
  startedAt: Date | null;
  finishedAt: Date | null;
}

export const decodeSurveyRun = (j: Json): SurveyRun => ({
  id: idOf(j, 'id', 'SurveyRun'),
  project: str(j, 'project', 'SurveyRun'),
  status: str(j, 'status', 'SurveyRun'),
  trigger: str(j, 'trigger', 'SurveyRun'),
  startedBy: strOrNull(j, 'started_by'),
  summary: strOrNull(j, 'summary'),
  report: strOrNull(j, 'report'),
  cause: strOrNull(j, 'cause'),
  seen: n0(j, 'seen'),
  added: n0(j, 'added'),
  stale: n0(j, 'stale'),
  proposed: n0(j, 'proposed'),
  notOpened: n0(j, 'not_opened'),
  costUsdMicros: n0(j, 'cost_usd_micros'),
  createdAt: time(j, 'created_at', 'SurveyRun'),
  startedAt: timeOrNull(j, 'started_at'),
  finishedAt: timeOrNull(j, 'finished_at'),
});

/** docs/api.md `Survey`: a project's survey settings and how it stands. */
export interface Survey {
  settings: SurveySettings;
  /** The schedule in words; '' when it runs by hand only. */
  scheduleText: string;
  nextAt: Date | null;
  last: SurveyRun | null;
  /** A connection is granted to verify: the browser a survey walks the app with. */
  browser: boolean;
}

export const decodeSurvey = (j: Json): Survey => {
  const last = objOrNull(j, 'last');
  return {
    settings: (objOrNull(j, 'settings') ?? {}) as SurveySettings,
    scheduleText: strOrNull(j, 'schedule_text') ?? '',
    nextAt: timeOrNull(j, 'next_at'),
    last: last ? decodeSurveyRun(last) : null,
    browser: bool(j, 'browser'),
  };
};

/** docs/api.md `FeatureMap`: what the board knows of a project's app. */
export interface FeatureMap {
  project: string;
  projectName: string;
  /** 0 before the first change; each change adds one. */
  version: number;
  /** By area, then title, then slug; an entry's `parent` makes the tree. */
  entries: MapEntry[];
  /** By title. */
  flows: MapFlow[];
  /** What the last survey that reported saw a way to and did not open. */
  backlog: BacklogItem[];
  backlogAt: Date | null;
  counts: { seen: number; stale: number; proposals: number; flows: number; staleFlows: number; backlog: number };
  survey: Survey;
}

export const decodeFeatureMap = (j: Json): FeatureMap => {
  const counts = objOrNull(j, 'counts') ?? {};
  const flows = list(j, 'flows', decodeMapFlow);
  const backlog = list(j, 'backlog', decodeBacklogItem);
  return {
    project: str(j, 'project', 'FeatureMap'),
    projectName: strOrNull(j, 'project_name') ?? str(j, 'project', 'FeatureMap'),
    version: intOrNull(j, 'version') ?? 0,
    entries: list(j, 'entries', decodeMapEntry),
    flows,
    backlog,
    backlogAt: timeOrNull(j, 'backlog_at'),
    counts: {
      seen: n0(counts, 'seen'),
      stale: n0(counts, 'stale'),
      proposals: n0(counts, 'proposals'),
      flows: intOrNull(counts, 'flows') ?? flows.length,
      staleFlows: intOrNull(counts, 'stale_flows') ?? flows.filter((f) => f.status === 'stale').length,
      backlog: intOrNull(counts, 'backlog') ?? backlog.length,
    },
    survey: decodeSurvey(obj(j, 'survey', 'FeatureMap')),
  };
};

/** What a change of the map did. */
export const mapChangeKinds = [
  'created',
  'updated',
  'seen',
  'stale',
  'proposed',
  'edited',
  'accepted',
  'dismissed',
  'marked',
  'deleted',
] as const;

/** docs/api.md `MapChange`: one line of an entry's or a flow's history. */
export interface MapChange {
  id: string;
  version: number;
  /** The entry it changed; null for a flow's. */
  entry: string | null;
  /** The flow it changed; null for an entry's. */
  flow: string | null;
  kind: string;
  /** What it set, by field; a deleted one's last content; `{ action, reason? }` for one action seen or stale. */
  fields: Json;
  /** The staff member, or the item whose verify made it, or the survey. */
  by: string | null;
  item: string | null;
  survey: string | null;
  at: Date;
}

export const decodeMapChange = (j: Json): MapChange => ({
  id: idOf(j, 'id', 'MapChange'),
  version: intOrNull(j, 'version') ?? 0,
  entry: strOrNull(j, 'entry'),
  flow: strOrNull(j, 'flow'),
  kind: str(j, 'kind', 'MapChange'),
  fields: objOrNull(j, 'fields') ?? {},
  by: strOrNull(j, 'by'),
  item: strOrNull(j, 'item'),
  survey: strOrNull(j, 'survey'),
  at: time(j, 'at', 'MapChange'),
});

/** docs/api.md `EntryEdit`: a field left out stays; "" or [] clears it (never the title). */
export interface EntryEdit {
  title?: string;
  kind?: string;
  area?: string;
  parent?: string;
  step?: string;
  url?: string;
  menu?: string[];
  summary?: string;
  notes?: string;
  fields?: string[];
  /** The whole list: an action left out is removed. */
  actions?: ActionEdit[];
  shortcuts?: MapShortcut[];
  api?: MapApiCall[];
}

/** Every field of an entry as staff edit it; '' for a text that has none. */
export type EntryValues = Required<EntryEdit>;

export const emptyEntryValues: EntryValues = {
  title: '',
  kind: 'page',
  area: '',
  parent: '',
  step: '',
  url: '',
  menu: [],
  summary: '',
  notes: '',
  fields: [],
  actions: [],
  shortcuts: [],
  api: [],
};

/** An action as staff edit it: what it says, without what a run saw of it. */
export const actionEdit = (a: MapAction): ActionEdit => ({
  label: a.label,
  kind: a.kind,
  to: a.to,
  state: a.state,
  changes_data: a.changesData,
  condition: a.condition,
});

export const entryValues = (e: MapEntry): EntryValues => ({
  title: e.title,
  kind: e.kind,
  area: e.area ?? '',
  parent: e.parent ?? '',
  step: e.step ?? '',
  url: e.url ?? '',
  menu: e.menu,
  summary: e.summary ?? '',
  notes: e.notes ?? '',
  fields: e.fields,
  actions: e.actions.map(actionEdit),
  shortcuts: e.shortcuts,
  api: e.api,
});

/**
 * The edit to send for [values]: only the fields that differ from [entry]'s, since each one
 * sent that changes becomes staff's. A new entry (none) sends every field that has a value, so
 * the ones staff left empty stay the runs' to fill.
 */
export function entryEdit(entry: MapEntry | null, values: EntryValues): EntryEdit {
  const before = entry ? entryValues(entry) : emptyEntryValues;
  const edit: Record<string, unknown> = {};
  for (const field of mapFields) {
    if (JSON.stringify(before[field]) !== JSON.stringify(values[field])) edit[field] = values[field];
  }
  return edit as EntryEdit;
}

/** An entry's or a flow's slug the board accepts: `[a-z0-9][a-z0-9-]{0,63}`. */
export const isEntrySlug = (slug: string): boolean => /^[a-z0-9][a-z0-9-]{0,63}$/.test(slug);

/** docs/api.md `FlowEdit`: a field left out stays; "" clears the summary; `steps` is the whole list. */
export interface FlowEdit {
  title?: string;
  summary?: string;
  steps?: { entry: string; action?: string; note?: string }[];
}

/** A flow's step as staff edit it. */
export type FlowStepEdit = NonNullable<FlowEdit['steps']>[number];

export const flowStepEdit = (s: { entry: string; action: string | null; note: string | null }): FlowStepEdit => ({
  entry: s.entry,
  ...(s.action ? { action: s.action } : {}),
  ...(s.note ? { note: s.note } : {}),
});

// How staff write an action and a step on one line: the same text in both apps and in thrumctl.

/**
 * An action on one line: `Label [kind] ! → slug: state | condition`. The kind (left out: a
 * button), `!` (it changes data), where it leads (`→ slug`, `→ slug: state`, or `→ : state` when
 * it stays on its screen) and the condition are each optional; `->` reads as `→`.
 */
export function actionLine(a: ActionEdit): string {
  let line = a.label;
  if (a.kind && a.kind !== 'button') line += ` [${a.kind}]`;
  if (a.changes_data) line += ' !';
  if (a.to || a.state) line += ` → ${a.to ?? ''}${a.state ? `: ${a.state}` : ''}`;
  if (a.condition) line += ` | ${a.condition}`;
  return line;
}

/** [actionLine] read back; null for a line that names no action. */
export function readActionLine(text: string): ActionEdit | null {
  let rest = text.trim();
  let condition: string | null = null;
  const bar = rest.indexOf(' | ');
  if (bar >= 0) {
    condition = rest.slice(bar + 3).trim() || null;
    rest = rest.slice(0, bar).trim();
  }
  let to: string | null = null;
  let state: string | null = null;
  const arrow = /\s(?:→|->)(?:\s|$)/.exec(` ${rest}`);
  if (arrow) {
    const leads = rest.slice(arrow.index + arrow[0].length - 1).trim();
    rest = rest.slice(0, Math.max(0, arrow.index - 1)).trim();
    const colon = leads.indexOf(':');
    if (colon >= 0) {
      to = leads.slice(0, colon).trim() || null;
      state = leads.slice(colon + 1).trim() || null;
    } else {
      to = leads || null;
    }
  }
  let changes = false;
  if (rest.endsWith(' !')) {
    changes = true;
    rest = rest.slice(0, -2).trim();
  }
  let kind = 'button';
  const tagged = /\s\[([a-z]+)\]$/.exec(rest);
  if (tagged && (actionKinds as readonly string[]).includes(tagged[1]!)) {
    kind = tagged[1]!;
    rest = rest.slice(0, tagged.index).trim();
  }
  if (!rest) return null;
  return { label: rest, kind, to, state, changes_data: changes, condition };
}

/** A flow's step on one line: `entry: Action label | note`; a step that takes no action is `entry: | note`. */
export function stepLine(s: FlowStepEdit): string {
  return `${s.entry}: ${s.action ?? ''}${s.note ? `${s.action ? ' ' : ''}| ${s.note}` : ''}`.trimEnd();
}

/** [stepLine] read back; null for a line that names no screen, or neither an action nor a note. */
export function readStepLine(text: string): FlowStepEdit | null {
  const line = text.trim();
  const colon = line.indexOf(':');
  if (colon <= 0) return null;
  const entry = line.slice(0, colon).trim();
  let rest = line.slice(colon + 1).trim();
  let note = '';
  const bar = rest.startsWith('|') ? 0 : rest.indexOf(' | ');
  if (bar >= 0) {
    note = rest.slice(bar === 0 ? 1 : bar + 3).trim();
    rest = rest.slice(0, bar).trim();
  }
  if (!entry || (!rest && !note)) return null;
  return { entry, ...(rest ? { action: rest } : {}), ...(note ? { note } : {}) };
}
