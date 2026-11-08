import { type Json, bool, int, objOrNull, str, strOrNull, strings, time } from './decode';

// ---- Secrets -------------------------------------------------------

/** An org secret as staff see it: never its value. */
export interface OrgSecret {
  name: string;
  /** The project's slug; null: every project of the org. */
  project: string | null;
  stations: string[];
  /** A job claimed into a person's session receives it too. */
  sessions: boolean;
  /** A connection may name it as ${NAME}. */
  connections: boolean;
  /** A `THRUM_…` (or `CAIRN_…`) name the board reads itself, never delivered. */
  boardOwn: boolean;
  /** Sealed with the key the board seals with now. */
  keyMatches: boolean;
  /** The board opens it (current or previous key); false: set it again. */
  opens: boolean;
  setBy: string | null;
  setAt: Date;
}

export const decodeOrgSecret = (j: Json): OrgSecret => ({
  name: str(j, 'name', 'Secret'),
  project: strOrNull(j, 'project'),
  stations: strings(j, 'stations'),
  sessions: bool(j, 'sessions'),
  connections: bool(j, 'connections'),
  boardOwn: bool(j, 'board_own'),
  keyMatches: bool(j, 'key_matches', true),
  opens: bool(j, 'opens', true),
  setBy: strOrNull(j, 'set_by'),
  setAt: time(j, 'set_at', 'Secret'),
});

/** What happened to an org's settings: secrets set, rotated, deleted, delivered. */
export interface OrgEvent {
  id: number;
  kind: string;
  actorKind: string;
  actor: string | null;
  data: Json;
  createdAt: Date;
}

export const decodeOrgEvent = (j: Json): OrgEvent => ({
  id: int(j, 'id', 'OrgEvent'),
  kind: str(j, 'kind', 'OrgEvent'),
  actorKind: str(j, 'actor_kind', 'OrgEvent'),
  actor: strOrNull(j, 'actor'),
  data: objOrNull(j, 'data') ?? {},
  createdAt: time(j, 'created_at', 'OrgEvent'),
});

/** What a rekey did, by `NAME` or `project/NAME`. */
export interface Rekeyed {
  rekeyed: string[];
  skipped: number;
  unreadable: string[];
}

export const decodeRekeyed = (j: Json): Rekeyed => ({
  rekeyed: strings(j, 'rekeyed'),
  skipped: int(j, 'skipped', 'Rekeyed'),
  unreadable: strings(j, 'unreadable'),
});

/** The org's two HMAC secrets: GitHub's webhooks and a product's handoffs sign with them. */
export type HmacSecret = 'webhook' | 'handoff';

/** `STAGE_TOKEN`: what the board takes as a secret's name. */
export const secretNamePattern = /^[A-Z][A-Z0-9_]{0,63}$/;
