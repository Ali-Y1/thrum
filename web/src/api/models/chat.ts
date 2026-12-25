import { type Json, bool, int, intOrNull, list, missing, obj, objOrNull, str, strings, strOrNull, time, timeOrNull } from './decode';
import { humanize, stateLabel } from './lifecycle';

// ---- Board chat ------------------------------------------------------

/** What a chat may propose, in the order the chat file lists them. */
export const chatActionKinds = ['file_item', 'say', 'move', 'priority', 'labels', 'follow_up'] as const;

/**
 * The org's chat file as the board stores it (docs/api.md "The chat file"). The app edits it
 * as raw JSON, so fields it does not name here survive a save; prices are decimal strings.
 */
export type ChatFile = Json & {
  roles?: string[];
  instructions?: string;
  models?: Record<string, { input_per_mtok: string; output_per_mtok: string }>;
  max_price_per_mtok?: { input: string; output: string };
  default?: { model: string; effort: string };
  jev?: { model?: string; timeout_seconds?: number; instructions?: string };
  tiers?: { complexity: string; criteria?: string; model: string; effort: string }[];
  actions?: Partial<Record<'staff' | 'reporter' | 'tester', string[]>>;
  limits?: {
    max_usd_micros_per_turn?: number;
    max_steps_per_turn?: number;
    daily_usd_micros_per_user?: number;
    timezone?: string;
  };
  history_messages?: number;
  idle_seconds?: number;
  queue_seconds?: number;
  proposal_seconds?: number;
  runner_labels?: string[];
  tools?: string[];
};

/** `GET /orgs/{key}/chat`: the saved chat file, staff only. */
export interface ChatSettings {
  version: number;
  file: ChatFile;
  createdAt: Date | null;
  createdBy: string | null;
  /** The board holds Jev's THRUM_OPENROUTER_KEY; without it every turn runs on the file's default. */
  key: boolean;
}

export const decodeChatSettings = (j: Json): ChatSettings => ({
  version: int(j, 'version', 'ChatSettings'),
  file: obj(j, 'file', 'ChatSettings') as ChatFile,
  createdAt: timeOrNull(j, 'created_at'),
  createdBy: strOrNull(j, 'created_by'),
  key: bool(j, 'key'),
});

/** One write a chat proposes; nothing happens until its owner confirms it. */
export type ChatAction =
  | { kind: 'file_item'; project: string; itemKind: string; title: string; body: string }
  | { kind: 'say'; item: string; body: string }
  | { kind: 'move'; item: string; to: string }
  | { kind: 'priority'; item: string; priority: string }
  | { kind: 'labels'; item: string; add: string[]; remove: string[] }
  | { kind: 'follow_up'; item: string; title: string; body: string }
  /** A kind this app does not know yet; shown by its name. */
  | { kind: 'unknown'; name: string };

export function decodeChatAction(j: Json): ChatAction {
  const kind = strOrNull(j, 'kind') ?? '';
  const s = (key: string) => strOrNull(j, key) ?? '';
  switch (kind) {
    case 'file_item':
      return { kind, project: s('project'), itemKind: s('item_kind'), title: s('title'), body: s('body') };
    case 'say':
      return { kind, item: s('item'), body: s('body') };
    case 'move':
      return { kind, item: s('item'), to: s('to') };
    case 'priority':
      return { kind, item: s('item'), priority: s('priority') };
    case 'labels':
      return { kind, item: s('item'), add: strings(j, 'add'), remove: strings(j, 'remove') };
    case 'follow_up':
      return { kind, item: s('item'), title: s('title'), body: s('body') };
    default:
      return { kind: 'unknown', name: kind };
  }
}

const joinWords = (words: string[]) => words.join(', ');

/**
 * What [action] does, in words: "File a bug in project Main: Refund total wrong",
 * "Move AC-12 to Test". [projectName] turns a project's slug into its name, when known.
 */
export function describeChatAction(action: ChatAction, projectName: (slug: string) => string = (s) => s): string {
  switch (action.kind) {
    case 'file_item':
      return `File a ${action.itemKind || 'item'} in project ${projectName(action.project)}: ${action.title}`;
    case 'say':
      return `Write in ${action.item}'s conversation`;
    case 'move':
      return `Move ${action.item} to ${stateLabel(action.to)}`;
    case 'priority':
      return `Set ${action.item}'s priority to ${humanize(action.priority)}`;
    case 'labels': {
      const parts = [
        action.add.length > 0 ? `add ${joinWords(action.add)}` : null,
        action.remove.length > 0 ? `remove ${joinWords(action.remove)}` : null,
      ].filter((p): p is string => p != null);
      return `Change ${action.item}'s labels: ${parts.length > 0 ? parts.join('; ') : 'no change'}`;
    }
    case 'follow_up':
      return `File a follow-up of ${action.item}: ${action.title}`;
    case 'unknown':
      return `An action this app does not know (${action.name || 'no kind'})`;
  }
}

/** The text an action carries (a new item's body, a message), shown under its description. */
export function chatActionBody(action: ChatAction): string | null {
  switch (action.kind) {
    case 'file_item':
    case 'say':
    case 'follow_up':
      return action.body.trim() ? action.body : null;
    default:
      return null;
  }
}

export type ChatProposalStatus = 'proposed' | 'confirmed' | 'rejected' | 'failed' | 'expired';

export interface ChatProposal {
  id: string;
  action: ChatAction;
  /** `proposed`, `confirmed`, `rejected`, `failed` or `expired`. */
  status: string;
  /** The new or changed item's key, or the refusal's message. */
  result: string | null;
  /** The key of the item the confirmed action filed or changed. */
  item: string | null;
  /** The title of the item the action is on, as it was when proposed. */
  itemTitle: string | null;
  /** For move, priority and labels: the item's value when it was proposed. */
  before: ChatProposalBefore | null;
  decidedAt: Date | null;
  expiresAt: Date | null;
}

/** A move's, priority's or labels' value before the proposal: `{ state }`, `{ priority }`, `{ labels }`. */
export interface ChatProposalBefore {
  state: string | null;
  priority: string | null;
  labels: string[] | null;
}

const decodeBefore = (j: Json | null): ChatProposalBefore | null =>
  j == null
    ? null
    : {
        state: strOrNull(j, 'state'),
        priority: strOrNull(j, 'priority'),
        labels: Array.isArray(j['labels']) ? strings(j, 'labels') : null,
      };

/** Ids are opaque: a number on the wire is read as its digits. */
export const idOf = (j: Json, key: string, type: string): string => {
  const v = j[key];
  if (typeof v === 'string' && v) return v;
  if (typeof v === 'number') return String(v);
  return missing(key, type);
};

export const decodeChatProposal = (j: Json): ChatProposal => ({
  id: idOf(j, 'id', 'ChatProposal'),
  action: decodeChatAction(objOrNull(j, 'action') ?? {}),
  status: strOrNull(j, 'status') ?? 'proposed',
  result: strOrNull(j, 'result'),
  item: strOrNull(j, 'item'),
  itemTitle: strOrNull(j, 'item_title'),
  before: decodeBefore(objOrNull(j, 'before')),
  decidedAt: timeOrNull(j, 'decided_at'),
  expiresAt: timeOrNull(j, 'expires_at'),
});

/**
 * What a move, priority or labels proposal changes, as a card shows it: `from → to`
 * ("Build → Test", "Normal → High"; `from` is null when the board did not say), or for labels
 * the ones added and removed. Null for the kinds that carry text instead.
 */
export type ChatChange =
  | { kind: 'value'; from: string | null; to: string }
  | { kind: 'labels'; add: string[]; remove: string[] };

export function chatProposalChange(p: ChatProposal): ChatChange | null {
  const a = p.action;
  switch (a.kind) {
    case 'move':
      return { kind: 'value', from: p.before?.state ? stateLabel(p.before.state) : null, to: stateLabel(a.to) };
    case 'priority':
      return { kind: 'value', from: p.before?.priority ? humanize(p.before.priority) : null, to: humanize(a.priority) };
    case 'labels':
      return { kind: 'labels', add: a.add, remove: a.remove };
    default:
      return null;
  }
}

/** A change in one line: `Build → Test`, `→ Test`, `+money +refunds −triage`. */
export function chatChangeText(c: ChatChange): string {
  if (c.kind === 'value') return c.from ? `${c.from} → ${c.to}` : `→ ${c.to}`;
  const parts = [...c.add.map((l) => `+${l}`), ...c.remove.map((l) => `−${l}`)];
  return parts.length > 0 ? parts.join(' ') : 'no change';
}

/** The item a proposal is on (not a new item's), when it names one. */
export function chatActionItem(action: ChatAction): string | null {
  switch (action.kind) {
    case 'say':
    case 'move':
    case 'priority':
    case 'labels':
    case 'follow_up':
      return action.item || null;
    default:
      return null;
  }
}

/** A proposal still waiting for its owner: proposed, and not past its expiry. */
export const isOpenProposal = (p: ChatProposal, now: Date = new Date()): boolean =>
  p.status === 'proposed' && (p.expiresAt == null || p.expiresAt.getTime() > now.getTime());

export interface ChatMessage {
  id: string;
  /** `person`, `assistant` or `board` (the board's own notes: a refusal, a confirmed proposal's result). */
  author: string;
  body: string;
  createdAt: Date;
  model: string | null;
  effort: string | null;
  costUsdMicros: number | null;
  proposals: ChatProposal[];
}

export const decodeChatMessage = (j: Json): ChatMessage => ({
  id: idOf(j, 'id', 'ChatMessage'),
  author: str(j, 'author', 'ChatMessage'),
  body: strOrNull(j, 'body') ?? '',
  createdAt: time(j, 'created_at', 'ChatMessage'),
  model: strOrNull(j, 'model'),
  effort: strOrNull(j, 'effort'),
  costUsdMicros: intOrNull(j, 'cost_usd_micros'),
  proposals: list(j, 'proposals', decodeChatProposal),
});

export interface Chat {
  id: string;
  org: string;
  /** Null until the assistant names it on its first answer, or its owner renames it. */
  title: string | null;
  createdAt: Date;
  updatedAt: Date;
  lastMessage: ChatMessage | null;
  /** How many messages its owner sent in it. */
  personMessages: number;
  /** What its turns cost, their Jev calls included. */
  spentUsdMicros: number;
}

export const decodeChat = (j: Json): Chat => {
  const last = objOrNull(j, 'last_message');
  return {
    id: idOf(j, 'id', 'Chat'),
    org: strOrNull(j, 'org') ?? '',
    title: strOrNull(j, 'title'),
    createdAt: time(j, 'created_at', 'Chat'),
    updatedAt: timeOrNull(j, 'updated_at') ?? time(j, 'created_at', 'Chat'),
    lastMessage: last == null ? null : decodeChatMessage(last),
    personMessages: intOrNull(j, 'person_messages') ?? 0,
    spentUsdMicros: intOrNull(j, 'spent_usd_micros') ?? 0,
  };
};

/** The chat's title, or "New chat" until it has one; never its first question cut off. */
export const chatTitle = (c: Chat): string => c.title?.trim() || 'New chat';

/** A person's chat spend today, against the file's daily cap (0: none). */
export interface ChatToday {
  spentUsdMicros: number;
  capUsdMicros: number;
  resetsAt: Date | null;
}

/** What one chat of the caller's may hold; 0 is no limit. */
export interface ChatLimits {
  maxMessagesPerChat: number;
  maxUsdMicrosPerChat: number;
}

/** `GET /orgs/{key}/chats`: the caller's own chats, newest first. */
export interface ChatList {
  chats: Chat[];
  /** The caller may write now; false when a cap stops them. */
  allowed: boolean;
  today: ChatToday;
  limits: ChatLimits;
}

/** True once [chat] holds its limit of messages or spent its cost limit: it takes no more. */
export const isChatFull = (chat: Chat, limits: ChatLimits): boolean =>
  (limits.maxMessagesPerChat > 0 && chat.personMessages >= limits.maxMessagesPerChat) ||
  (limits.maxUsdMicrosPerChat > 0 && chat.spentUsdMicros >= limits.maxUsdMicrosPerChat);

/** A member's chat limits as staff read them: null is the org's default, 0 none. */
export interface MemberChatLimits {
  maxMessagesPerChat: number | null;
  maxUsdMicrosPerChat: number | null;
  dailyUsdMicros: number | null;
  /** What applies: each value above, else the chat file's. */
  effective: { maxMessagesPerChat: number; maxUsdMicrosPerChat: number; dailyUsdMicros: number };
  updatedBy: string | null;
  updatedAt: Date | null;
}

export const decodeMemberChatLimits = (j: Json): MemberChatLimits => {
  const e = objOrNull(j, 'effective') ?? {};
  return {
    maxMessagesPerChat: intOrNull(j, 'max_messages_per_chat'),
    maxUsdMicrosPerChat: intOrNull(j, 'max_usd_micros_per_chat'),
    dailyUsdMicros: intOrNull(j, 'daily_usd_micros'),
    effective: {
      maxMessagesPerChat: intOrNull(e, 'max_messages_per_chat') ?? 0,
      maxUsdMicrosPerChat: intOrNull(e, 'max_usd_micros_per_chat') ?? 0,
      dailyUsdMicros: intOrNull(e, 'daily_usd_micros') ?? 0,
    },
    updatedBy: strOrNull(j, 'updated_by'),
    updatedAt: timeOrNull(j, 'updated_at'),
  };
};

/**
 * US dollars as typed (`2`, `2.50`, `$0.005`, at most six decimals) to micro-dollars, without a
 * float; null when it is not an amount.
 */
export function usdToMicros(text: string): number | null {
  const t = text.trim().replace(/^\$/, '');
  const m = /^(\d*)(?:\.(\d{0,6}))?$/.exec(t);
  if (!m || (m[1] === '' && (m[2] ?? '') === '')) return null;
  const whole = m[1] === '' ? 0 : Number(m[1]);
  const fraction = Number((m[2] ?? '').padEnd(6, '0'));
  const micros = whole * 1_000_000 + fraction;
  return Number.isSafeInteger(micros) ? micros : null;
}

/** Micro-dollars as a field shows them for editing: `2.5`, `0.005`, `0`. */
export function microsToUsdText(micros: number): string {
  const whole = Math.floor(micros / 1_000_000);
  const fraction = String(micros % 1_000_000).padStart(6, '0').replace(/0+$/, '');
  return fraction ? `${whole}.${fraction}` : String(whole);
}

export const decodeChatList = (j: Json): ChatList => {
  const t = objOrNull(j, 'today') ?? {};
  const l = objOrNull(j, 'limits') ?? {};
  return {
    chats: list(j, 'chats', decodeChat),
    allowed: bool(j, 'allowed', true),
    today: {
      spentUsdMicros: intOrNull(t, 'spent_usd_micros') ?? 0,
      capUsdMicros: intOrNull(t, 'cap_usd_micros') ?? 0,
      resetsAt: timeOrNull(t, 'resets_at'),
    },
    limits: {
      maxMessagesPerChat: intOrNull(l, 'max_messages_per_chat') ?? 0,
      maxUsdMicrosPerChat: intOrNull(l, 'max_usd_micros_per_chat') ?? 0,
    },
  };
};

/** The chat's assistant: `idle`, `offline`, `queued`, `working` or `failed`. */
export interface ChatAssistantStatus {
  state: string;
  detail: string | null;
}

/** True while a turn is queued or leased: the board refuses another message (409). */
export const isChatTurnOpen = (a: ChatAssistantStatus | null): boolean =>
  a != null && (a.state === 'queued' || a.state === 'offline' || a.state === 'working');

/** One answer of `GET /chats/{id}/messages`. */
export interface ChatPage {
  messages: ChatMessage[];
  assistant: ChatAssistantStatus;
  /** Something before `after` changed (a proposal decided or expired): read the chat again. */
  changed: boolean;
  updatedAt: Date | null;
}

export const decodeChatPage = (j: Json): ChatPage => {
  const a = objOrNull(j, 'assistant') ?? {};
  return {
    messages: list(j, 'messages', decodeChatMessage),
    assistant: { state: strOrNull(a, 'state') ?? 'idle', detail: strOrNull(a, 'detail') },
    changed: bool(j, 'changed'),
    updatedAt: timeOrNull(j, 'updated_at'),
  };
};
