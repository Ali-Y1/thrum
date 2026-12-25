import { type Json, bool, int, intOrNull, list, objOrNull, str, strOrNull, time, timeOrNull } from './decode';
import { humanize } from './lifecycle';

// ---- Conversation -----------------------------------------------------------

export interface FileRef {
  name: string;
  mediaType: string;
  sha256: string;
  bytes: number;
}

export const decodeFileRef = (j: Json): FileRef => ({
  name: str(j, 'name', 'FileRef'),
  mediaType: strOrNull(j, 'media_type') ?? 'application/octet-stream',
  sha256: strOrNull(j, 'sha256') ?? '',
  bytes: intOrNull(j, 'bytes') ?? 0,
});

export const fileRefJson = (f: FileRef): Json => ({
  name: f.name,
  media_type: f.mediaType,
  sha256: f.sha256,
  bytes: f.bytes,
});

export const isPicture = (mediaType: string): boolean => mediaType.startsWith('image/');

/** A recording the app plays in place: a browser's are WebM. */
export const isVideo = (mediaType: string): boolean => mediaType.startsWith('video/');

export interface Message {
  id: number;
  at: Date;
  /** `reporter`, `tester`, `staff` or `agent`. */
  from: string;
  name: string | null;
  /** Markdown; empty when the message is only files. */
  body: string;
  files: FileRef[];
}

export const decodeMessage = (j: Json): Message => ({
  id: int(j, 'id', 'Message'),
  at: time(j, 'at', 'Message'),
  from: str(j, 'from', 'Message'),
  name: strOrNull(j, 'name'),
  body: strOrNull(j, 'body') ?? '',
  files: list(j, 'files', decodeFileRef),
});

export function messageAuthor(m: Message): string {
  if (m.from === 'agent') return 'thrum assistant';
  return m.name || humanize(m.from);
}

/** What the conversation's agent is doing. */
export interface Assistant {
  /** `idle`, `offline`, `starting`, `working`, `waiting` or `failed`. */
  status: string;
  idleSeconds: number;
}

/** One answer of `GET /items/{key}/messages`. */
export interface MessagePage {
  messages: Message[];
  assistant: Assistant;
  /** Something about the item changed: read the item again. */
  changed: boolean;
  updatedAt: Date | null;
}

export const decodeMessagePage = (j: Json): MessagePage => {
  const a = objOrNull(j, 'assistant') ?? {};
  return {
    messages: list(j, 'messages', decodeMessage),
    assistant: {
      status: strOrNull(a, 'status') ?? 'idle',
      idleSeconds: intOrNull(a, 'idle_seconds') ?? 600,
    },
    changed: bool(j, 'changed'),
    updatedAt: timeOrNull(j, 'updated_at'),
  };
};
