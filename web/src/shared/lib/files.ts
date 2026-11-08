// Attachments: what may be sent, uploading them, and handing a download to the browser.

import type { FileRef } from '../../api/models';
import type { Session } from '../session';
import { formatBytes } from './format';

/** What may be attached, by extension: pictures, PDFs and plain text (the board refuses anything a browser would run). */
export const attachable: Record<string, string> = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  webp: 'image/webp',
  pdf: 'application/pdf',
  txt: 'text/plain',
  csv: 'text/csv',
};

/** The `accept` of a file input. */
export const acceptAttachments = Object.keys(attachable)
  .map((e) => `.${e}`)
  .join(',');

/** The largest file the board takes. */
export const maxAttachmentBytes = 20 * 1024 * 1024;

/** The media type of [name] when it may be attached. */
export function mediaTypeOf(name: string): string | null {
  const dot = name.lastIndexOf('.');
  if (dot < 0) return null;
  return attachable[name.slice(dot + 1).toLowerCase()] ?? null;
}

/** A file the person is about to send. */
export interface Attachment {
  name: string;
  mediaType: string;
  blob: Blob;
}

/** A picked or pasted file as an attachment; a pasted screenshot gets a name. */
export function attachmentOf(file: File): Attachment {
  const type = file.type || mediaTypeOf(file.name) || 'application/octet-stream';
  const name =
    !file.name || file.name === 'image.png'
      ? `pasted-${Date.now()}.${type.split('/').pop()}`
      : file.name;
  return { name, mediaType: mediaTypeOf(name) ?? type, blob: file };
}

/** Why [a] cannot be sent, or null when it can. */
export function refusal(a: Attachment): string | null {
  if (!Object.values(attachable).includes(a.mediaType)) {
    return `${a.name} cannot be attached: pictures, PDFs and plain text can.`;
  }
  if (a.blob.size > maxAttachmentBytes) return `${a.name} is over ${formatBytes(maxAttachmentBytes)}.`;
  return null;
}

/** Uploads each attachment to org [orgKey]; their references, in order. */
export async function uploadAll(session: Session, orgKey: string, files: Attachment[]): Promise<FileRef[]> {
  const refs: FileRef[] = [];
  for (const a of files) {
    refs.push(await session.request((api) => api.upload(orgKey, a.name, a.mediaType, a.blob)));
  }
  return refs;
}

/** Gives the bytes to the browser as a download; returns a line for the user. */
export function deliverFile(name: string, blob: Blob): string {
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = name;
  anchor.style.display = 'none';
  document.body.append(anchor);
  anchor.click();
  anchor.remove();
  // Give the browser time to start the download before the URL goes.
  setTimeout(() => URL.revokeObjectURL(url), 30_000);
  return `Downloading ${name}`;
}
