import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  chatChangeText,
  chatProposalChange,
  decodeChat,
  decodeChatAction,
  decodeChatList,
  decodeMemberChatLimits,
  isChatFull,
  microsToUsdText,
  usdToMicros,
  decodeChatMessage,
  decodeChatProposal,
  describeChatAction,
} from '../../api/models';
import { formatDay, formatShortAge, formatUntil } from '../../shared/lib/format';
import { FakeBoard, hangs, Reply, type Recorded } from '../../test/fake-board';
import { projectJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { chatFullText, chatUsageText, groupChats, proposalHeadline, stripMarkdown, threadRows } from './chat';
import { memberLimitsSummary } from './chat-settings';

afterEach(() => cleanup());

const today = { spent_usd_micros: 120_000, cap_usd_micros: 1_000_000, resets_at: '2026-10-30T00:00:00Z' };

const chatJson = (id = 'c-1', title: string | null = 'Refund questions', over: Record<string, unknown> = {}) => ({
  id,
  org: 'SB',
  title,
  created_at: '2026-10-29T09:00:00Z',
  updated_at: '2026-10-29T09:30:00Z',
  last_message: null,
  ...over,
});

const limits = { max_messages_per_chat: 30, max_usd_micros_per_chat: 2_000_000 };

const listJson = (chats: unknown[] = [chatJson()], allowed = true, over: Record<string, unknown> = {}) => ({
  chats,
  allowed,
  today,
  limits,
  ...over,
});

const messageJson = (id: string, author: string, body: string, over: Record<string, unknown> = {}) => ({
  id,
  author,
  body,
  created_at: `2026-10-29T09:${id.padStart(2, '0').slice(-2)}:00Z`,
  model: null,
  effort: null,
  cost_usd_micros: null,
  proposals: [],
  ...over,
});

const proposalJson = (id: string, action: Record<string, unknown>, over: Record<string, unknown> = {}) => ({
  id,
  action,
  status: 'proposed',
  result: null,
  item: null,
  decided_at: null,
  expires_at: '2999-01-01T00:00:00Z',
  ...over,
});

/** The chat's long poll: the first read answers [page], waited reads hang. */
const poll = (page: () => unknown) => (r: Recorded) => (r.query.has('wait') ? hangs : page());

const pageJson = (messages: unknown[], state = 'idle', detail: string | null = null) => ({
  messages,
  assistant: { state, detail },
  changed: false,
  updated_at: '2026-10-29T09:30:00Z',
});

const itemsBoard = () => new FakeBoard().on('GET /orgs/SB/projects', [projectJson()]).on('GET /orgs/SB/items', []);

describe('proposal wording', () => {
  const said = (action: Record<string, unknown>) =>
    describeChatAction(decodeChatAction(action), (slug) => (slug === 'main' ? 'Main' : slug));

  it('describes every action kind in words', () => {
    expect(said({ kind: 'file_item', project: 'main', item_kind: 'bug', title: 'Refund total wrong', body: 'x' })).toBe(
      'File a bug in project Main: Refund total wrong',
    );
    expect(said({ kind: 'say', item: 'SB-4', body: 'Any news?' })).toBe("Write in SB-4's conversation");
    expect(said({ kind: 'move', item: 'SB-12', to: 'test' })).toBe('Move SB-12 to Test');
    expect(said({ kind: 'priority', item: 'SB-12', priority: 'urgent' })).toBe("Set SB-12's priority to Urgent");
    expect(said({ kind: 'labels', item: 'SB-12', add: ['money', 'refunds'], remove: ['triage'] })).toBe(
      "Change SB-12's labels: add money, refunds; remove triage",
    );
    expect(said({ kind: 'labels', item: 'SB-12', add: [], remove: ['triage'] })).toBe("Change SB-12's labels: remove triage");
    expect(said({ kind: 'follow_up', item: 'SB-3', title: 'Still off by a cent', body: 'x' })).toBe(
      'File a follow-up of SB-3: Still off by a cent',
    );
    expect(said({ kind: 'archive', item: 'SB-3' })).toBe('An action this app does not know (archive)');
  });
});

describe('the chat menu entry', () => {
  it('is hidden when the org has no chat (404)', async () => {
    const board = itemsBoard().on(
      'GET /orgs/SB/chats',
      new Reply(404, { error: 'not_found', message: 'no chat', details: [] }),
    );
    await renderApp(board, '/');
    expect(await screen.findByTestId('nav.items')).toBeInTheDocument();
    await waitFor(() => expect(board.sent('GET /orgs/SB/chats')).toHaveLength(1));
    expect(screen.queryByTestId('nav.chat')).toBeNull();
  });

  it('shows for staff, and gives a reporter a rail with items and chat', async () => {
    const board = itemsBoard().on('GET /orgs/SB/chats', listJson([]));
    await renderApp(board, '/');
    expect(await screen.findByTestId('nav.chat')).toHaveAttribute('href', '#/chat');
    cleanup();

    const reporter = itemsBoard().on('GET /orgs/SB/chats', listJson([]));
    await renderApp(reporter, '/', 'reporter');
    expect(await screen.findByTestId('nav.chat')).toBeInTheDocument();
    expect(screen.getByTestId('nav.items')).toBeInTheDocument();
    expect(screen.queryByTestId('nav.insights')).toBeNull();
  });
});

describe('proposal cards', () => {
  const change = (action: Record<string, unknown>, before: unknown = null) => {
    const c = chatProposalChange(decodeChatProposal(proposalJson('p', action, { before })));
    return c && chatChangeText(c);
  };

  it('shows a move, a priority and labels as before → after', () => {
    expect(change({ kind: 'move', item: 'SB-12', to: 'test' }, { state: 'build' })).toBe('Build → Test');
    expect(change({ kind: 'move', item: 'SB-12', to: 'test' })).toBe('→ Test');
    expect(change({ kind: 'priority', item: 'SB-12', priority: 'high' }, { priority: 'normal' })).toBe('Normal → High');
    expect(change({ kind: 'labels', item: 'SB-12', add: ['money', 'refunds'], remove: ['triage'] }, { labels: ['triage'] })).toBe(
      '+money +refunds −triage',
    );
    expect(change({ kind: 'say', item: 'SB-4', body: 'Any news?' })).toBeNull();
    expect(change({ kind: 'file_item', project: 'main', item_kind: 'bug', title: 'x', body: 'y' })).toBeNull();
    expect(change({ kind: 'follow_up', item: 'SB-3', title: 'x', body: 'y' })).toBeNull();
  });

  it('heads each kind in a few words', () => {
    const head = (action: Record<string, unknown>) =>
      proposalHeadline(decodeChatAction(action), (slug) => (slug === 'main' ? 'Main' : slug));
    expect(head({ kind: 'file_item', project: 'main', item_kind: 'bug', title: 't', body: 'b' })).toBe('File a bug in Main');
    expect(head({ kind: 'say', item: 'SB-4', body: 'b' })).toBe('Write in the conversation');
    expect(head({ kind: 'move', item: 'SB-4', to: 'test' })).toBe('Move');
    expect(head({ kind: 'priority', item: 'SB-4', priority: 'low' })).toBe('Set the priority');
    expect(head({ kind: 'labels', item: 'SB-4', add: [], remove: [] })).toBe('Change the labels');
    expect(head({ kind: 'follow_up', item: 'SB-4', title: 't', body: 'b' })).toBe('File a follow-up');
  });

  it('reads the item title and before value off the wire', () => {
    const p = decodeChatProposal(
      proposalJson('p', { kind: 'labels', item: 'SB-1', add: ['a'], remove: [] }, { item_title: 'Refunds', before: { labels: ['b'] } }),
    );
    expect(p.itemTitle).toBe('Refunds');
    expect(p.before).toEqual({ state: null, priority: null, labels: ['b'] });
    expect(decodeChatProposal(proposalJson('q', { kind: 'say', item: 'SB-1', body: 'x' })).before).toBeNull();
  });
});

describe('the thread and the list, as text', () => {
  const now = new Date(2026, 9, 29, 15, 0);
  const at = (d: number, h: number, m = 0) => new Date(2026, 9, d, h, m);
  const msg = (id: string, author: string, t: Date) => decodeChatMessage(messageJson(id, author, `m${id}`, { created_at: t.toISOString() }));

  it('separates days and groups one author’s run', () => {
    const rows = threadRows(
      [
        msg('1', 'person', at(28, 9)),
        msg('2', 'assistant', at(28, 9, 1)),
        msg('3', 'assistant', at(28, 9, 2)),
        msg('4', 'board', at(28, 9, 3)),
        msg('5', 'assistant', at(28, 9, 4)),
        msg('6', 'person', at(29, 10)),
        msg('7', 'person', at(29, 10, 30)),
      ],
      now,
    );
    expect(rows.map((r) => (r.kind === 'group' ? `${r.author}:${r.messages.map((m) => m.id).join(',')}` : r.kind === 'day' ? r.label : 'board'))).toEqual([
      'Yesterday',
      'person:1',
      'agent:2,3',
      'board',
      'agent:5',
      'Today',
      'person:6',
      'person:7',
    ]);
  });

  it('names days, ages and expiries shortly', () => {
    expect(formatDay(at(29, 8), now)).toBe('Today');
    expect(formatDay(at(28, 8), now)).toBe('Yesterday');
    expect(formatDay(at(20, 8), now)).toBe('Tue 20 Oct');
    expect(formatDay(new Date(2025, 0, 2), now)).toBe('2 Jan 2025');
    expect(formatUntil(new Date(now.getTime() + 23 * 3_600_000 + 60_000), now)).toBe('in 23 h');
    expect(formatUntil(new Date(now.getTime() + 5 * 60_000), now)).toBe('in 5 min');
    expect(formatUntil(new Date(now.getTime() - 1), now)).toBe('now');
    expect(formatShortAge(at(29, 14, 55), now)).toBe('5 min');
    expect(formatShortAge(at(28, 14), now)).toBe('Yesterday');
  });

  it('groups the list by day and strips Markdown from a preview', () => {
    const chat = (id: string, t: Date) => decodeChat(chatJson(id, 'x', { updated_at: t.toISOString() }));
    expect(groupChats([chat('a', at(29, 9)), chat('b', at(28, 9)), chat('c', at(2, 9))], now).map((g) => `${g.label}:${g.chats.length}`)).toEqual([
      'Today:1',
      'Yesterday:1',
      'Earlier:1',
    ]);
    expect(stripMarkdown('**SB-4** is in `test`.\n\n- see [the PR](https://x.test/1)\n- _soon_')).toBe('SB-4 is in test. see the PR soon');
  });
});

describe('the chat page', () => {
  it('starts a chat by typing: the first send creates it and posts the message', async () => {
    let chats: Record<string, unknown>[] = [
      chatJson('c-1', 'Refund questions', { last_message: messageJson('5', 'assistant', '**SB-4** is in `test`') }),
      chatJson('c-2', null, { last_message: messageJson('6', 'person', 'Where is SB-4 at the moment, and why?') }),
      chatJson('c-empty', null),
    ];
    const board = new FakeBoard()
      .on('GET /orgs/SB/chats', () => listJson(chats))
      .on('POST /orgs/SB/chats', () => chatJson('c-3', null))
      .on('POST /chats/c-3/messages', (r: Recorded) => {
        const sent = messageJson('9', 'person', (r.body as { body: string }).body);
        chats = [chatJson('c-3', null, { last_message: sent }), ...chats];
        return sent;
      })
      .on('GET /chats/c-3/messages', poll(() => pageJson([messageJson('9', 'person', "What's the state of my items?")], 'queued')));
    const { user } = await renderApp(board, '/chat');
    expect(await screen.findByTestId('chat.start')).toBeInTheDocument();
    // Titles: the chat's own, else "New chat", never the first question; an empty chat is left out.
    expect(screen.getByTestId('chat.row.c-1.title')).toHaveTextContent('Refund questions');
    expect(screen.getByTestId('chat.row.c-1.preview')).toHaveTextContent('SB-4 is in test');
    expect(screen.getByTestId('chat.row.c-2.title')).toHaveTextContent(/^New chat$/);
    expect(screen.getByTestId('chat.row.c-2.preview')).toHaveTextContent('You: Where is SB-4 at the moment, and why?');
    expect(screen.queryByTestId('chat.row.c-empty')).toBeNull();
    expect(screen.getByTestId('chat.today')).toHaveTextContent(/^Today \$0\.12 of \$1\.00$/);
    expect(screen.getByTestId('chat.today')).toHaveAttribute('title', expect.stringContaining('Resets'));

    // "New chat" only opens this view; nothing is created until the first send.
    await user.click(screen.getByTestId('chat.new'));
    expect(screen.getByTestId('chat.start')).toBeInTheDocument();
    expect(board.sent('POST /orgs/SB/chats')).toHaveLength(0);

    expect(screen.getByTestId('chat.starter.1')).toHaveTextContent('Is anything filed about …?');
    await user.click(screen.getByTestId('chat.starter.1'));
    expect(screen.getByTestId('chat.input')).toHaveValue('Is anything filed about ');
    await user.click(screen.getByTestId('chat.starter.0'));
    expect(screen.getByTestId('chat.input')).toHaveValue("What's the state of my items?");
    expect(board.sent('POST /orgs/SB/chats')).toHaveLength(0);

    await user.type(screen.getByTestId('chat.input'), '{Enter}');
    await waitFor(() => expect(board.sent('POST /chats/c-3/messages')[0]?.body).toEqual({ body: "What's the state of my items?" }));
    expect(board.sent('POST /orgs/SB/chats')).toHaveLength(1);
    expect(board.sent('POST /orgs/SB/chats')[0]?.body).toEqual({});
    expect(await screen.findByTestId('chat.conversation')).toBeInTheDocument();
    expect(window.location.hash).toBe('#/chat/c-3');
    expect(screen.getByTestId('chat.message.9')).toHaveTextContent("What's the state of my items?");
    expect(screen.getByTestId('chat.title')).toHaveTextContent('New chat');
    expect(await screen.findByTestId('chat.row.c-3')).toBeInTheDocument();
    expect(screen.getByTestId('chat.composer.reason')).toHaveTextContent('The assistant is answering…');
  });

  it('closes the start view when today’s limit is reached, with when it resets', async () => {
    const board = new FakeBoard().on('GET /orgs/SB/chats', {
      chats: [],
      allowed: false,
      today: { spent_usd_micros: 1_000_000, cap_usd_micros: 1_000_000, resets_at: '2026-10-30T00:00:00Z' },
    });
    await renderApp(board, '/chat');
    expect(await screen.findByTestId('chat.composer.reason')).toHaveTextContent(/Today's limit is reached; it resets (at|tomorrow at|on) /);
    expect(screen.queryByTestId('chat.input')).toBeNull();
    expect(screen.queryByTestId('chat.starter.0')).toBeNull();
    expect(screen.getByTestId('chat.send')).toBeDisabled();
  });

  it('renames and deletes a chat from its menu', async () => {
    let chats = [
      chatJson('c-1', 'Refund questions', { last_message: messageJson('1', 'person', 'Hi') }),
      chatJson('c-2', null, { last_message: messageJson('2', 'person', 'Hello') }),
    ];
    const board = new FakeBoard()
      .on('GET /orgs/SB/chats', () => listJson(chats))
      .on('PATCH /chats/c-1', (r: Recorded) => {
        chats = chats.map((c) => (c.id === 'c-1' ? { ...c, title: (r.body as { title: string }).title } : c));
        return chats.find((c) => c.id === 'c-1');
      })
      .on('DELETE /chats/c-2', () => {
        chats = chats.filter((c) => c.id !== 'c-2');
        return new Reply(204);
      });
    const { user } = await renderApp(board, '/chat');
    await user.click(await screen.findByTestId('chat.menu.c-1'));
    await user.click(screen.getByTestId('chat.rename.c-1'));
    const title = screen.getByTestId('form.title');
    await user.clear(title);
    await user.type(title, 'Refunds in October');
    await user.click(screen.getByTestId('form.submit'));
    await waitFor(() => expect(board.sent('PATCH /chats/c-1')[0]?.body).toEqual({ title: 'Refunds in October' }));
    expect(await screen.findByText('Refunds in October')).toBeInTheDocument();

    await user.click(screen.getByTestId('chat.menu.c-2'));
    await user.click(screen.getByTestId('chat.delete.c-2'));
    await user.click(screen.getByTestId('chat.delete.confirm'));
    await waitFor(() => expect(board.sent('DELETE /chats/c-2')).toHaveLength(1));
    await waitFor(() => expect(screen.queryByTestId('chat.row.c-2')).toBeNull());
  });

  it('shows the messages, the cost only when known, board lines, linked keys, and confirms a proposal', async () => {
    const fileIt = proposalJson('p-1', {
      kind: 'file_item',
      project: 'main',
      item_kind: 'bug',
      title: 'Refund total wrong',
      body: 'The refund note total is off by a cent, as in SB-7.',
    });
    const moveIt = proposalJson(
      'p-2',
      { kind: 'move', item: 'SB-12', to: 'test' },
      { status: 'expired', item_title: 'Refund rounding', before: { state: 'build' } },
    );
    const raise = proposalJson(
      'p-3',
      { kind: 'priority', item: 'SB-12', priority: 'high' },
      { item_title: 'Refund rounding', before: { priority: 'normal' }, expires_at: new Date(Date.now() + 23.5 * 3_600_000).toISOString() },
    );
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/chats', listJson())
      .on(
        'GET /chats/c-1/messages',
        poll(() =>
          pageJson([
            messageJson('1', 'person', 'File the refund bug for me'),
            messageJson('2', 'assistant', 'Here is what I would file. It looks like **SB-12** and SB-12.3, not `SB-5` or XSB-1.', {
              model: 'claude-haiku-5-5',
              effort: 'low',
              cost_usd_micros: 12_345,
              proposals: [fileIt, moveIt, raise],
            }),
            messageJson('3', 'assistant', 'A reporter sees no cost.'),
            messageJson('4', 'board', "Today's chat budget is spent."),
          ]),
        ),
      )
      .on('POST /chats/c-1/proposals/p-1/confirm', { ...fileIt, status: 'confirmed', result: 'SB-40', item: 'SB-40' });
    const { user } = await renderApp(board, '/chat/c-1');
    const answer = await screen.findByTestId('chat.message.2');
    expect(answer).toHaveTextContent('Here is what I would file.');
    expect(screen.getByTestId('chat.title')).toHaveTextContent('Refund questions');
    expect(screen.getByTestId('chat.cost.2')).toHaveTextContent('claude-haiku-5-5 · low · $0.0123');
    expect(screen.queryByTestId('chat.cost.1')).toBeNull();
    expect(screen.queryByTestId('chat.cost.3')).toBeNull();
    expect(screen.getByTestId('chat.message.4')).toHaveClass('board');
    expect(screen.getByTestId('chat.message.4')).toHaveTextContent("Today's chat budget is spent.");
    expect(screen.getAllByRole('separator').length).toBeGreaterThan(0);
    // No time on every bubble: it is the tooltip.
    expect(answer).toHaveAttribute('title', expect.stringMatching(/^2026-10-29 /));

    // Keys of this org link to their item; code and other orgs' keys do not.
    const links = within(answer).getAllByRole('link').map((a) => [a.textContent, a.getAttribute('href')]);
    expect(links).toEqual(
      expect.arrayContaining([
        ['SB-12', '#/items/SB-12'],
        ['SB-12.3', '#/items/SB-12.3'],
        ['SB-7', '#/items/SB-7'],
      ]),
    );
    expect(within(answer).queryByRole('link', { name: 'SB-5' })).toBeNull();
    expect(within(answer).queryByRole('link', { name: 'XSB-1' })).toBeNull();

    // The cards sit inside their message.
    expect(within(answer).getByTestId('chat.proposal.p-1')).toBeInTheDocument();
    await waitFor(() => expect(screen.getByTestId('chat.proposal.p-1.action')).toHaveTextContent('File a bug in Main'));
    expect(screen.getByTestId('chat.proposal.p-1')).toHaveTextContent('Refund total wrong');
    expect(screen.getByTestId('chat.proposal.p-1.text')).toHaveTextContent('off by a cent');
    expect(screen.getByTestId('chat.proposal.p-2.action')).toHaveTextContent('Move');
    expect(screen.getByTestId('chat.proposal.p-2.target')).toHaveAttribute('href', '#/items/SB-12');
    expect(screen.getByTestId('chat.proposal.p-2')).toHaveTextContent('Refund rounding');
    expect(screen.getByTestId('chat.proposal.p-2.change')).toHaveTextContent('Build');
    expect(screen.getByTestId('chat.proposal.p-2.change')).toHaveTextContent('Test');
    expect(screen.getByTestId('chat.proposal.p-2.status')).toHaveTextContent('Expired');
    expect(screen.queryByTestId('chat.proposal.p-2.confirm')).toBeNull();
    expect(screen.getByTestId('chat.proposal.p-3.change')).toHaveAttribute('title', 'Normal → High');
    expect(screen.getByTestId('chat.proposal.p-3.expiry')).toHaveTextContent('expires in 23 h');

    await user.click(screen.getByTestId('chat.proposal.p-1.confirm'));
    await waitFor(() => expect(board.sent('POST /chats/c-1/proposals/p-1/confirm')).toHaveLength(1));
    expect(await screen.findByTestId('chat.proposal.p-1.status')).toHaveTextContent('Done');
    expect(screen.queryByTestId('chat.proposal.p-1.confirm')).toBeNull();
    expect(screen.getByTestId('chat.proposal.p-1.item')).toHaveAttribute('href', '#/items/SB-40');
  });

  it('rejects a proposal and shows why a confirmed one failed', async () => {
    const say = proposalJson('p-1', { kind: 'say', item: 'SB-4', body: 'Any news?' }, { item_title: 'Refund export' });
    const board = new FakeBoard()
      .on('GET /orgs/SB/chats', listJson())
      .on(
        'GET /chats/c-1/messages',
        poll(() =>
          pageJson([
            messageJson('1', 'assistant', 'Shall I ask?', {
              proposals: [
                say,
                proposalJson('p-0', { kind: 'priority', item: 'SB-4', priority: 'high' }, {
                  status: 'failed',
                  result: 'only staff set a priority',
                }),
                proposalJson('p-5', { kind: 'labels', item: 'SB-4', add: ['money'], remove: ['triage'] }),
              ],
            }),
          ]),
        ),
      )
      .on('POST /chats/c-1/proposals/p-1/reject', { ...say, status: 'rejected' });
    const { user } = await renderApp(board, '/chat/c-1', 'reporter');
    expect(await screen.findByTestId('chat.proposal.p-0.result')).toHaveTextContent('only staff set a priority');
    expect(screen.getByTestId('chat.proposal.p-0.status')).toHaveTextContent('Failed');
    expect(screen.getByTestId('chat.proposal.p-1.action')).toHaveTextContent('Write in the conversation');
    expect(screen.getByTestId('chat.proposal.p-1.text')).toHaveTextContent('Any news?');
    expect(screen.getByTestId('chat.proposal.p-5.change')).toHaveTextContent('+money');
    expect(screen.getByTestId('chat.proposal.p-5.change')).toHaveTextContent('−triage');
    await user.click(screen.getByTestId('chat.proposal.p-1.reject'));
    expect(await screen.findByTestId('chat.proposal.p-1.status')).toHaveTextContent('Rejected');
    expect(board.sent('POST /chats/c-1/proposals/p-1/reject')).toHaveLength(1);
  });

  it('keeps the composer closed while a turn works: the reason in the field, a working bubble', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/chats', listJson())
      .on('GET /chats/c-1/messages', poll(() => pageJson([messageJson('1', 'person', 'Where is SB-4?')], 'working')));
    await renderApp(board, '/chat/c-1');
    expect(await screen.findByTestId('chat.assistant.working')).toHaveTextContent('Reading the board…');
    expect(screen.getByTestId('chat.composer.reason')).toHaveTextContent('The assistant is answering…');
    expect(screen.getByTestId('chat.composer.reason').closest('.chat-field')).not.toBeNull();
    expect(screen.queryByTestId('chat.input')).toBeNull();
    expect(screen.getByTestId('chat.send')).toBeDisabled();
    cleanup();

    const queued = new FakeBoard()
      .on('GET /orgs/SB/chats', listJson())
      .on('GET /chats/c-1/messages', poll(() => pageJson([messageJson('1', 'person', 'Where is SB-4?')], 'queued')));
    await renderApp(queued, '/chat/c-1');
    expect(await screen.findByTestId('chat.assistant.queued')).toHaveTextContent('Waiting for a runner…');
  });

  it('says when no runner is online', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/chats', listJson())
      .on('GET /chats/c-1/messages', poll(() => pageJson([messageJson('1', 'person', 'Hello')], 'offline')));
    await renderApp(board, '/chat/c-1');
    expect(await screen.findByTestId('chat.assistant.offline')).toHaveTextContent('No runner that takes chat turns is online');
    expect(screen.queryByTestId('chat.input')).toBeNull();
    expect(screen.getByTestId('chat.composer.reason')).toBeInTheDocument();
  });

  it('reads a new answer out in the live region, not the ones there on opening', async () => {
    let waited = 0;
    const board = new FakeBoard()
      .on('GET /orgs/SB/chats', listJson())
      .on('GET /chats/c-1/messages', (r: Recorded) => {
        if (!r.query.has('wait')) return pageJson([messageJson('1', 'person', 'Hi'), messageJson('2', 'assistant', 'Old answer')], 'working');
        waited += 1;
        return waited === 1 ? pageJson([messageJson('3', 'assistant', 'The **new** answer')]) : hangs;
      });
    await renderApp(board, '/chat/c-1');
    expect(await screen.findByTestId('chat.message.3')).toHaveTextContent('The new answer');
    await waitFor(() => expect(screen.getByTestId('chat.live')).toHaveTextContent('Assistant: The new answer'));
    expect(screen.getByTestId('chat.live')).not.toHaveTextContent('Old answer');
    expect(screen.getByTestId('chat.input')).toBeInTheDocument();
  });

  it('sends a message, then waits; a 409 says a turn runs already', async () => {
    let busy = false;
    const board = new FakeBoard()
      .on('GET /orgs/SB/chats', listJson())
      .on('GET /chats/c-1/messages', poll(() => pageJson([])))
      .on('POST /chats/c-1/messages', (r: Recorded) =>
        busy
          ? new Reply(409, { error: 'conflict', message: 'a turn is already running', details: [] })
          : messageJson('9', 'person', (r.body as { body: string }).body),
      );
    const { user } = await renderApp(board, '/chat/c-1');
    const input = await screen.findByTestId('chat.input');
    await user.type(input, 'Is anything filed about refunds?');
    await user.click(screen.getByTestId('chat.send'));
    await waitFor(() => expect(board.sent('POST /chats/c-1/messages')[0]?.body).toEqual({ body: 'Is anything filed about refunds?' }));
    expect(await screen.findByTestId('chat.message.9')).toHaveTextContent('Is anything filed about refunds?');
    expect(screen.getByTestId('chat.assistant.queued')).toBeInTheDocument();
    expect(screen.getByTestId('chat.composer.reason')).toHaveTextContent('The assistant is answering…');
    cleanup();

    busy = true;
    const { user: again } = await renderApp(board, '/chat/c-1');
    const second = await screen.findByTestId('chat.input');
    await again.type(second, 'And another?');
    await again.click(screen.getByTestId('chat.send'));
    expect(await screen.findByRole('alert')).toHaveTextContent('a turn is already running');
    expect(screen.getByTestId('chat.composer.reason')).toHaveTextContent('The assistant is answering…');
    expect(screen.queryByTestId('chat.input')).toBeNull();
  });

  it('sends on Enter and starts a new line on Shift+Enter', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/chats', listJson())
      .on('GET /chats/c-1/messages', poll(() => pageJson([])))
      .on('POST /chats/c-1/messages', (r: Recorded) => messageJson('9', 'person', (r.body as { body: string }).body));
    const { user } = await renderApp(board, '/chat/c-1');
    const input = await screen.findByTestId('chat.input');
    expect(screen.getByText('Enter to send · Shift+Enter for a new line')).toBeInTheDocument();
    await user.type(input, 'First line{Shift>}{Enter}{/Shift}second line');
    expect(input).toHaveValue('First line\nsecond line');
    expect(board.sent('POST /chats/c-1/messages')).toHaveLength(0);
    await user.type(input, '{Enter}');
    await waitFor(() =>
      expect(board.sent('POST /chats/c-1/messages')[0]?.body).toEqual({ body: 'First line\nsecond line' }),
    );
  });

  it('says there is no chat when the org has none', async () => {
    const board = new FakeBoard().on('GET /orgs/SB/chats', new Reply(404, { error: 'not_found', message: 'no chat', details: [] }));
    await renderApp(board, '/chat');
    expect(await screen.findByTestId('chat.none')).toBeInTheDocument();
  });
});

describe('Settings → Chat', () => {
  const file = {
    models: { 'claude-haiku-5-5': { input_per_mtok: '1.00', output_per_mtok: '5.00' } },
    max_price_per_mtok: { input: '3.00', output: '15.00' },
    default: { model: 'claude-haiku-5-5', effort: 'medium' },
    tiers: [{ complexity: 'simple', criteria: 'A lookup', model: 'claude-haiku-5-5', effort: 'low' }],
  };

  const jsonFile = (body: unknown, name = 'chat.json') =>
    new File([JSON.stringify(body)], name, { type: 'application/json' });

  it('starts from a starter without a file, lists the problems of an uploaded one, then saves it', async () => {
    let saved: unknown = null;
    const board = new FakeBoard()
      .on('GET /orgs/SB/chat', () =>
        saved == null
          ? new Reply(404, { error: 'not_found', message: 'no chat file', details: [] })
          : { version: 1, file: saved, created_at: '2026-10-29T10:00:00Z', created_by: 'Ali', key: false },
      )
      .on('GET /orgs/SB/chats', () => (saved == null ? new Reply(404, { error: 'not_found', message: 'no chat' }) : listJson([])))
      .on('PUT /orgs/SB/chat', (r: Recorded) => {
        const body = r.body as Record<string, unknown>;
        if (!('tiers' in body)) {
          return new Reply(422, {
            error: 'invalid',
            message: 'the chat file has 2 problems',
            details: ['tiers: at least one tier is required', 'default.model "opus" is not in models'],
          });
        }
        saved = body;
        return { version: 1, file: saved, created_at: '2026-10-29T10:00:00Z', created_by: 'Ali', key: false };
      });
    const { user } = await renderApp(board, '/settings/chat');
    expect(await screen.findByText('No chat file: the organization has no chat')).toBeInTheDocument();
    expect(screen.getByTestId('tab.chat')).toHaveTextContent('Chat');
    expect(screen.queryByTestId('nav.chat')).toBeNull();
    // The starter is a whole file: it may be saved as it stands.
    expect(screen.getByTestId('chat-file.models.0.name')).toHaveValue('claude-sonnet-5-5');
    expect(screen.getByTestId('chat-file.save')).toBeEnabled();

    await user.upload(
      screen.getByTestId('chat-file.json.file'),
      jsonFile({ models: file.models, default: { model: 'opus', effort: 'low' } }),
    );
    expect(screen.getByTestId('chat-file.models.0.name')).toHaveValue('claude-haiku-5-5');
    expect(screen.queryByTestId('chat-file.tiers.0')).toBeNull();
    await user.click(screen.getByTestId('chat-file.save'));
    expect(await screen.findByText('Refused')).toBeInTheDocument();
    const dialog = screen.getByText('Refused').closest('dialog, .dialog, [role="dialog"]') ?? document.body;
    const items = within(dialog as HTMLElement).getAllByRole('listitem').map((li) => li.textContent);
    expect(items).toEqual(['tiers: at least one tier is required', 'default.model "opus" is not in models']);
    await user.click(screen.getByText('OK'));

    await user.upload(screen.getByTestId('chat-file.json.file'), jsonFile(file));
    expect(screen.getByTestId('chat-file.tiers.0.criteria')).toHaveValue('A lookup');
    await user.click(screen.getByTestId('chat-file.save'));
    await waitFor(() => expect(board.sent('PUT /orgs/SB/chat')).toHaveLength(2));
    expect(board.sent('PUT /orgs/SB/chat')[1]!.body).toEqual(file);
    expect(await screen.findByText(/Version 1 by Ali/)).toBeInTheDocument();
    expect(screen.getByTestId('chat-file.key')).toHaveTextContent('Jev key not set');
    expect(screen.getByTestId('chat-file.save')).toBeDisabled();
    // The menu entry follows the file.
    expect(await screen.findByTestId('nav.chat')).toBeInTheDocument();
  });

  it('refuses an upload that is not a JSON object', async () => {
    const board = new FakeBoard().on('GET /orgs/SB/chat', {
      version: 3,
      file,
      created_at: '2026-10-29T10:00:00Z',
      created_by: 'Sam',
      key: true,
    });
    const { user } = await renderApp(board, '/settings/chat');
    await screen.findByTestId('chat-file.key');
    await user.upload(screen.getByTestId('chat-file.json.file'), new File(['[1, 2]'], 'list.json', { type: 'application/json' }));
    expect(screen.getByRole('alert')).toHaveTextContent('list.json is not a JSON object.');
    expect(screen.getByTestId('chat-file.save')).toBeDisabled();
  });

  it('edits the file in the form and saves only what changed, keeping the rest', async () => {
    const kept = { ...file, search: { min_similarity: 0.5 }, runner_labels: ['chat'] };
    const board = new FakeBoard()
      .on('GET /orgs/SB/chat', { version: 3, file: kept, created_at: '2026-10-29T10:00:00Z', created_by: 'Sam', key: true })
      .on('GET /orgs/SB/chats', listJson([]))
      .on('PUT /orgs/SB/chat', (r: Recorded) => ({
        version: 4,
        file: r.body,
        created_at: '2026-10-29T11:00:00Z',
        created_by: 'Ali',
        key: true,
      }));
    const { user } = await renderApp(board, '/settings/chat');
    await screen.findByTestId('chat-file.key');
    expect(screen.getByTestId('chat-file.save')).toBeDisabled();

    // Renaming a model renames it where the default and the tiers name it.
    await user.type(screen.getByTestId('chat-file.models.0.name'), '-x');
    await user.type(screen.getByTestId('chat-file.history'), '50');
    await user.selectOptions(screen.getByTestId('chat-file.tiers.0.effort'), 'high');
    await user.click(screen.getByTestId('chat-file.actions.reporter.follow_up'));
    await user.type(screen.getByTestId('chat-file.limits.dailyUsd'), '5');
    await user.click(screen.getByTestId('chat-file.save'));
    await waitFor(() => expect(board.sent('PUT /orgs/SB/chat')).toHaveLength(1));
    const model = 'claude-haiku-5-5-x';
    expect(board.sent('PUT /orgs/SB/chat')[0]!.body).toEqual({
      ...kept,
      models: { [model]: file.models['claude-haiku-5-5'] },
      default: { model, effort: 'medium' },
      tiers: [{ ...file.tiers[0], model, effort: 'high' }],
      history_messages: 50,
      actions: {
        staff: ['file_item', 'say', 'move', 'priority', 'labels', 'follow_up'],
        reporter: ['file_item', 'say'],
        tester: ['file_item', 'say', 'follow_up'],
      },
      limits: { daily_usd_micros_per_user: 5_000_000 },
    });
    expect(await screen.findByText(/Version 4 by Ali/)).toBeInTheDocument();
  });

  it('downloads what the form holds', async () => {
    const board = new FakeBoard().on('GET /orgs/SB/chat', {
      version: 3,
      file,
      created_at: '2026-10-29T10:00:00Z',
      created_by: 'Sam',
      key: true,
    });
    const blobs: Blob[] = [];
    const create = vi.spyOn(URL, 'createObjectURL').mockImplementation((b) => {
      blobs.push(b as Blob);
      return 'blob:chat';
    });
    const revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
    try {
      const { user } = await renderApp(board, '/settings/chat');
      await screen.findByTestId('chat-file.key');
      await user.type(screen.getByTestId('chat-file.history'), '12');
      await user.click(screen.getByTestId('chat-file.json.download'));
      expect(click).toHaveBeenCalledTimes(1);
      expect(JSON.parse(await blobs[0]!.text())).toEqual({ ...file, history_messages: 12 });
    } finally {
      create.mockRestore();
      revoke.mockRestore();
      click.mockRestore();
    }
  });

  it('removes the file after asking', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/chat', { version: 3, file, created_at: '2026-10-29T10:00:00Z', created_by: 'Sam', key: true })
      .on('PUT /orgs/SB/chat', new Reply(204));
    const { user } = await renderApp(board, '/settings/chat');
    expect(await screen.findByTestId('chat-file.key')).toHaveTextContent('Jev key set');
    await user.click(screen.getByTestId('chat-file.remove'));
    await user.click(screen.getByTestId('chat-file.remove.confirm'));
    await waitFor(() => expect(board.sent('PUT /orgs/SB/chat')).toHaveLength(1));
    expect(board.sent('PUT /orgs/SB/chat')[0]!.body).toBeNull();
    expect(await screen.findByText('No chat file: the organization has no chat')).toBeInTheDocument();
  });
});

describe('chat limits', () => {
  it('reads a chat’s use and the caller’s limits off the wire', () => {
    const list = decodeChatList(listJson([chatJson('c-1', 't', { person_messages: 4, spent_usd_micros: 420_000 })]));
    const chat = list.chats[0]!;
    expect(list.limits).toEqual({ maxMessagesPerChat: 30, maxUsdMicrosPerChat: 2_000_000 });
    expect(chatUsageText(chat, list.limits)).toBe('4 of 30 messages · $0.42 of $2.00');
    expect(chatUsageText(chat, { maxMessagesPerChat: 0, maxUsdMicrosPerChat: 2_000_000 })).toBe('$0.42 of $2.00');
    expect(chatUsageText(chat, { maxMessagesPerChat: 0, maxUsdMicrosPerChat: 0 })).toBeNull();
    expect(isChatFull(chat, list.limits)).toBe(false);
    expect(isChatFull({ ...chat, personMessages: 30 }, list.limits)).toBe(true);
    expect(isChatFull({ ...chat, spentUsdMicros: 2_000_000 }, list.limits)).toBe(true);
    expect(isChatFull({ ...chat, personMessages: 900 }, { maxMessagesPerChat: 0, maxUsdMicrosPerChat: 0 })).toBe(false);
    // An older board says nothing of limits: none apply.
    const old = decodeChatList({ chats: [chatJson()], allowed: true, today });
    expect(old.limits).toEqual({ maxMessagesPerChat: 0, maxUsdMicrosPerChat: 0 });
    expect(old.chats[0]!.personMessages).toBe(0);
  });

  it('turns typed dollars into micro-dollars without a float, and back', () => {
    expect(usdToMicros('2.5')).toBe(2_500_000);
    expect(usdToMicros('$0.005')).toBe(5_000);
    expect(usdToMicros('.75')).toBe(750_000);
    expect(usdToMicros('0')).toBe(0);
    for (const bad of ['', '.', '1.2345678', '-1', '1,5', 'two']) expect(usdToMicros(bad)).toBeNull();
    expect(microsToUsdText(2_500_000)).toBe('2.5');
    expect(microsToUsdText(5_000)).toBe('0.005');
    expect(microsToUsdText(0)).toBe('0');
  });

  it('shows the chat’s use of its limits in its head', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/chats', listJson([chatJson('c-1', 'Refunds', { person_messages: 4, spent_usd_micros: 420_000 })]))
      .on('GET /chats/c-1/messages', poll(() => pageJson([messageJson('1', 'person', 'Hi')])));
    await renderApp(board, '/chat/c-1', 'reporter');
    expect(await screen.findByTestId('chat.usage')).toHaveTextContent('4 of 30 messages · $0.42 of $2.00');
    expect(await screen.findByTestId('chat.input')).toBeInTheDocument();
  });

  it('closes the composer of a chat at its limit', async () => {
    for (const used of [{ person_messages: 30 }, { person_messages: 2, spent_usd_micros: 2_000_000 }]) {
      const board = new FakeBoard()
        .on('GET /orgs/SB/chats', listJson([chatJson('c-1', 'Refunds', used)]))
        .on('GET /chats/c-1/messages', poll(() => pageJson([messageJson('1', 'person', 'Hi')])));
      await renderApp(board, '/chat/c-1', 'reporter');
      expect(await screen.findByTestId('chat.composer.reason')).toHaveTextContent(chatFullText);
      expect(screen.queryByTestId('chat.input')).toBeNull();
      expect(screen.getByTestId('chat.send')).toBeDisabled();
      cleanup();
    }
  });

  it('shows no use when the chat has no limits', async () => {
    const board = new FakeBoard()
      .on(
        'GET /orgs/SB/chats',
        listJson([chatJson('c-1', 'Refunds', { person_messages: 80 })], true, {
          limits: { max_messages_per_chat: 0, max_usd_micros_per_chat: 0 },
        }),
      )
      .on('GET /chats/c-1/messages', poll(() => pageJson([messageJson('1', 'person', 'Hi')])));
    await renderApp(board, '/chat/c-1', 'reporter');
    expect(await screen.findByTestId('chat.input')).toBeInTheDocument();
    expect(screen.queryByTestId('chat.usage')).toBeNull();
  });
});

describe('a member’s chat limits in Settings → Members', () => {
  const ana = { id: 'u-ana', email: 'ana@acme.example', name: 'Ana', is_admin: false };
  const limitsJson = (over: Record<string, unknown> = {}) => ({
    max_messages_per_chat: null,
    max_usd_micros_per_chat: null,
    daily_usd_micros: null,
    effective: { max_messages_per_chat: 30, max_usd_micros_per_chat: 2_000_000, daily_usd_micros: 5_000_000 },
    updated_by: null,
    updated_at: null,
    ...over,
  });
  const membersBoard = () =>
    new FakeBoard().on('GET /orgs/SB/members', [{ user: ana, role: 'reporter', space: { id: 's-1', name: 'Acme' } }]);

  it('summarises what applies, 0 as no limit', () => {
    const l = decodeMemberChatLimits(limitsJson());
    expect(memberLimitsSummary(l.effective)).toBe('30 messages a chat · $2.00 a chat · $5.00 a day');
    expect(memberLimitsSummary({ maxMessagesPerChat: 0, maxUsdMicrosPerChat: 0, dailyUsdMicros: 0 })).toBe(
      'Messages: no limit · Chat cost: no limit · Daily cost: no limit',
    );
  });

  it('shows what applies and saves the three fields: empty the default, 0 none, dollars as micros', async () => {
    const board = membersBoard()
      .on(
        'GET /orgs/SB/members/u-ana/chat-limits',
        limitsJson({
          max_messages_per_chat: 10,
          effective: { max_messages_per_chat: 10, max_usd_micros_per_chat: 2_000_000, daily_usd_micros: 5_000_000 },
          updated_by: 'Sam',
          updated_at: '2026-10-30T09:00:00Z',
        }),
      )
      .on('PUT /orgs/SB/members/u-ana/chat-limits', (r: Recorded) => limitsJson(r.body as Record<string, unknown>));
    const { user } = await renderApp(board, '/settings/members');
    await user.click(await screen.findByTestId('member.ana@acme.example.limits'));
    expect(await screen.findByTestId('limits.effective')).toHaveTextContent(
      'Now: 10 messages a chat · $2.00 a chat · $5.00 a day',
    );
    expect(screen.getByTestId('limits.updated')).toHaveTextContent('Last set by Sam');
    const messages = screen.getByTestId('limits.messages');
    expect(messages).toHaveValue('10');
    await user.clear(messages);
    await user.type(screen.getByTestId('limits.chatUsd'), '0.5');
    await user.type(screen.getByTestId('limits.dailyUsd'), '0');
    await user.click(screen.getByTestId('limits.save'));
    await waitFor(() => expect(board.sent('PUT /orgs/SB/members/u-ana/chat-limits')).toHaveLength(1));
    expect(board.sent('PUT /orgs/SB/members/u-ana/chat-limits')[0]!.body).toEqual({
      max_messages_per_chat: null,
      max_usd_micros_per_chat: 500_000,
      daily_usd_micros: 0,
    });
  });

  it('refuses what is not a number before sending', async () => {
    const board = membersBoard().on('GET /orgs/SB/members/u-ana/chat-limits', limitsJson());
    const { user } = await renderApp(board, '/settings/members');
    await user.click(await screen.findByTestId('member.ana@acme.example.limits'));
    await user.type(await screen.findByTestId('limits.messages'), 'lots');
    await user.type(screen.getByTestId('limits.chatUsd'), '2,50');
    await user.click(screen.getByTestId('limits.save'));
    expect(await screen.findByText('A whole number from 0 to 10 000.')).toBeInTheDocument();
    expect(screen.getByText('An amount in US dollars, such as 2.50.')).toBeInTheDocument();
    expect(board.sent('PUT /orgs/SB/members/u-ana/chat-limits')).toHaveLength(0);
  });
});
