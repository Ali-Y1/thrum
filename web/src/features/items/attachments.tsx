// Screenshots and files: the ones about to be sent, and a sent message's.

import { Download, FileText, ImageOff, Paperclip, X } from 'lucide-react';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { FileDownload } from '../../api/client';
import { isPicture, type Message } from '../../api/models';
import { acceptAttachments, attachmentOf, deliverFile, refusal, type Attachment } from '../../shared/lib/files';
import { formatBytes } from '../../shared/lib/format';
import type { Session } from '../../shared/session';
import { Spinner } from '../../shared/ui/common';
import { useDialog, useSession, useShowError, useToast } from '../../shared/providers';

/**
 * One object URL per blob, kept while the app runs, as the downloads are: the
 * pictures of a conversation and the few files about to be sent.
 */
const objectUrls = new WeakMap<Blob, string>();

function objectUrl(blob: Blob | null): string | null {
  if (!blob) return null;
  let url = objectUrls.get(blob);
  if (!url) {
    url = URL.createObjectURL(blob);
    objectUrls.set(blob, url);
  }
  return url;
}

/**
 * Files to send: added by the picker or pasted anywhere on the page (a screenshot
 * copied to the clipboard); a file that may not be sent is refused with a toast.
 */
export function useAttachments() {
  const [files, setFiles] = useState<Attachment[]>([]);
  const toast = useToast();
  const add = useRef<(picked: File[]) => void>(() => {});
  useEffect(() => {
    add.current = (picked: File[]) => {
      const list = picked.map(attachmentOf);
      const refused = list.map(refusal).filter((r): r is string => r != null);
      setFiles((f) => [...f, ...list.filter((a) => refusal(a) == null)]);
      if (refused.length > 0) toast(refused.join(' '));
    };
  });
  useEffect(() => {
    const onPaste = (e: ClipboardEvent) => {
      const pasted = [...(e.clipboardData?.files ?? [])];
      if (pasted.length > 0) add.current(pasted);
    };
    document.addEventListener('paste', onPaste);
    return () => document.removeEventListener('paste', onPaste);
  }, []);
  return {
    files,
    add: (picked: File[]) => add.current(picked),
    remove: (index: number) => setFiles((f) => f.filter((_, i) => i !== index)),
    clear: () => setFiles([]),
  };
}

/** A button that opens the system's file dialog, limited to what may be attached. */
export function AttachButton({
  onFiles,
  disabled,
  children,
  className = 'icon-btn',
  testId,
  label = 'Attach a screenshot or a file (or paste one)',
}: {
  onFiles: (files: File[]) => void;
  disabled?: boolean;
  children?: ReactNode;
  className?: string;
  testId?: string;
  label?: string;
}) {
  const input = useRef<HTMLInputElement>(null);
  return (
    <>
      <input
        ref={input}
        type="file"
        multiple
        accept={acceptAttachments}
        hidden
        data-testid={testId ? `${testId}.input` : undefined}
        onChange={(e) => {
          onFiles([...(e.target.files ?? [])]);
          e.target.value = '';
        }}
      />
      <button
        type="button"
        className={className}
        title={label}
        aria-label={label}
        disabled={disabled}
        onClick={() => input.current?.click()}
        data-testid={testId}
      >
        {children ?? <Paperclip size={20} aria-hidden />}
      </button>
    </>
  );
}

/** The files about to be sent, each with a remove button. */
export function PendingAttachments({ files, onRemove }: { files: Attachment[]; onRemove: (index: number) => void }) {
  if (files.length === 0) return null;
  return (
    <div className="wrap pending">
      {files.map((f, i) => (
        <span key={`${f.name}-${i}`} className="input-chip" data-testid={`attachment.${i}`}>
          {isPicture(f.mediaType) ? <PendingThumb blob={f.blob} /> : <FileText size={18} aria-hidden />}
          <span className="ellipsis">
            {f.name} · {formatBytes(f.blob.size)}
          </span>
          <button type="button" className="icon-btn tiny" aria-label={`Remove ${f.name}`} onClick={() => onRemove(i)}>
            <X size={14} aria-hidden />
          </button>
        </span>
      ))}
    </div>
  );
}

function PendingThumb({ blob }: { blob: Blob }) {
  const url = objectUrl(blob);
  return url ? <img className="chip-thumb" src={url} alt="" /> : null;
}

/** Downloads kept while the app runs, so a conversation does not fetch a picture on every render. */
const downloads = new Map<string, Promise<FileDownload>>();

function fetchFile(session: Session, itemKey: string, messageId: number, n: number): Promise<FileDownload> {
  const key = `${itemKey}/${messageId}/${n}`;
  let pending = downloads.get(key);
  if (!pending) {
    pending = session.request((api) => api.downloadMessageFile(itemKey, messageId, n));
    pending.catch(() => downloads.delete(key));
    downloads.set(key, pending);
  }
  return pending;
}

/** The files of a sent message: pictures as thumbnails that open full size, the others as chips that download. */
export function MessageFiles({ itemKey, message }: { itemKey: string; message: Message }) {
  const session = useSession();
  const showError = useShowError();
  const toast = useToast();
  if (message.files.length === 0) return null;
  const save = async (n: number) => {
    try {
      const d = await fetchFile(session, itemKey, message.id, n);
      toast(deliverFile(message.files[n].name, d.blob));
    } catch (e) {
      await showError(e);
    }
  };
  return (
    <div className="wrap message-files">
      {message.files.map((f, n) =>
        isPicture(f.mediaType) ? (
          <Thumbnail key={n} itemKey={itemKey} message={message} n={n} onSave={() => void save(n)} />
        ) : (
          <button key={n} type="button" className="chip" onClick={() => void save(n)} data-testid={`file.${message.id}.${n}`}>
            <FileText size={16} aria-hidden /> {f.name}
          </button>
        ),
      )}
    </div>
  );
}

function Thumbnail({
  itemKey,
  message,
  n,
  onSave,
}: {
  itemKey: string;
  message: Message;
  n: number;
  onSave: () => void;
}) {
  const session = useSession();
  const dialog = useDialog();
  const [blob, setBlob] = useState<Blob | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let live = true;
    fetchFile(session, itemKey, message.id, n).then(
      (d) => live && setBlob(d.blob),
      () => live && setFailed(true),
    );
    return () => {
      live = false;
    };
  }, [session, itemKey, message.id, n]);
  const url = objectUrl(blob);
  const file = message.files[n];
  const view = () =>
    void dialog<void>((close) => (
      <div className="image-viewer">
        <img src={url!} alt={file.name} />
        <div className="dialog-actions">
          <span className="ellipsis spacer">{file.name}</span>
          <button className="btn text" onClick={onSave}>
            <Download size={16} aria-hidden /> Save
          </button>
          <button className="btn text" onClick={() => close()}>
            Close
          </button>
        </div>
      </div>
    ));
  return (
    <button
      type="button"
      className="thumbnail"
      title={file.name}
      disabled={!url}
      onClick={view}
      data-testid={`file.${message.id}.${n}`}
    >
      {url ? (
        <img src={url} alt={file.name} />
      ) : failed ? (
        <ImageOff size={20} className="error-icon" aria-label="Could not load the picture" />
      ) : (
        <Spinner size={18} />
      )}
    </button>
  );
}
