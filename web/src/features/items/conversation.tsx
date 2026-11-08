// An item's conversation: the reporter, staff
// and the thrum assistant. While on screen it listens to the board and calls
// onItemChanged when the item itself changed, so the page reads it again.

import { Bot, CircleAlert, CloudOff, Hourglass, MessagesSquare, Send } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { ApiError, isAbort } from '../../api/client';
import { messageAuthor, type Assistant, type Message } from '../../api/models';
import { uploadAll } from '../../shared/lib/files';
import { formatTime } from '../../shared/lib/format';
import { orgOf } from '../../shared/session';
import { AttachButton, MessageFiles, PendingAttachments, useAttachments } from './attachments';
import { MarkdownText, Spinner } from '../../shared/ui/common';
import { useSession, useShowError } from '../../shared/providers';
import { pause } from '../../shared/ui/watch';

/** How long one read of the conversation waits on the board for news, in seconds. */
export const conversationWaitSeconds = 20;

const merge = (known: Message[], incoming: Message[]): Message[] => {
  const ids = new Set(known.map((m) => m.id));
  const added = incoming.filter((m) => !ids.has(m.id));
  return added.length === 0 ? known : [...known, ...added].sort((a, b) => a.id - b.id);
};

export function ConversationPanel({
  itemKey,
  onItemChanged,
  hint,
}: {
  itemKey: string;
  onItemChanged: () => void;
  /** Shown above the conversation, for example why it matters now. */
  hint?: string | null;
}) {
  const session = useSession();
  const showError = useShowError();
  const [messages, setMessages] = useState<Message[]>([]);
  const [assistant, setAssistant] = useState<Assistant | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [sending, setSending] = useState(false);
  const [input, setInput] = useState('');
  const attachments = useAttachments();
  const last = useRef(0);
  const changed = useRef(onItemChanged);
  useEffect(() => {
    changed.current = onItemChanged;
  });

  // The panel is keyed by its item: another item gets a new panel.
  useEffect(() => {
    const abort = new AbortController();
    const signal = abort.signal;
    void (async () => {
      let wait = 0;
      while (!signal.aborted) {
        try {
          const page = await session.request((api) => api.messages(itemKey, last.current, wait, signal));
          if (signal.aborted) return;
          setMessages((known) => merge(known, page.messages));
          if (page.messages.length > 0) {
            last.current = Math.max(last.current, ...page.messages.map((m) => m.id));
          }
          setAssistant(page.assistant);
          setLoaded(true);
          if (page.changed) changed.current();
          wait = conversationWaitSeconds;
        } catch (e) {
          if (signal.aborted || isAbort(e)) return;
          if (e instanceof ApiError && e.isUnauthenticated) return;
          await pause(3000, signal);
        }
      }
    })();
    return () => abort.abort();
  }, [session, itemKey]);

  const send = async () => {
    const text = input.trim();
    if ((!text && attachments.files.length === 0) || sending) return;
    setSending(true);
    try {
      const files = await uploadAll(session, orgOf(itemKey), attachments.files);
      const message = await session.request((api) => api.say(itemKey, text, files));
      // The listener reads after the last message it saw, so it still gets the
      // ones written before this one.
      setMessages((known) => merge(known, [message]));
      attachments.clear();
      setInput('');
    } catch (e) {
      await showError(e);
    } finally {
      setSending(false);
    }
  };

  return (
    <div className="conversation" data-testid="conversation">
      {hint && <p className="muted small">{hint}</p>}
      {!loaded ? (
        <div className="centered-row">
          <Spinner />
        </div>
      ) : messages.length === 0 ? (
        <p className="muted small">No messages yet.</p>
      ) : (
        messages.map((m) => <Bubble key={m.id} message={m} itemKey={itemKey} />)
      )}
      {assistant && <AssistantLine assistant={assistant} />}
      <PendingAttachments files={attachments.files} onRemove={attachments.remove} />
      <form
        className="composer"
        onSubmit={(e) => {
          e.preventDefault();
          void send();
        }}
      >
        <AttachButton onFiles={attachments.add} disabled={sending} testId="conversation.attach" />
        <textarea
          value={input}
          rows={1}
          placeholder="Write a message"
          aria-label="Message"
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            // Ctrl or Cmd with Enter sends; Enter alone is a new line.
            if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
              e.preventDefault();
              void send();
            }
          }}
          data-testid="conversation.input"
        />
        <button
          type="submit"
          className="icon-btn filled"
          title="Send"
          aria-label="Send"
          disabled={sending}
          data-testid="conversation.send"
        >
          {sending ? <Spinner size={18} /> : <Send size={18} aria-hidden />}
        </button>
      </form>
    </div>
  );
}

function Bubble({ message, itemKey }: { message: Message; itemKey: string }) {
  const agent = message.from === 'agent';
  return (
    <div className={`bubble ${agent ? 'agent' : 'person'}`} data-testid={`message.${message.id}`}>
      <div className="bubble-head small">
        {agent && <Bot size={14} aria-hidden />}
        <span>
          {messageAuthor(message)} · {formatTime(message.at)}
        </span>
      </div>
      {message.body.trim() && <MarkdownText text={message.body} />}
      <MessageFiles itemKey={itemKey} message={message} />
    </div>
  );
}

function AssistantLine({ assistant }: { assistant: Assistant }) {
  const minutes = Math.ceil(assistant.idleSeconds / 60);
  let icon = null;
  let text = '';
  let busy = false;
  switch (assistant.status) {
    case 'offline':
      icon = <CloudOff size={16} aria-hidden />;
      text = 'The assistant is offline. What you write is kept, and it answers as soon as it is back.';
      break;
    case 'starting':
      icon = <Hourglass size={16} aria-hidden />;
      text = 'The assistant is starting…';
      busy = true;
      break;
    case 'working':
      text = 'The assistant is reading and writing…';
      busy = true;
      break;
    case 'waiting':
      icon = <MessagesSquare size={16} aria-hidden />;
      text =
        `The assistant is waiting for an answer. After ${minutes} minutes without one, ` +
        'the item waits in Needs info until someone writes.';
      break;
    case 'failed':
      icon = <CircleAlert size={16} aria-hidden />;
      text =
        'The assistant could not get going this time. Staff can see why and start it again; what you write is kept.';
      break;
  }
  if (!text) return null;
  return (
    <div className="assistant-line muted small" data-testid={`assistant.${assistant.status}`}>
      {busy ? <Spinner size={14} /> : icon}
      <span>{text}</span>
    </div>
  );
}
