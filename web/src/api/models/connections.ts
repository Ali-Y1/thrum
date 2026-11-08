import { type Json, bool, isObj, obj, str, strOrNull, strings, time, timeOrNull } from './decode';

// ---- Connections ------------------------------------------------

export type ConnectionServer =
  | { type: 'http'; url: string; headers?: Record<string, string> }
  | { type: 'stdio'; command: string; args?: string[]; env?: Record<string, string> };

export interface StationGrant {
  station: string;
  /** The tools it may call; none: every tool. */
  tools?: string[];
}

/** docs/api.md `ConnectionBody`: a connection as staff write it. */
export interface ConnectionBody {
  title: string;
  description?: string;
  template?: string;
  enabled?: boolean;
  server: ConnectionServer;
  grants?: { stations?: StationGrant[]; chat?: { roles: string[]; tools?: string[] } };
}

export interface ConnectionTool {
  name: string;
  description: string;
}

/** docs/api.md `Connection`. */
export interface Connection {
  name: string;
  title: string;
  description: string;
  template: string | null;
  enabled: boolean;
  /** `http` or `stdio`. */
  kind: string;
  body: ConnectionBody;
  /** The org secrets its server names. */
  secrets: string[];
  /** `unknown`, `checking`, `ok` or `failed`. */
  health: string;
  healthMessage: string | null;
  checkedAt: Date | null;
  /** What its last check found; null until it is checked. */
  tools: ConnectionTool[] | null;
  /** The routines that name it. */
  routines: string[];
  updatedBy: string | null;
  updatedAt: Date;
}

export const decodeConnection = (j: Json): Connection => {
  const tools = Array.isArray(j['tools'])
    ? (j['tools'] as unknown[]).filter(isObj).map((t) => ({
        name: str(t, 'name', 'ConnectionTool'),
        description: strOrNull(t, 'description') ?? '',
      }))
    : null;
  return {
    name: str(j, 'name', 'Connection'),
    title: str(j, 'title', 'Connection'),
    description: strOrNull(j, 'description') ?? '',
    template: strOrNull(j, 'template'),
    enabled: bool(j, 'enabled', true),
    kind: str(j, 'kind', 'Connection'),
    body: obj(j, 'body', 'Connection') as unknown as ConnectionBody,
    secrets: strings(j, 'secrets'),
    health: strOrNull(j, 'health') ?? 'unknown',
    healthMessage: strOrNull(j, 'health_message'),
    checkedAt: timeOrNull(j, 'checked_at'),
    tools,
    routines: strings(j, 'routines'),
    updatedBy: strOrNull(j, 'updated_by'),
    updatedAt: time(j, 'updated_at', 'Connection'),
  };
};
