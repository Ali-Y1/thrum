// The board chat: a person's own assistant, in its own menu entry. It reads the
// board as its owner and proposes writes the owner confirms here. Each turn runs on a
// runner; while it is queued or working the composer waits. An org without a chat file has
// no chat: `GET /orgs/{key}/chats` answers 404 and the menu entry stays hidden.
//
// It reads like a chat: `/chat` is a new conversation, started by typing (the first message
// creates the chat, so no chat is ever empty); an open chat fills the screen between the top
// bar and the bottom navigation, with the composer pinned under a thread that scrolls alone.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  Bot,
  Check,
  CircleAlert,
  CloudOff,
  CornerDownRight,
  EllipsisVertical,
  Flag,
  Hourglass,
  Info,
  MessageSquare,
  MessageSquareText,
  MoveRight,
  Pencil,
  Plus,
  Send,
  Tags,
  Trash,
  X,
  type LucideIcon,
} from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react';
import { Link, NavLink, useLocation, useNavigate, useParams } from 'react-router-dom';
import { ApiError, isAbort } from '../../api/client';
import {
  chatActionItem,
  chatChangeText,
  chatProposalChange,
  chatTitle,
  describeChatAction,
  humanize,
  isChatFull,
  isChatTurnOpen,
  isOpenProposal,
  type Chat,
  type ChatAction,
  type ChatAssistantStatus,
  type ChatLimits,
  type ChatList,
  type ChatMessage,
  type ChatProposal,
  type ChatToday,
} from '../../api/models';
import { daysAgo, formatClock, formatDay, formatShortAge, formatTime, formatUntil, formatUsd } from '../../shared/lib/format';
import { AccountMenu } from '../account/account';
import { EmptyState, IconButton, IconOf, kindIcon, MarkdownText, PageTitle, QueryView, Spinner, Tag, TopBar, type Tone } from '../../shared/ui/common';
import { ConfirmDialog, FormDialog } from '../../shared/ui/dialogs';
import { PriorityIcon } from '../items/items-view';
import { Menu } from '../../shared/ui/menu';
import { useBusy, useDialog, useProjects, useSession, useShowError, useToast } from '../../shared/providers';
import { pause } from '../../shared/ui/watch';

/** How long one read of a chat waits on the board for news, in seconds (the board allows 30). */
export const chatWaitSeconds = 20;

export const chatsKey = (orgKey: string) => ['chats', orgKey];

/**
 * The caller's chats in [orgKey]. A 404 means the org has no chat for them: the menu entry
 * is hidden. The answer is kept a minute; writes in the chat read it again.
 */
export function useChats(orgKey: string) {
  const session = useSession();
  return useQuery({
    queryKey: chatsKey(orgKey),
    queryFn: () => session.request((api) => api.listChats(orgKey)),
    staleTime: 60_000,
    retry: false,
  });
}

/** True once the org's chat answered for the caller. */
export function useChatAvailable(orgKey: string): boolean {
  return useChats(orgKey).data !== undefined;
}

/** What the start view offers to type: the label, and what it puts in the box. */
export const chatStarters: { label: string; text: string }[] = [
  { label: "What's the state of my items?", text: "What's the state of my items?" },
  { label: 'Is anything filed about …?', text: 'Is anything filed about ' },
  { label: 'File a bug for me', text: 'File a bug for me: ' },
];

/** The chats the list shows: those with a message, and the open one. */
export const visibleChats = (chats: Chat[], openId: string | null): Chat[] =>
  chats.filter((c) => c.lastMessage != null || c.id === openId);

/** What the router carries into the chat page: a just-created chat's first message, a focus ask. */
interface ChatLocationState {
  sent?: ChatMessage;
  focus?: number;
}

export function ChatScreen() {
  const session = useSession();
  const org = session.org!;
  const { id } = useParams();
  const chats = useChats(org.key);
  const notFound = chats.error instanceof ApiError && chats.error.status === 404;
  return (
    <div className={`page chat-page${id ? ' open' : ''}`}>
      <TopBar title={<PageTitle title="Chat" />} actions={<AccountMenu />} />
      {notFound ? (
        <EmptyState
          icon={MessageSquare}
          title="No chat here"
          text="This organization has no chat for you. Staff turn it on in Settings → Chat."
          testId="chat.none"
        />
      ) : (
        <QueryView query={chats}>
          {(list) => {
            const shown = visibleChats(list.chats, id ?? null);
            return (
              <div className={`chat-layout${id ? ' open' : ''}${shown.length > 0 ? ' has-chats' : ' no-chats'}`}>
                <ChatSidebar orgKey={org.key} list={list} chats={shown} openId={id ?? null} />
                <div className="chat-main">
                  {id ? (
                    <ChatConversation key={id} orgKey={org.key} chatId={id} list={list} />
                  ) : (
                    <ChatStart orgKey={org.key} list={list} />
                  )}
                </div>
              </div>
            );
          }}
        </QueryView>
      )}
    </div>
  );
}

/** Today's chat spend against the daily cap, in one line; when it resets is its tooltip. */
export function TodayLine({ today }: { today: ChatToday }) {
  const text =
    today.capUsdMicros > 0
      ? `Today ${formatUsd(today.spentUsdMicros)} of ${formatUsd(today.capUsdMicros)}`
      : `Today ${formatUsd(today.spentUsdMicros)}`;
  const title = [
    today.capUsdMicros > 0 ? null : 'No daily cap',
    today.resetsAt ? `Resets ${formatTime(today.resetsAt)}` : null,
  ]
    .filter(Boolean)
    .join(' · ');
  return (
    <span className="chat-today muted small" title={title || undefined} data-testid="chat.today">
      {text}
    </span>
  );
}

/** Rename and delete, from the list's ⋮ and the open chat's. */
function useChatActions(orgKey: string, openId: string | null) {
  const session = useSession();
  const queries = useQueryClient();
  const navigate = useNavigate();
  const dialog = useDialog();
  const { busy, run } = useBusy();
  const refresh = () => queries.invalidateQueries({ queryKey: chatsKey(orgKey) });

  const rename = async (chat: Chat) => {
    const values = await dialog<Record<string, string>>((close) => (
      <FormDialog
        title="Rename the chat"
        fields={[{ name: 'title', label: 'Title', required: true, initial: chat.title ?? '' }]}
        submitLabel="Rename"
        close={close}
      />
    ));
    const title = values?.['title'];
    if (!title) return;
    await run(async () => {
      await session.request((api) => api.renameChat(chat.id, title));
      await refresh();
    });
  };

  const remove = async (chat: Chat) => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title="Delete the chat?"
        body={`"${chatTitle(chat)}" goes with its messages and its proposals. What was confirmed stays on the board.`}
        action="Delete"
        close={close}
        testId="chat.delete.confirm"
      />
    ));
    if (!ok) return;
    await run(async () => {
      await session.request((api) => api.deleteChat(chat.id));
      if (openId === chat.id) navigate('/chat', { replace: true });
      await refresh();
    });
  };

  return { busy, rename, remove };
}

function ChatMenu({ chat, actions, at }: { chat: Chat; actions: ReturnType<typeof useChatActions>; at: string }) {
  return (
    <Menu
      icon={EllipsisVertical}
      label={`Actions for ${chatTitle(chat)}`}
      testId={`chat.${at}menu.${chat.id}`}
      entries={[
        { icon: Pencil, label: 'Rename', onSelect: () => void actions.rename(chat), testId: `chat.${at}rename.${chat.id}` },
        { icon: Trash, label: 'Delete', onSelect: () => void actions.remove(chat), testId: `chat.${at}delete.${chat.id}` },
      ]}
    />
  );
}

/** When a chat last moved: its last message, else its own update. */
const chatTime = (c: Chat): Date => c.lastMessage?.createdAt ?? c.updatedAt;

/** The list's groups: Today, Yesterday, Earlier, in the list's order (newest first). */
export function groupChats(chats: Chat[], now: Date = new Date()): { label: string; chats: Chat[] }[] {
  const groups = [
    { label: 'Today', chats: [] as Chat[] },
    { label: 'Yesterday', chats: [] as Chat[] },
    { label: 'Earlier', chats: [] as Chat[] },
  ];
  for (const c of chats) groups[Math.min(Math.max(daysAgo(chatTime(c), now), 0), 2)]!.chats.push(c);
  return groups.filter((g) => g.chats.length > 0);
}

/** Markdown as one plain line, for a list row's preview. */
export function stripMarkdown(text: string): string {
  return text
    .replace(/```[^\n]*\n?/g, ' ')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^\s{0,3}(#{1,6}\s+|>\s?|[-*+]\s+|\d+[.)]\s+)/gm, '')
    .replace(/(\*\*|__|~~|`)/g, '')
    .replace(/(^|[\s(])[*_]([^*_\s][^*_]*?)[*_](?=[\s).,!?:;]|$)/gm, '$1$2')
    .replace(/\s+/g, ' ')
    .trim();
}

function ChatSidebar({
  orgKey,
  list,
  chats,
  openId,
}: {
  orgKey: string;
  list: ChatList;
  chats: Chat[];
  openId: string | null;
}) {
  const navigate = useNavigate();
  const actions = useChatActions(orgKey, openId);
  return (
    <aside className="chat-sidebar" aria-label="Chats">
      <div className="chat-sidebar-head">
        <button
          type="button"
          className="btn tonal chat-new"
          disabled={actions.busy}
          onClick={() => navigate('/chat', { state: { focus: Date.now() } satisfies ChatLocationState })}
          data-testid="chat.new"
        >
          <Plus size={18} aria-hidden /> New chat
        </button>
        <TodayLine today={list.today} />
      </div>
      {chats.length === 0 ? (
        <p className="muted small chat-list-empty">Your chats show here once you write in one.</p>
      ) : (
        groupChats(chats).map((g) => (
          <section key={g.label} className="chat-list-group" aria-label={g.label}>
            <h3 className="chat-list-head">{g.label}</h3>
            <ul className="plain chat-list">
              {g.chats.map((c) => (
                <li key={c.id} className="chat-row" data-testid={`chat.row.${c.id}`}>
                  <NavLink to={`/chat/${encodeURIComponent(c.id)}`} className="chat-link">
                    <span className="chat-link-top">
                      <span className="chat-link-title ellipsis" data-testid={`chat.row.${c.id}.title`}>
                        {chatTitle(c)}
                      </span>
                      <time className="muted tiny" dateTime={chatTime(c).toISOString()} title={formatTime(chatTime(c))}>
                        {formatShortAge(chatTime(c))}
                      </time>
                    </span>
                    <span className="muted small ellipsis" data-testid={`chat.row.${c.id}.preview`}>
                      {c.lastMessage
                        ? `${c.lastMessage.author === 'person' ? 'You: ' : ''}${stripMarkdown(c.lastMessage.body)}`
                        : 'No messages yet'}
                    </span>
                  </NavLink>
                  <ChatMenu chat={c} actions={actions} at="" />
                </li>
              ))}
            </ul>
          </section>
        ))
      )}
    </aside>
  );
}

// ---- The composer -------------------------------------------------------------------

/** Why the composer takes nothing now; null when it does. */
export interface ComposerReason {
  text: string;
  icon: LucideIcon;
}

/** The line a full chat's composer shows. */
export const chatFullText = 'This chat reached its limit; start a new chat.';

/**
 * `4 of 30 messages · $0.42 of $2.00`: what [chat] used of its limits, those above 0; null when
 * it has none.
 */
export function chatUsageText(chat: Chat, limits: ChatLimits): string | null {
  const parts = [
    limits.maxMessagesPerChat > 0 ? `${chat.personMessages} of ${limits.maxMessagesPerChat} messages` : null,
    limits.maxUsdMicrosPerChat > 0
      ? `${formatUsd(chat.spentUsdMicros)} of ${formatUsd(limits.maxUsdMicrosPerChat)}`
      : null,
  ].filter(Boolean);
  return parts.length > 0 ? parts.join(' · ') : null;
}

export function composerReason(
  assistant: ChatAssistantStatus | null,
  list: ChatList,
  chat: Chat | null = null,
): ComposerReason | null {
  if (isChatTurnOpen(assistant)) return { text: 'The assistant is answering…', icon: Hourglass };
  if (chat && isChatFull(chat, list.limits)) return { text: chatFullText, icon: CircleAlert };
  if (list.allowed) return null;
  const t = list.today;
  if (t.capUsdMicros > 0 && t.spentUsdMicros >= t.capUsdMicros) {
    const day = t.resetsAt ? daysAgo(t.resetsAt) : null;
    const at =
      t.resetsAt == null
        ? ''
        : day === 0
          ? ` at ${formatClock(t.resetsAt)}`
          : day === -1
            ? ` tomorrow at ${formatClock(t.resetsAt)}`
            : ` on ${formatTime(t.resetsAt)}`;
    return { text: `Today's limit is reached${at ? `; it resets${at}` : ''}.`, icon: CircleAlert };
  }
  return { text: "The organization's chat budget for this month is spent.", icon: CircleAlert };
}

const maxRows = 8;

/** One rounded field: a textarea that grows from one to eight lines, with Send inside it. */
function Composer({
  value,
  onChange,
  onSend,
  sending,
  reason,
  refusal,
  inputRef,
  placeholder,
}: {
  value: string;
  onChange: (value: string) => void;
  onSend: () => void;
  sending: boolean;
  reason: ComposerReason | null;
  refusal: string | null;
  inputRef: RefObject<HTMLTextAreaElement | null>;
  placeholder: string;
}) {
  useLayoutEffect(() => {
    const el = inputRef.current;
    // Where the browser sizes a field to its content, the stylesheet does it (1 to 8 lines).
    if (!el || (typeof CSS !== 'undefined' && CSS.supports?.('field-sizing', 'content'))) return;
    const fit = () => {
      const style = getComputedStyle(el);
      const line = parseFloat(style.lineHeight) || 20;
      const padding = (parseFloat(style.paddingTop) || 0) + (parseFloat(style.paddingBottom) || 0);
      const max = line * maxRows + padding;
      el.style.height = 'auto';
      const wanted = Math.max(el.scrollHeight, line + padding);
      el.style.height = `${Math.min(wanted, max)}px`;
      el.style.overflowY = wanted > max ? 'auto' : 'hidden';
    };
    fit();
    // Again once styles and fonts have settled, and when the width changes the wrapping.
    const frame = requestAnimationFrame(fit);
    window.addEventListener('resize', fit);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener('resize', fit);
    };
  }, [value, reason, inputRef]);

  return (
    <form
      className="chat-composer"
      onSubmit={(e) => {
        e.preventDefault();
        onSend();
      }}
    >
      <div className="chat-composer-inner">
        {refusal && (
          <p className="chat-composer-error small error-text" role="alert">
            {refusal}
          </p>
        )}
        <div className={`chat-field${reason ? ' closed' : ''}`}>
          {reason ? (
            <div className="chat-field-reason" role="status" data-testid="chat.composer.reason">
              <IconOf icon={reason.icon} size={16} />
              <span>{reason.text}</span>
            </div>
          ) : (
            <textarea
              ref={inputRef}
              value={value}
              rows={1}
              maxLength={20_000}
              placeholder={placeholder}
              aria-label="Message"
              aria-describedby="chat-hint"
              onChange={(e) => onChange(e.target.value)}
              onKeyDown={(e) => {
                // Enter sends, as in a chat; Shift+Enter is a new line. Not while an input method
                // is still composing a character.
                if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                  e.preventDefault();
                  onSend();
                }
              }}
              data-testid="chat.input"
            />
          )}
          <button
            type="submit"
            className="icon-btn filled chat-send"
            title={reason?.text ?? 'Send'}
            aria-label="Send"
            disabled={sending || reason != null || !value.trim()}
            data-testid="chat.send"
          >
            {sending ? <Spinner size={18} /> : <Send size={18} aria-hidden />}
          </button>
        </div>
        {!reason && (
          <p className="chat-hint tiny muted" id="chat-hint">
            Enter to send · Shift+Enter for a new line
          </p>
        )}
      </div>
    </form>
  );
}

// ---- A new chat ------------------------------------------------------------------------

/** `/chat`: no chat open. The first message sent creates the chat and opens it. */
function ChatStart({ orgKey, list }: { orgKey: string; list: ChatList }) {
  const session = useSession();
  const queries = useQueryClient();
  const navigate = useNavigate();
  const location = useLocation();
  const focus = (location.state as ChatLocationState | null)?.focus;
  const [input, setInput] = useState('');
  const [sending, setSending] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const reason = composerReason(null, list);

  // "New chat" asks for the box.
  useEffect(() => {
    if (focus) inputRef.current?.focus();
  }, [focus]);

  const start = (text: string) => {
    setInput(text);
    requestAnimationFrame(() => {
      const el = inputRef.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(text.length, text.length);
    });
  };

  const send = async () => {
    const text = input.trim();
    if (!text || sending || reason) return;
    setSending(true);
    setRefusal(null);
    let chat: Chat | null = null;
    try {
      chat = await session.request((api) => api.createChat(orgKey));
      const created = chat;
      const message = await session.request((api) => api.sendChatMessage(created.id, text));
      void queries.invalidateQueries({ queryKey: chatsKey(orgKey) });
      navigate(`/chat/${encodeURIComponent(created.id)}`, { state: { sent: message } satisfies ChatLocationState });
    } catch (e) {
      if (chat != null && e instanceof ApiError && e.status === 422) {
        // A cap: the board wrote the refusal in the chat as a line; it shows there.
        void queries.invalidateQueries({ queryKey: chatsKey(orgKey) });
        navigate(`/chat/${encodeURIComponent(chat.id)}`);
        return;
      }
      if (chat != null) {
        // The chat would stay empty: take it away again.
        const empty = chat;
        void session.request((api) => api.deleteChat(empty.id)).catch(() => undefined);
      }
      setRefusal(e instanceof Error ? e.message : String(e));
      setSending(false);
    }
  };

  return (
    <div className="chat-conversation chat-start" data-testid="chat.start">
      <div className="chat-thread">
        <div className="chat-thread-inner chat-start-body">
          <div className="chat-intro">
            <span className="chat-intro-icon" aria-hidden>
              <Bot size={26} />
            </span>
            <h2>Ask the board</h2>
            <p className="muted">
              The assistant reads what you may see, answers about items, and proposes what to file or change. Nothing
              changes until you confirm it.
            </p>
          </div>
          {!reason && (
            <div className="chat-starters" role="group" aria-label="Suggestions">
              {chatStarters.map((s, i) => (
                <button
                  key={s.label}
                  type="button"
                  className="chip chat-starter"
                  onClick={() => start(s.text)}
                  data-testid={`chat.starter.${i}`}
                >
                  {s.label}
                </button>
              ))}
            </div>
          )}
        </div>
      </div>
      <Composer
        value={input}
        onChange={setInput}
        onSend={() => void send()}
        sending={sending}
        reason={reason}
        refusal={refusal}
        inputRef={inputRef}
        placeholder="Ask the board"
      />
    </div>
  );
}

// ---- An open chat ------------------------------------------------------------------------

/** Known messages with [incoming] in: a known id is replaced (its proposals may have moved on). */
function mergeMessages(known: ChatMessage[], incoming: ChatMessage[]): ChatMessage[] {
  if (incoming.length === 0) return known;
  const byId = new Map(incoming.map((m) => [m.id, m]));
  const kept = known.map((m) => byId.get(m.id) ?? m);
  const ids = new Set(known.map((m) => m.id));
  const added = incoming.filter((m) => !ids.has(m.id));
  return [...kept, ...added].sort((a, b) => a.createdAt.getTime() - b.createdAt.getTime());
}

/** Messages of one author this close together read as one group. */
const groupGapMs = 10 * 60_000;

export type ThreadRow =
  | { kind: 'day'; key: string; label: string }
  | { kind: 'board'; key: string; message: ChatMessage }
  | { kind: 'group'; key: string; author: 'person' | 'agent'; messages: ChatMessage[] };

/** The thread as it reads: a separator per day, board lines alone, runs of one author grouped. */
export function threadRows(messages: ChatMessage[], now: Date = new Date()): ThreadRow[] {
  const rows: ThreadRow[] = [];
  let day: string | null = null;
  for (const m of messages) {
    const d = m.createdAt.toDateString();
    if (d !== day) {
      day = d;
      rows.push({ kind: 'day', key: `day-${d}`, label: formatDay(m.createdAt, now) });
    }
    if (m.author === 'board') {
      rows.push({ kind: 'board', key: m.id, message: m });
      continue;
    }
    const author = m.author === 'person' ? 'person' : 'agent';
    const last = rows[rows.length - 1];
    const previous = last?.kind === 'group' ? last.messages[last.messages.length - 1] : undefined;
    if (
      last?.kind === 'group' &&
      last.author === author &&
      previous != null &&
      m.createdAt.getTime() - previous.createdAt.getTime() < groupGapMs
    ) {
      last.messages.push(m);
    } else {
      rows.push({ kind: 'group', key: m.id, author, messages: [m] });
    }
  }
  return rows;
}

/** Within this many pixels of the bottom the thread follows new messages. */
const stickPx = 80;

function ChatConversation({ orgKey, chatId, list }: { orgKey: string; chatId: string; list: ChatList }) {
  const session = useSession();
  const queries = useQueryClient();
  const navigate = useNavigate();
  const location = useLocation();
  // A chat just created from `/chat` arrives with its first message.
  const [seed] = useState(() => {
    const sent = (location.state as ChatLocationState | null)?.sent;
    return sent ? [sent] : null;
  });
  const [messages, setMessages] = useState<ChatMessage[]>(seed ?? []);
  const [assistant, setAssistant] = useState<ChatAssistantStatus | null>(seed ? { state: 'queued', detail: null } : null);
  const [loaded, setLoaded] = useState(seed != null);
  const [loadError, setLoadError] = useState<unknown>(null);
  const [sending, setSending] = useState(false);
  const [input, setInput] = useState('');
  const [refusal, setRefusal] = useState<string | null>(null);
  const [announce, setAnnounce] = useState('');
  const [unseen, setUnseen] = useState(false);
  const last = useRef<string | null>(null);
  // The next read is from the start: the first one, and after a waited read said `changed`.
  const reread = useRef(true);
  const thread = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  // Assistant messages there when the chat opened, and those read out since.
  const announced = useRef<Set<string> | null>(null);
  const wasClosed = useRef(false);
  const chat = list.chats.find((c) => c.id === chatId) ?? null;
  const actions = useChatActions(orgKey, chatId);

  // The conversation is keyed by its chat: another chat gets a new one.
  useEffect(() => {
    const abort = new AbortController();
    const signal = abort.signal;
    void (async () => {
      let wait = 0;
      while (!signal.aborted) {
        // A read from the start waits for nothing.
        const full = reread.current;
        reread.current = false;
        try {
          const page = await session.request((api) =>
            api.chatMessages(chatId, full ? null : last.current, full ? 0 : wait, signal),
          );
          if (signal.aborted) return;
          // What the first read finds is there on opening: it is not read out.
          announced.current ??= new Set(page.messages.filter((m) => m.author === 'assistant').map((m) => m.id));
          setMessages((known) => mergeMessages(known, page.messages));
          const newest = page.messages[page.messages.length - 1];
          if (newest) last.current = newest.id;
          setAssistant(page.assistant);
          setLoaded(true);
          setLoadError(null);
          // An answer or a board line may have spent money, ended a turn or named the chat.
          if (!full && page.messages.some((m) => m.author !== 'person')) {
            void queries.invalidateQueries({ queryKey: chatsKey(orgKey) });
          }
          // Only a waited read's `changed` reads again, so a full read cannot loop.
          if (!full && page.changed) reread.current = true;
          wait = chatWaitSeconds;
        } catch (e) {
          if (signal.aborted || isAbort(e)) return;
          if (e instanceof ApiError && e.isUnauthenticated) return;
          if (e instanceof ApiError && e.status === 404) {
            setLoadError(e);
            return;
          }
          await pause(3000, signal);
        }
      }
    })();
    return () => abort.abort();
  }, [session, chatId, orgKey, queries]);

  // New assistant messages are read out once; those there on opening are not.
  useEffect(() => {
    const seen = announced.current;
    if (seen == null) return;
    const fresh = messages.filter((m) => m.author === 'assistant' && !seen.has(m.id));
    for (const m of fresh) seen.add(m.id);
    const newest = fresh[fresh.length - 1];
    if (newest) setAnnounce(`Assistant: ${stripMarkdown(newest.body).slice(0, 400)}`);
  }, [messages]);

  // The thread opens at its newest message and follows new ones, unless the person scrolled up.
  const turnState = assistant?.state ?? null;
  useLayoutEffect(() => {
    const el = thread.current;
    if (!el || !loaded) return;
    if (stick.current) el.scrollTop = el.scrollHeight;
    setUnseen(!stick.current);
  }, [messages, turnState, loaded]);

  const onScroll = () => {
    const el = thread.current;
    if (!el) return;
    stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < stickPx;
    if (stick.current) setUnseen(false);
  };

  const toNewest = () => {
    const el = thread.current;
    if (!el) return;
    stick.current = true;
    el.scrollTo({ top: el.scrollHeight, behavior: 'smooth' });
    setUnseen(false);
  };

  const reason = composerReason(assistant, list, chat);
  const usage = chat ? chatUsageText(chat, list.limits) : null;

  // The box comes back when the turn ends: the cursor goes back into it.
  const closed = reason != null;
  useEffect(() => {
    if (closed) {
      wasClosed.current = true;
      return;
    }
    if (wasClosed.current && document.activeElement === document.body) inputRef.current?.focus({ preventScroll: true });
    wasClosed.current = false;
  }, [closed]);

  const send = async () => {
    const text = input.trim();
    if (!text || sending || reason) return;
    setSending(true);
    setRefusal(null);
    try {
      const message = await session.request((api) => api.sendChatMessage(chatId, text));
      stick.current = true;
      setMessages((known) => mergeMessages(known, [message]));
      setAssistant({ state: 'queued', detail: null });
      setInput('');
      void queries.invalidateQueries({ queryKey: chatsKey(orgKey) });
    } catch (e) {
      if (e instanceof ApiError && (e.status === 409 || e.status === 422)) {
        // 409: a turn runs already; 422: a cap (the board also writes it as a line).
        setRefusal(e.message);
        if (e.status === 409) setAssistant((a) => (a && isChatTurnOpen(a) ? a : { state: 'queued', detail: null }));
        void queries.invalidateQueries({ queryKey: chatsKey(orgKey) });
      } else {
        setRefusal(e instanceof Error ? e.message : String(e));
      }
    } finally {
      setSending(false);
    }
  };

  const decided = (messageId: string, p: ChatProposal) => {
    setMessages((known) =>
      known.map((m) =>
        m.id === messageId ? { ...m, proposals: m.proposals.map((q) => (q.id === p.id ? p : q)) } : m,
      ),
    );
  };

  if (loadError != null) {
    return (
      <EmptyState icon={MessageSquare} title="This chat is gone" text="It was deleted, or it is not yours." testId="chat.gone" />
    );
  }

  return (
    <div className="chat-conversation" data-testid="chat.conversation">
      <div className="chat-conversation-head">
        <span className="chat-back">
          <IconButton icon={ArrowLeft} label="Chats" onClick={() => navigate('/chat')} testId="chat.back" />
        </span>
        <h2 className="ellipsis" data-testid="chat.title">
          {chat ? chatTitle(chat) : 'New chat'}
        </h2>
        {usage && (
          <span className="chat-usage tiny muted" data-testid="chat.usage">
            {usage}
          </span>
        )}
        {chat && <ChatMenu chat={chat} actions={actions} at="head." />}
      </div>
      <div className="chat-thread" ref={thread} onScroll={onScroll} tabIndex={0} role="region" aria-label="Messages">
        <div className="chat-thread-inner">
          {!loaded ? (
            <div className="centered-row">
              <Spinner />
            </div>
          ) : messages.length === 0 ? (
            <p className="muted small chat-empty">
              Ask about an item's state, look for what is filed already, or have it file something for you.
            </p>
          ) : (
            threadRows(messages).map((row) => {
              switch (row.kind) {
                case 'day':
                  return (
                    <div key={row.key} className="chat-day" role="separator" aria-label={row.label}>
                      <span>{row.label}</span>
                    </div>
                  );
                case 'board':
                  return <BoardLine key={row.key} message={row.message} orgKey={orgKey} />;
                case 'group':
                  return (
                    <div key={row.key} className={`chat-group ${row.author}`}>
                      {row.author === 'agent' && (
                        <div className="chat-group-head tiny">
                          <Bot size={14} aria-hidden /> Assistant
                        </div>
                      )}
                      {row.messages.map((m) => (
                        <ChatBubble
                          key={m.id}
                          chatId={chatId}
                          orgKey={orgKey}
                          message={m}
                          kind={row.author}
                          onDecided={(p) => decided(m.id, p)}
                        />
                      ))}
                    </div>
                  );
              }
            })
          )}
          {assistant && <ChatAssistantLine assistant={assistant} />}
        </div>
      </div>
      {unseen && (
        <button type="button" className="chip chat-newest" onClick={toNewest} data-testid="chat.newest">
          <ArrowDown size={16} aria-hidden /> Newest
        </button>
      )}
      <div className="visually-hidden" aria-live="polite" data-testid="chat.live">
        {announce}
      </div>
      <Composer
        value={input}
        onChange={setInput}
        onSend={() => void send()}
        sending={sending}
        reason={reason}
        refusal={refusal}
        inputRef={inputRef}
        placeholder="Reply"
      />
    </div>
  );
}

/** `claude-haiku-5-5 · low · $0.0123`: what an assistant line ran on and cost; empty for a reporter's. */
export function chatMessageCost(m: ChatMessage): string {
  return [m.model, m.effort, m.costUsdMicros != null ? formatUsd(m.costUsdMicros) : null].filter(Boolean).join(' · ');
}

function ChatBubble({
  chatId,
  orgKey,
  message,
  kind,
  onDecided,
}: {
  chatId: string;
  orgKey: string;
  message: ChatMessage;
  kind: 'person' | 'agent';
  onDecided: (p: ChatProposal) => void;
}) {
  const cost = message.author === 'assistant' ? chatMessageCost(message) : '';
  const proposals = message.proposals.length > 0;
  return (
    <div
      className={`bubble ${kind} chat-bubble${proposals ? ' has-proposals' : ''}`}
      title={formatTime(message.createdAt)}
      data-testid={`chat.message.${message.id}`}
    >
      {message.body.trim() && <MarkdownText text={message.body} orgKey={orgKey} />}
      {proposals && (
        <div className="chat-proposals">
          {message.proposals.map((p) => (
            <ProposalCard key={p.id} chatId={chatId} orgKey={orgKey} proposal={p} onDecided={onDecided} />
          ))}
        </div>
      )}
      {cost && (
        <div className="chat-cost tiny" data-testid={`chat.cost.${message.id}`}>
          {cost}
        </div>
      )}
      <time className="chat-time tiny" dateTime={message.createdAt.toISOString()}>
        {formatClock(message.createdAt)}
      </time>
    </div>
  );
}

/** The board's own note (a refusal, a confirmed proposal's result): a slim centred line. */
function BoardLine({ message, orgKey }: { message: ChatMessage; orgKey: string }) {
  return (
    <div className="chat-system board" title={formatTime(message.createdAt)} data-testid={`chat.message.${message.id}`}>
      <Info size={14} aria-hidden />
      <MarkdownText text={message.body} orgKey={orgKey} />
    </div>
  );
}

// ---- Proposals ---------------------------------------------------------------------------

const proposalTones: Record<string, Tone> = {
  confirmed: 'primary',
  failed: 'error',
};

const proposalStatusLabel = (status: string): string =>
  status === 'confirmed' ? 'Done' : status === 'failed' ? 'Failed' : humanize(status);

function actionIcon(action: ChatAction): LucideIcon {
  switch (action.kind) {
    case 'file_item':
      return kindIcon(action.itemKind);
    case 'say':
      return MessageSquareText;
    case 'move':
      return MoveRight;
    case 'priority':
      return Flag;
    case 'labels':
      return Tags;
    case 'follow_up':
      return CornerDownRight;
    case 'unknown':
      return CircleAlert;
  }
}

/** A card's headline: what kind of write it is, short ("Move", "File a bug in Main"). */
export function proposalHeadline(action: ChatAction, projectName: (slug: string) => string = (s) => s): string {
  switch (action.kind) {
    case 'file_item':
      return `File a ${action.itemKind || 'item'} in ${projectName(action.project)}`;
    case 'say':
      return 'Write in the conversation';
    case 'move':
      return 'Move';
    case 'priority':
      return 'Set the priority';
    case 'labels':
      return 'Change the labels';
    case 'follow_up':
      return 'File a follow-up';
    case 'unknown':
      return `An action this app does not know (${action.name || 'no kind'})`;
  }
}

/** An item's key as a chip linking to its page. */
function KeyChip({ itemKey, testId }: { itemKey: string; testId?: string }) {
  return (
    <Link className="key-chip" to={`/items/${encodeURIComponent(itemKey)}`} data-testid={testId}>
      {itemKey}
    </Link>
  );
}

/** Text a card carries (a message, a new item's body): a few lines until opened. */
function Preview({ text, orgKey, testId }: { text: string; orgKey: string; testId?: string }) {
  const [open, setOpen] = useState(false);
  const long = text.length > 180 || text.split('\n').length > 3;
  return (
    <div className={`chat-preview${long && !open ? ' clamped' : ''}`} data-testid={testId}>
      <MarkdownText text={text} orgKey={orgKey} />
      {long && (
        <button
          type="button"
          className="btn text chat-preview-toggle"
          aria-expanded={open}
          onClick={() => setOpen((o) => !o)}
        >
          {open ? 'Show less' : 'Show all'}
        </button>
      )}
    </div>
  );
}

/** A move's, priority's or labels' change: before → after; labels as +added −removed. */
function ChangeLine({ proposal: p }: { proposal: ChatProposal }) {
  const change = chatProposalChange(p);
  if (!change) return null;
  const a = p.action;
  let body: ReactNode;
  if (change.kind === 'labels') {
    body = (
      <>
        {change.add.map((l) => (
          <Tag key={`+${l}`} tone="primary">
            +{l}
          </Tag>
        ))}
        {change.remove.map((l) => (
          <Tag key={`-${l}`} tone="error">
            {'−'}
            {l}
          </Tag>
        ))}
        {change.add.length + change.remove.length === 0 && <span className="muted">no change</span>}
      </>
    );
  } else {
    const from = a.kind === 'priority' ? p.before?.priority : null;
    body = (
      <>
        {change.from && (
          <span className="chat-change-from">
            {from && <PriorityIcon priority={from} size={14} />}
            {change.from}
          </span>
        )}
        <ArrowRight size={14} aria-hidden className="muted" />
        <span className="chat-change-to">
          {a.kind === 'priority' && <PriorityIcon priority={a.priority} size={14} />}
          {change.to}
        </span>
      </>
    );
  }
  return (
    <div className="chat-change small" title={chatChangeText(change)} data-testid={`chat.proposal.${p.id}.change`}>
      {body}
    </div>
  );
}

/** One proposed write: what it does, Confirm and Reject while it waits, then its outcome. */
export function ProposalCard({
  chatId,
  orgKey,
  proposal: p,
  onDecided,
}: {
  chatId: string;
  orgKey: string;
  proposal: ChatProposal;
  onDecided: (p: ChatProposal) => void;
}) {
  const session = useSession();
  const toast = useToast();
  const showError = useShowError();
  const projects = useProjects(session.org?.key);
  const [busy, setBusy] = useState(false);
  const projectName = (slug: string) => projects.data?.find((x) => x.slug === slug)?.name ?? slug;
  const open = isOpenProposal(p);
  const status = p.status === 'proposed' && !open ? 'expired' : p.status;
  const a = p.action;
  const target = chatActionItem(a);

  const decide = async (confirm: boolean) => {
    setBusy(true);
    try {
      const next = await session.request((api) =>
        confirm ? api.confirmChatProposal(chatId, p.id) : api.rejectChatProposal(chatId, p.id),
      );
      onDecided(next);
      if (next.status === 'failed') toast(next.result ?? 'The board refused it.');
    } catch (e) {
      await showError(e);
    } finally {
      setBusy(false);
    }
  };

  const title = a.kind === 'file_item' || a.kind === 'follow_up' ? a.title : null;
  const text = a.kind === 'file_item' || a.kind === 'say' || a.kind === 'follow_up' ? a.body.trim() : '';

  return (
    <div
      className={`chat-proposal ${status}`}
      role="group"
      aria-label={describeChatAction(a, projectName)}
      data-testid={`chat.proposal.${p.id}`}
    >
      <div className="chat-proposal-head">
        <span className="chat-proposal-icon" aria-hidden>
          <IconOf icon={actionIcon(a)} size={16} />
        </span>
        <div className="chat-proposal-what">
          <span className="strong" data-testid={`chat.proposal.${p.id}.action`}>
            {proposalHeadline(a, projectName)}
          </span>
          {target && (
            <span className="chat-proposal-target">
              <KeyChip itemKey={target} testId={`chat.proposal.${p.id}.target`} />
              {p.itemTitle && <span className="ellipsis">{p.itemTitle}</span>}
            </span>
          )}
        </div>
        {status !== 'proposed' && (
          <Tag tone={proposalTones[status] ?? 'muted'} testId={`chat.proposal.${p.id}.status`}>
            {proposalStatusLabel(status)}
          </Tag>
        )}
      </div>
      <ChangeLine proposal={p} />
      {title && <div className="chat-proposal-title">{title}</div>}
      {text && <Preview text={text} orgKey={orgKey} testId={`chat.proposal.${p.id}.text`} />}
      {status === 'proposed' ? (
        <div className="chat-proposal-actions">
          <button
            type="button"
            className="btn filled"
            disabled={busy}
            onClick={() => void decide(true)}
            data-testid={`chat.proposal.${p.id}.confirm`}
          >
            <Check size={16} aria-hidden /> Confirm
          </button>
          <button
            type="button"
            className="btn outlined"
            disabled={busy}
            onClick={() => void decide(false)}
            data-testid={`chat.proposal.${p.id}.reject`}
          >
            <X size={16} aria-hidden /> Reject
          </button>
          {p.expiresAt && (
            <span
              className="muted tiny chat-proposal-expiry"
              title={formatTime(p.expiresAt)}
              data-testid={`chat.proposal.${p.id}.expiry`}
            >
              expires {formatUntil(p.expiresAt)}
            </span>
          )}
        </div>
      ) : (
        // A change to the item the card names already says enough with its pill.
        ((p.result && p.result !== p.item) || (p.item && p.item !== target)) && (
          <div
            className={`small chat-proposal-result${status === 'failed' ? ' error-text' : ''}`}
            data-testid={`chat.proposal.${p.id}.result`}
          >
            {p.result && p.result !== p.item && <span>{p.result} </span>}
            {p.item && p.item !== target && <KeyChip itemKey={p.item} testId={`chat.proposal.${p.id}.item`} />}
          </div>
        )
      )}
    </div>
  );
}

/** While a turn waits or works: the assistant's bubble with moving dots and what it is doing. */
export function ChatAssistantLine({ assistant }: { assistant: ChatAssistantStatus }) {
  const detail = assistant.detail ? ` ${assistant.detail}` : '';
  switch (assistant.state) {
    case 'queued':
    case 'working':
      return (
        <div className="chat-group agent">
          <div className="bubble agent chat-working" data-testid={`chat.assistant.${assistant.state}`}>
            <span className="chat-dots" aria-hidden>
              <i />
              <i />
              <i />
            </span>
            <span className="muted small">
              {assistant.state === 'queued' ? 'Waiting for a runner…' : 'Reading the board…'}
              {detail}
            </span>
          </div>
        </div>
      );
    case 'offline':
      return (
        <div className="chat-group agent">
          <div className="bubble agent chat-working warning" role="status" data-testid="chat.assistant.offline">
            <CloudOff size={16} aria-hidden />
            <span className="small">
              No runner that takes chat turns is online. Your message waits; if none comes, the chat says so.{detail}
            </span>
          </div>
        </div>
      );
    case 'failed':
      return (
        <div className="chat-system failed" data-testid="chat.assistant.failed">
          <CircleAlert size={14} aria-hidden />
          <span>The assistant could not answer this time.{detail}</span>
        </div>
      );
    default:
      return null;
  }
}
