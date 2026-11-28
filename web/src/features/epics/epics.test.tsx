import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { decodeEpicMember, epicSlot } from '../../api/models';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import {
  epicJson,
  orgDecisionJson,
  epicSummaryJson,
  itemJson,
  memberJson,
  progressJson,
  projectJson,
  spaceJson,
  summaryJson,
} from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { goalText, layoutOrder } from './epics';

/** Opens the epic picker and chooses `value` (`all`, `none` or an epic's key). */
async function pickEpic(user: { click: (element: Element) => Promise<void> }, value: string) {
  await user.click(screen.getByTestId('filter.epic'));
  await user.click(await screen.findByTestId(`filter.epic.${value}`));
}

afterEach(() => cleanup());

/** The `--tone` an epic tag's chip sets inline; `toHaveStyle` no longer matches custom properties. */
const tone = (tag: HTMLElement) => tag.querySelector<HTMLElement>('.tag')?.style.getPropertyValue('--tone');

const inEpic = { key: 'SB-25', title: 'Acme integration' };

/**
 * The board's list: an epic with two members (one held, one waiting), a loose item, and a member of an epic not listed.
 * The epic is grouped unless [inColumns].
 */
const boardList = (inColumns = false) => [
  epicSummaryJson('SB-25', { in_columns: inColumns }),
  summaryJson({ key: 'SB-4', title: 'Bookings feed', state: 'build', epic: inEpic, jobs: [], waiting: { kind: 'held', station: 'build', verdict: 'fail' } }),
  summaryJson({
    key: 'SB-5',
    title: 'Refunds feed',
    state: 'plan',
    epic: inEpic,
    blocked: true,
    blocked_by: [{ key: 'SB-4', title: 'Bookings feed', state: 'build', until: 'merged', reached: false }],
  }),
  summaryJson({ key: 'SB-1', title: 'Statement totals overflow', state: 'plan', epic: null }),
  summaryJson({ key: 'SB-7', title: 'Elsewhere', state: 'spec', epic: { key: 'SB-30', title: 'Not listed' } }),
];

const boardWith = (items: unknown[]) =>
  new FakeBoard().on('GET /orgs/SB/projects', [projectJson()]).on('GET /orgs/SB/items', items);

describe('epics on the board', () => {
  it('puts an epic card above the columns with its progress and member rows; a member is no loose card', async () => {
    const board = boardWith(boardList()).on('GET /items/SB-5', itemJson({ key: 'SB-5' }));
    const { user } = await renderApp(board);
    const card = await screen.findByTestId('card.epic.SB-25');
    expect(within(screen.getByTestId('board.epics')).getByTestId('card.epic.SB-25')).toBe(card);
    expect(card).toHaveTextContent('Acme integration');
    expect(screen.getByTestId('card.epic.SB-25.state')).toHaveTextContent('Open');
    // The line in words; the held member counts from the progress and the list.
    expect(screen.getByTestId('card.epic.SB-25.progress')).toHaveTextContent('1 needs you · 5 moving · 1 waiting · 3 of 10 done');
    // A segment per column and one for the closed, furthest first.
    const bar = screen.getByTestId('card.epic.SB-25.bar');
    expect([...bar.querySelectorAll('[data-segment]')].map((e) => `${e.getAttribute('data-segment')}:${e.getAttribute('data-count')}`)).toEqual([
      'closed:3',
      'review:1',
      'build:2',
      'plan:4',
    ]);
    expect(bar).toHaveAttribute('aria-label', 'Members: 3 closed, 1 in Review, 2 in Build, 4 in Plan');
    const row = screen.getByTestId('card.epic.SB-25.member.SB-4');
    expect(row).toHaveTextContent('SB-4');
    expect(row).toHaveTextContent('Bookings feed');
    // A status in words, no column tag.
    expect(screen.getByTestId('card.epic.SB-25.member.SB-4.held')).toHaveTextContent('needs you');
    expect(screen.getByTestId('card.epic.SB-25.member.SB-5.waits')).toHaveTextContent('waits for SB-4');
    expect(row).not.toHaveTextContent('Build');
    // The members not listed are "+8 more", which opens the epic.
    expect(screen.getByTestId('card.epic.SB-25.more')).toHaveTextContent('+8 more');
    // Members show only on their epic's card; the epic is in no column.
    expect(screen.queryByTestId('card.SB-4')).toBeNull();
    expect(screen.queryByTestId('card.SB-5')).toBeNull();
    for (const column of screen.getAllByRole('region').filter((r) => r.dataset.testid?.startsWith('column.'))) {
      expect(within(column).queryByTestId('card.epic.SB-25')).toBeNull();
    }
    expect(within(screen.getByTestId('column.plan')).getByTestId('card.SB-1')).toBeInTheDocument();
    // A member whose epic the list does not hold stays a card.
    expect(within(screen.getByTestId('column.spec')).getByTestId('card.SB-7')).toBeInTheDocument();
    // A member row opens the member.
    await user.click(screen.getByTestId('card.epic.SB-25.member.SB-5'));
    expect(await screen.findByText('Statement totals overflow', { selector: 'h2' })).toBeInTheDocument();
    expect(window.location.hash).toBe('#/items/SB-5');
  });

  it('"Not in an epic" hides the epics and their members', async () => {
    const board = boardWith(boardList(true));
    const { user } = await renderApp(board);
    await screen.findByTestId('card.epic.SB-25');
    await pickEpic(user, 'none');
    expect(window.location.hash).toContain('epic=none');
    expect(screen.queryByTestId('board.epics')).toBeNull();
    expect(screen.queryByTestId('card.epic.SB-25')).toBeNull();
    expect(screen.queryByTestId('card.SB-4')).toBeNull();
    expect(screen.queryByTestId('card.SB-7')).toBeNull();
    expect(screen.getByTestId('card.SB-1')).toBeInTheDocument();
    expect(screen.getByTestId('filter.epic').closest('.chip')).toHaveClass('selected');
    // The board filters the list it holds: it never asks for ?epic= (staff only).
    expect(board.sent('GET /orgs/SB/items').every((r) => !r.query.has('epic'))).toBe(true);
    await pickEpic(user, 'all');
    expect(await screen.findByTestId('card.epic.SB-25')).toBeInTheDocument();
    expect(screen.getByTestId('filter.epic').closest('.chip')).not.toHaveClass('selected');
  });

  it('the list shows the epic cards first, members under them', async () => {
    const board = boardWith(boardList());
    const { user } = await renderApp(board);
    await screen.findByTestId('card.epic.SB-25');
    await user.click(screen.getByTestId('items.toggle'));
    const epic = await screen.findByTestId('card.epic.SB-25');
    const loose = screen.getByTestId('card.SB-1');
    expect(epic.compareDocumentPosition(loose) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByTestId('card.epic.SB-25.member.SB-4')).toBeInTheDocument();
    expect(screen.queryByTestId('card.SB-4')).toBeNull();
  });

  it('no epic on the board: no picker and no lane', async () => {
    const board = boardWith([summaryJson({ key: 'SB-1', epic: null })]);
    await renderApp(board);
    await screen.findByTestId('card.SB-1');
    expect(screen.queryByTestId('filter.epic')).toBeNull();
    expect(screen.queryByTestId('board.epics')).toBeNull();
  });
});

describe('the epic card and the lane', () => {
  /** Seven members: two need you, one works, two wait, one moves, one is done. */
  const seven = () => [
    epicSummaryJson('SB-47', {
      title: 'Client integration',
      in_columns: false,
      progress: progressJson({ total: 7, closed_done: 1, closed_wont_do: 0, held: 1, by_state: { plan: 5, build: 1 } }),
    }),
    summaryJson({ key: 'SB-17', title: 'Fare rules feed', state: 'plan', epic: { key: 'SB-47', title: '' }, blocked: true, blocked_by: [{ key: 'SB-4', title: '', state: 'plan', until: 'merged', reached: false }] }),
    summaryJson({ key: 'SB-18', title: 'Seat map feed', state: 'plan', epic: { key: 'SB-47', title: '' } }),
    summaryJson({ key: 'SB-19', title: 'Old export', state: 'close', outcome: 'done', epic: { key: 'SB-47', title: '' } }),
    summaryJson({ key: 'SB-20', title: 'Ticket sync', state: 'build', epic: { key: 'SB-47', title: '' }, jobs: [{ station: 'build', status: 'leased', created_at: '2026-10-21T08:00:00Z', by: 'laptop' }] }),
    summaryJson({ key: 'SB-21', title: 'Refund sync', state: 'plan', epic: { key: 'SB-47', title: '' }, blocked: true, blocked_by: [{ key: 'SB-4', title: '', state: 'plan', until: 'merged', reached: false }] }),
    summaryJson({ key: 'SB-22', title: 'Bookings import', state: 'plan', epic: { key: 'SB-47', title: '' }, waiting: { kind: 'approval', station: 'plan' } }),
    summaryJson({ key: 'SB-4', title: 'Accept a discount code across every channel the client sells on', state: 'plan', epic: { key: 'SB-47', title: '' }, waiting: { kind: 'held', station: 'triage', verdict: 'needs_human' } }),
  ];

  it('shows at most five members, those that need you first, and "+N more" opens the epic', async () => {
    const board = boardWith(seven()).on('GET /items/SB-47', epicJson({ key: 'SB-47' }));
    const { user } = await renderApp(board);
    const card = await screen.findByTestId('card.epic.SB-47');
    const rows = [...card.querySelectorAll('[data-testid^="card.epic.SB-47.member."]')]
      .map((e) => e.getAttribute('data-testid')!)
      .filter((id) => id.split('.').length === 5);
    // Needs you (SB-4 first: two members wait for it), then moving, then waiting; done and the rest are past five.
    expect(rows.map((id) => id.split('.')[4])).toEqual(['SB-4', 'SB-22', 'SB-18', 'SB-20', 'SB-17']);
    expect(screen.getByTestId('card.epic.SB-47.member.SB-22.waiting')).toHaveTextContent('plan to approve');
    expect(screen.getByTestId('card.epic.SB-47.member.SB-4.held')).toHaveTextContent('needs you');
    expect(screen.getByTestId('card.epic.SB-47.member.SB-20.working')).toHaveTextContent('building');
    expect(screen.getByTestId('card.epic.SB-47.member.SB-18.status')).toHaveTextContent('in Plan');
    expect(screen.queryByTestId('card.epic.SB-47.member.SB-19')).toBeNull();
    expect(screen.getByTestId('card.epic.SB-47.progress')).toHaveTextContent('2 need you · 2 moving · 2 waiting · 1 of 7 done');
    expect(screen.getByTestId('card.epic.SB-47.more')).toHaveTextContent('+2 more');
    await user.click(screen.getByTestId('card.epic.SB-47.more'));
    await waitFor(() => expect(window.location.hash).toBe('#/items/SB-47'));
  });

  it('no "+N more" when every member shows', async () => {
    const board = boardWith([
      epicSummaryJson('SB-25', { in_columns: false, progress: progressJson({ total: 1, closed_done: 0, closed_wont_do: 0, held: 0, by_state: { plan: 1 } }) }),
      summaryJson({ key: 'SB-4', state: 'plan', epic: inEpic }),
    ]);
    await renderApp(board);
    await screen.findByTestId('card.epic.SB-25');
    expect(screen.getByTestId('card.epic.SB-25.member.SB-4')).toBeInTheDocument();
    expect(screen.queryByTestId('card.epic.SB-25.more')).toBeNull();
    expect(screen.getByTestId('card.epic.SB-25.progress')).toHaveTextContent('1 moving · 0 of 1 done');
  });

  it('folds to a strip of headers, and remembers it on this device', async () => {
    const board = boardWith(seven());
    const { user } = await renderApp(board);
    expect(await screen.findByTestId('board.epics.lane')).toBeInTheDocument();
    expect(screen.getByTestId('board.epics.toggle')).toHaveAttribute('aria-expanded', 'true');
    await user.click(screen.getByTestId('board.epics.toggle'));
    expect(screen.queryByTestId('board.epics.lane')).toBeNull();
    expect(screen.queryByTestId('card.epic.SB-47')).toBeNull();
    const head = within(screen.getByTestId('board.epics.strip')).getByTestId('card.epic.SB-47.head');
    expect(head).toHaveTextContent('Client integration');
    expect(head).toHaveTextContent('2 need you');
    expect(localStorage.getItem('cairn.epics-folded')).toBe('true');
    await user.click(screen.getByTestId('board.epics.toggle'));
    expect(await screen.findByTestId('card.epic.SB-47')).toBeInTheDocument();
    expect(localStorage.getItem('cairn.epics-folded')).toBe('false');
  });
});

describe('members in the columns', () => {
  const payments = { key: 'SB-60', title: 'Payments' };

  /**
   * Two epics and a loose item, the reader's choices kept as the board keeps them: a PUT
   * changes what the next list says. SB-25 holds SB-4 (Build) and SB-5 (Plan), SB-60 holds SB-61 (Build).
   */
  const choiceBoard = (choice: Record<string, boolean> = {}) => {
    const list = () => [
      epicSummaryJson('SB-25', { in_columns: choice['SB-25'] ?? true }),
      epicSummaryJson('SB-60', {
        title: 'Payments',
        in_columns: choice['SB-60'] ?? true,
        progress: progressJson({ total: 1, closed_done: 0, closed_wont_do: 0, held: 0, by_state: { build: 1 } }),
      }),
      summaryJson({ key: 'SB-4', title: 'Bookings feed', state: 'build', epic: inEpic }),
      summaryJson({ key: 'SB-5', title: 'Refunds feed', state: 'plan', epic: inEpic }),
      summaryJson({ key: 'SB-61', title: 'Card fees', state: 'build', epic: payments }),
      summaryJson({ key: 'SB-1', title: 'Statement totals overflow', state: 'plan', epic: null }),
    ];
    return boardWith([])
      .on('GET /orgs/SB/items', () => list())
      .on('PUT /me/epic-board', (r: Recorded) => {
        const sent = (r.body as { in_columns: Record<string, boolean> }).in_columns;
        Object.assign(choice, sent);
        return { in_columns: sent };
      });
  };

  const headCount = (state: string) => screen.getByTestId(`column.${state}`).querySelector('.column-count')!.textContent;
  const putBodies = (board: FakeBoard) => board.sent('PUT /me/epic-board').map((r) => r.body);

  it('by default the members stand in their columns, tagged with their epic; the card says how many', async () => {
    await renderApp(choiceBoard());
    const card = await screen.findByTestId('card.epic.SB-25');
    expect(screen.getByTestId('card.epic.SB-25.inColumns')).toHaveAttribute('role', 'switch');
    expect(screen.getByTestId('card.epic.SB-25.inColumns')).toHaveAttribute('aria-checked', 'true');
    // The summary stays; one line replaces the member rows.
    expect(screen.getByTestId('card.epic.SB-25.bar')).toBeInTheDocument();
    expect(screen.getByTestId('card.epic.SB-25.inColumns.line')).toHaveTextContent('2 cards in the columns');
    expect(screen.getByTestId('card.epic.SB-60.inColumns.line')).toHaveTextContent('1 card in the columns');
    expect(within(card).queryByTestId('card.epic.SB-25.member.SB-4')).toBeNull();
    expect(screen.queryByTestId('card.epic.SB-25.more')).toBeNull();
    // Each member is a card in its column, with its epic's tag in the epic's colour.
    const build = screen.getByTestId('column.build');
    expect(within(build).getByTestId('card.SB-4')).toBeInTheDocument();
    expect(within(build).getByTestId('card.SB-61')).toBeInTheDocument();
    expect(within(screen.getByTestId('column.plan')).getByTestId('card.SB-5')).toBeInTheDocument();
    const tag = screen.getByTestId('card.epicTag.SB-4');
    expect(tag).toHaveTextContent('SB-25 · Acme integration');
    expect(tone(tag)).toBe('var(--epic-1)');
    expect(tone(screen.getByTestId('card.epicTag.SB-61'))).toBe('var(--epic-0)');
    expect(screen.queryByTestId('card.epicTag.SB-1')).toBeNull();
    // A column counts the cards it shows; nothing is grouped, so no foot.
    expect(headCount('build')).toBe('2');
    expect(headCount('plan')).toBe('2');
    expect(screen.queryByTestId('column.foot.build')).toBeNull();
    // The epic's colour before its key.
    expect(screen.getByTestId('card.epic.SB-25.colour')).toHaveAttribute('data-tone', 'epic-1');
    expect(screen.getByTestId('card.epic.SB-60.colour')).toHaveAttribute('data-tone', 'epic-0');
  });

  it('switching an epic off groups its members on its card, and the columns say so at their foot', async () => {
    const board = choiceBoard();
    const { user } = await renderApp(board);
    await screen.findByTestId('card.SB-4');
    await user.click(screen.getByTestId('card.epic.SB-25.inColumns'));
    // The switch never opens the epic.
    expect(window.location.hash).not.toContain('/items/');
    expect(putBodies(board)).toEqual([{ in_columns: { 'SB-25': false } }]);
    expect(screen.getByTestId('card.epic.SB-25.inColumns')).toHaveAttribute('aria-checked', 'false');
    expect(await screen.findByTestId('card.epic.SB-25.member.SB-4')).toBeInTheDocument();
    expect(screen.queryByTestId('card.epic.SB-25.inColumns.line')).toBeNull();
    expect(screen.queryByTestId('card.SB-4')).toBeNull();
    expect(screen.queryByTestId('card.SB-5')).toBeNull();
    // SB-60 is still in the columns.
    expect(within(screen.getByTestId('column.build')).getByTestId('card.SB-61')).toBeInTheDocument();
    expect(screen.getByTestId('column.foot.build')).toHaveTextContent('+1 in SB-25');
    expect(screen.getByTestId('column.foot.plan')).toHaveTextContent('+1 in SB-25');
    expect(screen.queryByTestId('column.foot.spec')).toBeNull();
    expect(headCount('build')).toBe('1');
    expect(headCount('plan')).toBe('1');
  });

  it("a column's foot puts the epics it names in the columns", async () => {
    const board = choiceBoard({ 'SB-25': false, 'SB-60': false });
    const { user } = await renderApp(board);
    const foot = await screen.findByTestId('column.foot.build');
    expect(foot).toHaveTextContent('+2 in SB-25, SB-60');
    expect(screen.getByTestId('column.foot.plan')).toHaveTextContent('+1 in SB-25');
    await user.click(foot);
    expect(putBodies(board)).toEqual([{ in_columns: { 'SB-25': true, 'SB-60': true } }]);
    const build = screen.getByTestId('column.build');
    expect(await within(build).findByTestId('card.SB-4')).toBeInTheDocument();
    expect(within(build).getByTestId('card.SB-61')).toBeInTheDocument();
    expect(screen.queryByTestId('column.foot.build')).toBeNull();
    expect(screen.queryByTestId('column.foot.plan')).toBeNull();
  });

  it('"Group all" and "All in columns" write every epic shown in one request', async () => {
    const board = choiceBoard({ 'SB-60': false });
    const { user } = await renderApp(board);
    await screen.findByTestId('card.SB-4');
    expect(screen.getByTestId('board.epics.allInColumns')).toBeEnabled();
    await user.click(screen.getByTestId('board.epics.groupAll'));
    expect(putBodies(board)).toEqual([{ in_columns: { 'SB-25': false, 'SB-60': false } }]);
    await waitFor(() => expect(screen.queryByTestId('card.SB-4')).toBeNull());
    expect(screen.getByTestId('board.epics.groupAll')).toBeDisabled();
    await user.click(screen.getByTestId('board.epics.allInColumns'));
    expect(putBodies(board)[1]).toEqual({ in_columns: { 'SB-25': true, 'SB-60': true } });
    expect(await screen.findByTestId('card.SB-4')).toBeInTheDocument();
    expect(screen.getByTestId('board.epics.allInColumns')).toBeDisabled();
  });

  it('a refused write puts the board back and says why', async () => {
    const board = choiceBoard().on(
      'PUT /me/epic-board',
      new Reply(422, { error: 'invalid', message: 'refused', details: ['SB-25: no epic you can read'] }),
    );
    const { user } = await renderApp(board);
    await screen.findByTestId('card.SB-4');
    await user.click(screen.getByTestId('card.epic.SB-25.inColumns'));
    expect(await screen.findByText('Refused')).toBeInTheDocument();
    expect(screen.getByText('SB-25: no epic you can read')).toBeInTheDocument();
    expect(screen.getByTestId('card.epic.SB-25.inColumns')).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('card.SB-4')).toBeInTheDocument();
  });

  it("the picker shows one epic: its wide card without a switch, and its members only, untagged, whatever the choice", async () => {
    const board = choiceBoard({ 'SB-25': false });
    const { user } = await renderApp(board);
    await screen.findByTestId('card.epic.SB-25');
    const picker = screen.getByTestId('filter.epic');
    await user.click(picker);
    const panel = await screen.findByTestId('filter.epic.panel');
    expect(within(panel).getAllByRole('option').map((o) => o.dataset.testid)).toEqual([
      'filter.epic.all',
      'filter.epic.none',
      'filter.epic.SB-25',
      'filter.epic.SB-60',
    ]);
    expect(within(panel).getByTestId('filter.epic.all')).toHaveAttribute('aria-selected', 'true');
    expect(within(panel).getByTestId('filter.epic.SB-25')).toHaveTextContent('Acme integration');
    await user.click(within(panel).getByTestId('filter.epic.SB-25'));
    expect(window.location.hash).toContain('epic=SB-25');
    expect(screen.queryByTestId('filter.epic.panel')).toBeNull();
    expect(picker.closest('.chip')).toHaveClass('selected');
    expect(picker).toHaveTextContent('SB-25');
    expect(picker).toHaveTextContent('Acme integration');
    const lane = screen.getByTestId('board.epics');
    expect(within(lane).getByTestId('card.epic.SB-25')).toHaveClass('wide');
    expect(within(lane).queryByTestId('card.epic.SB-60')).toBeNull();
    expect(screen.queryByTestId('card.epic.SB-25.inColumns')).toBeNull();
    expect(screen.queryByTestId('board.epics.groupAll')).toBeNull();
    // Grouped, yet its members stand in their columns here, without the tag.
    expect(within(screen.getByTestId('column.build')).getByTestId('card.SB-4')).toBeInTheDocument();
    expect(within(screen.getByTestId('column.plan')).getByTestId('card.SB-5')).toBeInTheDocument();
    expect(screen.queryByTestId('card.epicTag.SB-4')).toBeNull();
    expect(screen.queryByTestId('card.SB-61')).toBeNull();
    expect(screen.queryByTestId('card.SB-1')).toBeNull();
    expect(screen.queryByTestId('column.foot.build')).toBeNull();
    expect(headCount('build')).toBe('1');
    // Back to every epic.
    await user.click(screen.getByTestId('board.epics.back'));
    expect(window.location.hash).not.toContain('epic=');
    expect(await screen.findByTestId('card.epic.SB-60')).toBeInTheDocument();
    expect(screen.queryByTestId('card.SB-4')).toBeNull();
    expect(board.sent('GET /orgs/SB/items').every((r) => !r.query.has('epic'))).toBe(true);
  });

  it('the picker counts the cards, clears with its cross, and works from the keyboard', async () => {
    const { user } = await renderApp(choiceBoard());
    await screen.findByTestId('card.epic.SB-25');
    await user.click(screen.getByTestId('filter.epic'));
    const panel = await screen.findByTestId('filter.epic.panel');
    // Four cards, one in no epic; SB-25 has two on the board, SB-60 one.
    expect(within(panel).getByTestId('filter.epic.all')).toHaveTextContent('4');
    expect(within(panel).getByTestId('filter.epic.none')).toHaveTextContent('1');
    expect(within(panel).getByTestId('filter.epic.SB-25')).toHaveTextContent(/2$/);
    expect(within(panel).getByTestId('filter.epic.SB-60')).toHaveTextContent('0 of 1 closed');
    // Down twice from "All items", then Enter: SB-25.
    await user.keyboard('{ArrowDown}{ArrowDown}{Enter}');
    expect(window.location.hash).toContain('epic=SB-25');
    expect(screen.queryByTestId('filter.epic.panel')).toBeNull();
    expect(screen.getByTestId('filter.epic')).toHaveFocus();
    // Escape closes without choosing.
    await user.keyboard('{ArrowDown}');
    expect(await screen.findByTestId('filter.epic.panel')).toBeInTheDocument();
    await user.keyboard('{Escape}');
    expect(screen.queryByTestId('filter.epic.panel')).toBeNull();
    expect(window.location.hash).toContain('epic=SB-25');
    // The cross shows every item again.
    await user.click(screen.getByTestId('filter.epic.clear'));
    expect(window.location.hash).not.toContain('epic=');
    expect(screen.queryByTestId('filter.epic.clear')).toBeNull();
    expect(await screen.findByTestId('card.epic.SB-60')).toBeInTheDocument();
  });

  it('a link opens the board on one epic', async () => {
    await renderApp(choiceBoard(), '/?epic=SB-60');
    const lane = await screen.findByTestId('board.epics');
    expect(within(lane).getByTestId('card.epic.SB-60')).toBeInTheDocument();
    expect(within(lane).queryByTestId('card.epic.SB-25')).toBeNull();
    expect(screen.getByTestId('card.SB-61')).toBeInTheDocument();
    expect(screen.queryByTestId('card.SB-4')).toBeNull();
    expect(screen.getByTestId('filter.epic')).toHaveTextContent('SB-60');
  });

  it("a card's epic tag shows that epic, without opening the card", async () => {
    const { user } = await renderApp(choiceBoard());
    await user.click(await screen.findByTestId('card.epicTag.SB-61'));
    expect(window.location.hash).toContain('epic=SB-60');
    expect(window.location.hash).not.toContain('/items/');
    expect(within(screen.getByTestId('board.epics')).queryByTestId('card.epic.SB-25')).toBeNull();
    expect(screen.getByTestId('card.SB-61')).toBeInTheDocument();
    expect(screen.queryByTestId('card.SB-4')).toBeNull();
  });

  it('"Not in an epic": no lane, only the items in none', async () => {
    const { user } = await renderApp(choiceBoard());
    await screen.findByTestId('card.SB-4');
    await pickEpic(user, 'none');
    expect(screen.queryByTestId('board.epics')).toBeNull();
    expect(screen.getByTestId('card.SB-1')).toBeInTheDocument();
    for (const k of ['SB-4', 'SB-5', 'SB-61']) expect(screen.queryByTestId(`card.${k}`)).toBeNull();
  });

  it('the list: a member of an epic in the columns is its own card with the tag; a grouped one stays on its epic', async () => {
    const { user } = await renderApp(choiceBoard({ 'SB-60': false }));
    await screen.findByTestId('card.SB-4');
    await user.click(screen.getByTestId('items.toggle'));
    expect(await screen.findByTestId('card.epicTag.SB-4')).toHaveTextContent('SB-25 · Acme integration');
    expect(screen.getByTestId('card.SB-5')).toBeInTheDocument();
    expect(screen.queryByTestId('card.SB-61')).toBeNull();
    expect(screen.getByTestId('card.epic.SB-60.member.SB-61')).toBeInTheDocument();
    expect(screen.getByTestId('card.epic.SB-25.inColumns.line')).toHaveTextContent('2 cards in the columns');
  });

  it('the folded strip shows each epic colour too', async () => {
    const { user } = await renderApp(choiceBoard());
    await screen.findByTestId('board.epics.lane');
    await user.click(screen.getByTestId('board.epics.toggle'));
    expect(screen.getByTestId('card.epic.SB-25.head.colour')).toHaveAttribute('data-tone', 'epic-1');
    // The lane's actions stay while folded.
    expect(screen.getByTestId('board.epics.groupAll')).toBeInTheDocument();
  });
});

describe('epicSlot', () => {
  it('takes the number after the org prefix, modulo six', () => {
    expect(epicSlot('SB-25')).toBe(1);
    expect(epicSlot('SB-60')).toBe(0);
    expect(epicSlot('SB-5')).toBe(5);
    expect(epicSlot('SB-12')).toBe(0);
    expect(epicSlot('ACME-131')).toBe(5);
    expect(epicSlot('nonsense')).toBe(0);
  });
});

const members = () => [
  memberJson('SB-4', 'Bookings feed', 'build', { jobs: [{ station: 'build', status: 'leased', created_at: '2026-10-21T08:00:00Z', by: 'laptop' }], parts: 2 }),
  memberJson('SB-5', 'Refunds feed', 'plan', {
    blocked: true,
    waits: [{ key: 'SB-4', until: 'verified', reached: false }],
  }),
  memberJson('SB-6', 'Old export', 'close', { outcome: 'wont_do' }),
  memberJson('SB-7', 'Nightly export', 'review', { waiting: { kind: 'held', station: 'review', verdict: 'fail' } }),
  memberJson('SB-8', 'Settlement report', 'plan', { waiting: { kind: 'approval', station: 'plan', verdict: null } }),
];

describe('the epic page', () => {
  it('shows the summary, the goal, the members with their status in words, and their order; no stations', async () => {
    const board = new FakeBoard().on('GET /items/SB-25', epicJson({ members: members() }));
    const { user } = await renderApp(board, '/items/SB-25');
    expect(await screen.findByTestId('epic.goal')).toHaveTextContent('Connect Acme end to end');
    const summary = screen.getByTestId('epic.summary');
    expect(within(summary).getByTestId('epic.state')).toHaveTextContent('Open');
    expect(within(summary).getByTestId('epic.progress')).toHaveTextContent('2 need you · 4 moving · 1 waiting · 3 of 10 done');
    expect(within(summary).getByTestId('epic.bar')).toBeInTheDocument();
    const list = screen.getByTestId('epic.members');
    expect(within(list).getByTestId('epic.member.SB-4')).toHaveTextContent('Bookings feed');
    expect(screen.getByTestId('epic.member.SB-4.working')).toHaveTextContent('Build · building · laptop · 2 parts');
    expect(screen.getByTestId('epic.member.SB-5.waits')).toHaveTextContent('In Plan · Waits for SB-4 until verified');
    expect(screen.getByTestId('epic.member.SB-6.done')).toHaveTextContent("Closed as won't do");
    // What each member waits for in its column, in words: held, an approval.
    expect(screen.getByTestId('epic.member.SB-7.waiting')).toHaveTextContent('In Review · The review failed');
    expect(screen.getByTestId('epic.member.SB-8.waiting')).toHaveTextContent('In Plan · Its plan waits for your approval');
    // A member a station works on says that instead.
    expect(screen.queryByTestId('epic.member.SB-4.waiting')).toBeNull();
    // Remove sits in the row's menu, not on the row.
    expect(screen.queryByTestId('epic.remove.SB-4')).toBeNull();
    // The order: an edge from SB-4 to SB-5 for its wait, not met at a merge; the card says until when.
    const edge = screen.getByTestId('edge.SB-4>SB-5');
    expect(edge.getAttribute('data-until')).toBe('verified');
    expect(edge.getAttribute('data-met')).toBe('false');
    expect(screen.getByTestId('graph.node.SB-4')).toHaveTextContent('Feature · 2 parts');
    expect(screen.getByTestId('graph.after.SB-5')).toHaveTextContent('after SB-4 until verified');
    // An epic runs no station.
    expect(screen.queryByTestId('item.steps')).toBeNull();
    expect(screen.queryByText('Stations')).toBeNull();
    expect(screen.queryByText('Conversation')).toBeNull();
    expect(screen.queryByTestId('item.editContract')).toBeNull();
    // Close and reopen are in the page's menu, not buttons.
    expect(screen.queryByTestId('epic.close')).toBeNull();
    await user.click(screen.getByTestId('epic.menu'));
    expect(screen.getByTestId('epic.close')).toHaveTextContent("Close as won't do");
    expect(screen.queryByTestId('epic.reopen')).toBeNull();
  });

  it('adds a member: the board lists the items of the project free to join (epic=none)', async () => {
    let added = false;
    const board = new FakeBoard()
      .on('GET /items/SB-25', () =>
        epicJson({ members: added ? [...members(), memberJson('SB-10', 'Fare rules', 'plan')] : members() }),
      )
      .on('GET /orgs/SB/items', (r: { query: URLSearchParams }) =>
        r.query.get('epic') === 'none'
          ? [summaryJson({ key: 'SB-10', title: 'Fare rules', epic: null }), summaryJson({ key: 'SB-11', title: 'Seat map', epic: null })]
          : [epicSummaryJson('SB-25'), summaryJson({ key: 'SB-4', epic: inEpic })],
      )
      .on('PUT /items/SB-10/epic', () => {
        added = true;
        return itemJson({ key: 'SB-10', epic: inEpic });
      });
    const { user } = await renderApp(board, '/items/SB-25');
    await user.click(await screen.findByTestId('epic.add'));
    expect(await screen.findByTestId('epic.pick.SB-10')).toBeInTheDocument();
    expect(screen.getByTestId('epic.pick.SB-11')).toBeInTheDocument();
    expect(screen.queryByTestId('epic.pick.SB-4')).toBeNull();
    const query = board.sent('GET /orgs/SB/items')[0].query;
    expect([query.get('project'), query.get('epic')]).toEqual(['main', 'none']);
    await user.click(screen.getByTestId('epic.pick.SB-10'));
    await waitFor(() => expect(board.sent('PUT /items/SB-10/epic')[0]?.body).toEqual({ epic: 'SB-25' }));
    expect(await screen.findByTestId('epic.member.SB-10')).toBeInTheDocument();
  });

  it('says so when no item is free to join', async () => {
    const board = new FakeBoard().on('GET /items/SB-25', epicJson({ members: members() })).on('GET /orgs/SB/items', []);
    const { user } = await renderApp(board, '/items/SB-25');
    await user.click(await screen.findByTestId('epic.add'));
    expect(await screen.findByText('Every item of Main is in an epic already.')).toBeInTheDocument();
    expect(screen.queryByTestId('epic.pick.SB-10')).toBeNull();
  });

  it("offers only the board's moves", async () => {
    const board = new FakeBoard().on('GET /items/SB-25', epicJson({ members: members(), moves: [] }));
    await renderApp(board, '/items/SB-25');
    await screen.findByTestId('epic.goal');
    expect(screen.queryByTestId('epic.menu')).toBeNull();
    expect(screen.queryByTestId('epic.close')).toBeNull();
    expect(screen.queryByTestId('epic.reopen')).toBeNull();
  });

  it('removes a member with a reason', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-25', epicJson({ members: members() }))
      .on('DELETE /items/SB-5/epic', itemJson({ key: 'SB-5', epic: null }));
    const { user } = await renderApp(board, '/items/SB-25');
    await user.click(await screen.findByTestId('epic.member.SB-5.menu'));
    await user.click(screen.getByTestId('epic.remove.SB-5'));
    await user.type(screen.getByTestId('epic.remove.reason'), 'Out of scope for Acme');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() => expect(board.sent('DELETE /items/SB-5/epic')[0]?.body).toEqual({ reason: 'Out of scope for Acme' }));
  });

  it("closes it as won't do with a reason, and reopens it", async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-25', epicJson({ members: members() }))
      .on('POST /items/SB-25/moves', (r: { body: unknown }) =>
        epicJson({ members: members(), state: (r.body as { to: string }).to === 'close' ? 'wont_do' : 'open' }),
      );
    const { user } = await renderApp(board, '/items/SB-25');
    await user.click(await screen.findByTestId('epic.menu'));
    await user.click(screen.getByTestId('epic.close'));
    await user.type(screen.getByTestId('reason.field'), 'Acme went elsewhere');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() =>
      expect(board.sent('POST /items/SB-25/moves')[0]?.body).toEqual({ to: 'close', reason: 'Acme went elsewhere' }),
    );
    await waitFor(() => expect(screen.getByTestId('epic.state')).toHaveTextContent("Won't do"));
    // A won't-do epic takes no member until reopened.
    expect(screen.getByTestId('epic.add')).toBeDisabled();
    await user.click(screen.getByTestId('epic.menu'));
    expect(screen.queryByTestId('epic.close')).toBeNull();
    await user.click(screen.getByTestId('epic.reopen'));
    await waitFor(() => expect(board.sent('POST /items/SB-25/moves')[1]?.body).toEqual({ to: 'open' }));
    await waitFor(() => expect(screen.getByTestId('epic.state')).toHaveTextContent('Open'));
    await user.click(screen.getByTestId('epic.menu'));
    expect(screen.getByTestId('epic.close')).toBeInTheDocument();
  });
});

describe('the epic page, grouped', () => {
  it('groups the members: needs you, moving, waiting on another member, done', async () => {
    const board = new FakeBoard().on('GET /items/SB-25', epicJson({ members: members() }));
    await renderApp(board, '/items/SB-25');
    await screen.findByTestId('epic.members');
    const groups = [...screen.getByTestId('epic.members').querySelectorAll('[data-testid^="epic.group."]')].map((e) =>
      e.getAttribute('data-testid'),
    );
    expect(groups).toEqual(['epic.group.needsYou', 'epic.group.moving', 'epic.group.waiting', 'epic.group.done']);
    const keysIn = (g: string) =>
      [...screen.getByTestId(`epic.group.${g}`).querySelectorAll('[data-testid^="epic.member."]')]
        .map((e) => e.getAttribute('data-testid')!)
        .filter((id) => id.split('.').length === 3)
        .map((id) => id.split('.')[2]);
    expect(keysIn('needsYou')).toEqual(['SB-7', 'SB-8']);
    expect(keysIn('moving')).toEqual(['SB-4']);
    expect(keysIn('waiting')).toEqual(['SB-5']);
    expect(keysIn('done')).toEqual(['SB-6']);
    expect(screen.getByTestId('epic.group.needsYou')).toHaveTextContent('Needs you 2');
    expect(screen.getByTestId('epic.group.waiting')).toHaveTextContent('Waiting on someone else 1');
  });

  it('hides empty groups', async () => {
    const board = new FakeBoard().on('GET /items/SB-25', epicJson({ members: [memberJson('SB-4', 'Bookings feed', 'plan')] }));
    await renderApp(board, '/items/SB-25');
    expect(await screen.findByTestId('epic.group.moving')).toBeInTheDocument();
    for (const g of ['needsYou', 'waiting', 'done']) expect(screen.queryByTestId(`epic.group.${g}`)).toBeNull();
  });

  it('says how many need you, opens the first of them, and the decisions they wait on', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-25', epicJson({ members: members() }))
      .on('GET /items/SB-7', itemJson({ key: 'SB-7', epic: inEpic }))
      .on('GET /orgs/SB/decisions', [orgDecisionJson({ item: 'SB-8' }), orgDecisionJson({ id: 'd-2', item: 'SB-99' })]);
    const { user } = await renderApp(board, '/items/SB-25');
    const callout = await screen.findByTestId('epic.needsYou');
    expect(callout).toHaveTextContent('2 need you');
    expect(await within(callout).findByTestId('epic.needsYou.decisions')).toHaveTextContent('1 decision to answer');
    await user.click(within(callout).getByTestId('epic.needsYou.first'));
    await waitFor(() => expect(window.location.hash).toBe('#/items/SB-7'));
  });

  it("SB-47's shape: needs you starts with the member three others wait for, on the page and on the card", async () => {
    const after4 = ['SB-5', 'SB-20', 'SB-22'];
    const keys = ['SB-24', 'SB-23', 'SB-22', 'SB-21', 'SB-20', 'SB-19', 'SB-18', 'SB-17', 'SB-5', 'SB-4'];
    const held = { kind: 'held', station: 'triage', verdict: 'needs_human' };
    const approval = { kind: 'approval', station: 'plan', verdict: null };
    const sb47 = { key: 'SB-47', title: 'Client integration' };
    const detail = keys.map((k) =>
      memberJson(k, `Title ${k}`, 'plan', {
        waiting: k === 'SB-4' ? approval : held,
        blocked: after4.includes(k),
        waits: after4.includes(k) ? [{ key: 'SB-4', until: 'merged', reached: false }] : [],
      }),
    );
    const progress = progressJson({ total: 10, closed_done: 0, closed_wont_do: 0, held: 9, by_state: { plan: 10 } });
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/items', [
        epicSummaryJson('SB-47', { progress, in_columns: false }),
        ...keys.map((k) =>
          summaryJson({
            key: k,
            title: `Title ${k}`,
            state: 'plan',
            epic: sb47,
            waiting: k === 'SB-4' ? { kind: 'approval', station: 'plan' } : held,
            blocked: after4.includes(k),
            blocked_by: after4.includes(k) ? [{ key: 'SB-4', title: '', state: 'plan', until: 'merged', reached: false }] : [],
          }),
        ),
      ])
      .on('GET /items/SB-47', epicJson({ key: 'SB-47', members: detail, progress }))
      .on('GET /orgs/SB/decisions', []);
    const { user } = await renderApp(board);
    const card = await screen.findByTestId('card.epic.SB-47');
    const rows = [...card.querySelectorAll('[data-testid^="card.epic.SB-47.member."]')]
      .map((e) => e.getAttribute('data-testid')!)
      .filter((id) => id.split('.').length === 5)
      .map((id) => id.split('.')[4]);
    expect(rows).toEqual(['SB-4', 'SB-24', 'SB-23', 'SB-22', 'SB-21']);
    await user.click(card);
    const callout = await screen.findByTestId('epic.needsYou');
    expect(callout).toHaveTextContent('10 need you');
    expect(within(callout).getByTestId('epic.needsYou.first')).toHaveTextContent('Start with SB-4');
    const group = [...screen.getByTestId('epic.group.needsYou').querySelectorAll('[data-testid^="epic.member."]')]
      .map((e) => e.getAttribute('data-testid')!)
      .filter((id) => id.split('.').length === 3)
      .map((id) => id.split('.')[2]);
    expect(group).toEqual(['SB-4', 'SB-24', 'SB-23', 'SB-22', 'SB-21', 'SB-20', 'SB-19', 'SB-18', 'SB-17', 'SB-5']);
  });

  it('no callout when nobody is needed, and no decisions button without open decisions', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-25', epicJson({ members: [memberJson('SB-8', 'Settlement report', 'plan', { waiting: { kind: 'approval', station: 'spec', verdict: null } })], progress: progressJson({ total: 1, closed_done: 0, closed_wont_do: 0, held: 0, by_state: { spec: 1 } }) }))
      .on('GET /orgs/SB/decisions', []);
    await renderApp(board, '/items/SB-25');
    const callout = await screen.findByTestId('epic.needsYou');
    expect(callout).toHaveTextContent('1 needs you');
    expect(within(callout).queryByTestId('epic.needsYou.decisions')).toBeNull();
    expect(screen.getByTestId('epic.member.SB-8.waiting')).toHaveTextContent('Its spec waits for your approval');
  });

  it("moves a member to another epic from its row's menu: one PUT with the reason", async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-25', epicJson({ members: members() }))
      .on('GET /orgs/SB/items', [
        epicSummaryJson('SB-25'),
        epicSummaryJson('SB-26', { title: 'Other goal' }),
        epicSummaryJson('SB-27', { title: 'Dropped', state: 'wont_do' }),
      ])
      .on('PUT /items/SB-5/epic', itemJson({ key: 'SB-5', epic: { key: 'SB-26', title: 'Other goal' } }));
    const { user } = await renderApp(board, '/items/SB-25');
    await user.click(await screen.findByTestId('epic.member.SB-5.menu'));
    expect(screen.getByTestId('epic.remove.SB-5')).toHaveTextContent('Remove from epic');
    await user.click(screen.getByTestId('epic.move.SB-5'));
    expect(await screen.findByTestId('epic.choose.SB-26')).toBeInTheDocument();
    expect(screen.queryByTestId('epic.choose.SB-25')).toBeNull();
    expect(screen.queryByTestId('epic.choose.SB-27')).toBeNull();
    await user.click(screen.getByTestId('epic.choose.SB-26'));
    await user.type(screen.getByTestId('epic.remove.reason'), 'It serves the other goal');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() =>
      expect(board.sent('PUT /items/SB-5/epic')[0]?.body).toEqual({ epic: 'SB-26', reason: 'It serves the other goal' }),
    );
    expect(board.requests.some((r) => r.method === 'DELETE')).toBe(false);
  });

  it('does not repeat "Goal:" when the body starts with it', async () => {
    const board = new FakeBoard().on('GET /items/SB-25', { ...epicJson({ members: members() }), body: '**Goal:** Connect Acme end to end.' });
    await renderApp(board, '/items/SB-25');
    const goal = await screen.findByTestId('epic.goal');
    expect(goal).toHaveTextContent('Connect Acme end to end.');
    expect(goal).not.toHaveTextContent('Goal:');
  });

  it('the order: roots on top, dependents below, the unlinked members apart', async () => {
    const chain = [
      memberJson('SB-20', 'Ticket sync', 'plan', { blocked: true, waits: [{ key: 'SB-4', until: 'merged', reached: false }] }),
      memberJson('SB-9', 'Unrelated', 'plan'),
      memberJson('SB-5', 'Refunds feed', 'plan', { blocked: true, waits: [{ key: 'SB-4', until: 'merged', reached: false }] }),
      memberJson('SB-22', 'Seat sync', 'plan', { blocked: true, waits: [{ key: 'SB-4', until: 'merged', reached: false }, { key: 'OUT-1', until: 'merged', reached: false }] }),
      memberJson('SB-4', 'Bookings feed', 'spec'),
    ];
    const board = new FakeBoard().on('GET /items/SB-25', epicJson({ members: chain }));
    await renderApp(board, '/items/SB-25');
    const top = await screen.findByTestId('epic.order.layer.0');
    expect(within(top).getByTestId('graph.node.SB-4')).toBeInTheDocument();
    const next = screen.getByTestId('epic.order.layer.1');
    expect([...next.querySelectorAll('[data-testid^="graph.node."]')].map((e) => e.getAttribute('data-testid'))).toEqual([
      'graph.node.SB-20',
      'graph.node.SB-5',
      'graph.node.SB-22',
    ]);
    expect(screen.getByTestId('graph.after.SB-22')).toHaveTextContent('after SB-4 until merged');
    expect(screen.queryByTestId('graph.node.SB-9')).toBeNull();
    const unlinked = screen.getByTestId('epic.order.unlinked');
    expect(unlinked).toHaveTextContent('No order: these can go in any order');
    expect(within(unlinked).getByTestId('epic.order.unlinked.SB-9')).toHaveTextContent('Unrelated');
    expect(within(unlinked).queryByTestId('epic.order.unlinked.SB-4')).toBeNull();
    expect(screen.getAllByTestId(/^edge\./).map((e) => e.getAttribute('data-testid'))).toEqual([
      'edge.SB-4>SB-20',
      'edge.SB-4>SB-5',
      'edge.SB-4>SB-22',
    ]);
  });
});

describe('layoutOrder', () => {
  const m = (key: string, waits: string[] = []) =>
    decodeEpicMember(memberJson(key, key, 'plan', { waits: waits.map((k) => ({ key: k, until: 'merged', reached: false })) }));

  it('puts the roots first and each dependent one row below its deepest blocker', () => {
    expect(layoutOrder([m('C', ['B']), m('B', ['A']), m('X'), m('A'), m('D', ['A', 'C'])])).toEqual({
      layers: [['A'], ['B'], ['C'], ['D']],
      unlinked: ['X'],
    });
  });

  it('a dependent sits under the members it waits for', () => {
    const { layers } = layoutOrder([m('A'), m('B'), m('A2', ['B']), m('A1', ['A'])]);
    expect(layers).toEqual([['A', 'B'], ['A1', 'A2']]);
  });

  it('waits outside the epic and circles count as none', () => {
    expect(layoutOrder([m('A', ['OUT-1']), m('B', ['C']), m('C', ['B'])])).toEqual({ layers: [['C'], ['B']], unlinked: ['A'] });
    expect(layoutOrder([m('A'), m('B')])).toEqual({ layers: [], unlinked: ['A', 'B'] });
  });
});

describe('goalText', () => {
  it.each([
    ['**Goal:** Connect Acme', 'Connect Acme'],
    ['**Goal**: Connect Acme', 'Connect Acme'],
    ['Goal: Connect Acme', 'Connect Acme'],
    ['## Goal\nConnect Acme', 'Connect Acme'],
    ['Goals matter: keep this', 'Goals matter: keep this'],
    ['Connect Acme. Goal: none', 'Connect Acme. Goal: none'],
  ])('%j → %j', (body, goal) => expect(goalText(body)).toBe(goal));
});

describe("a member's page", () => {
  it('links its epic and takes it out with a reason', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-4', itemJson({ key: 'SB-4', epic: inEpic }))
      .on('GET /items/SB-25', epicJson({ members: members() }))
      .on('DELETE /items/SB-4/epic', itemJson({ key: 'SB-4', epic: null }));
    const { user } = await renderApp(board, '/items/SB-4');
    expect(await screen.findByTestId('item.epic')).toHaveTextContent('Epic: SB-25 Acme integration');
    await user.click(screen.getByTestId('item.epic.remove'));
    await user.type(screen.getByTestId('epic.remove.reason'), 'Belongs to no goal');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() => expect(board.sent('DELETE /items/SB-4/epic')[0]?.body).toEqual({ reason: 'Belongs to no goal' }));
    expect(await screen.findByTestId('item.epic.set')).toHaveTextContent('Add to an epic');
    expect(screen.queryByTestId('item.epic')).toBeNull();
  });

  it('the link opens the epic', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-4', itemJson({ key: 'SB-4', epic: inEpic }))
      .on('GET /items/SB-25', epicJson({ members: members() }));
    const { user } = await renderApp(board, '/items/SB-4');
    await user.click(await screen.findByTestId('item.epic'));
    expect(await screen.findByTestId('epic.goal')).toBeInTheDocument();
  });

  it('sets the epic from the open epics of its project', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-1', itemJson({ key: 'SB-1', epic: null }))
      .on('GET /orgs/SB/items', [
        epicSummaryJson('SB-25'),
        epicSummaryJson('SB-27', { title: 'Dropped goal', state: 'wont_do' }),
        summaryJson({ key: 'SB-1', epic: null }),
      ])
      .on('PUT /items/SB-1/epic', itemJson({ key: 'SB-1', epic: inEpic }));
    const { user } = await renderApp(board, '/items/SB-1');
    await user.click(await screen.findByTestId('item.epic.set'));
    expect(await screen.findByTestId('epic.choose.SB-25')).toBeInTheDocument();
    expect(screen.queryByTestId('epic.choose.SB-27')).toBeNull();
    expect(screen.queryByTestId('epic.choose.SB-1')).toBeNull();
    await user.click(screen.getByTestId('epic.choose.SB-25'));
    await waitFor(() => expect(board.sent('PUT /items/SB-1/epic')[0]?.body).toEqual({ epic: 'SB-25' }));
    expect(await screen.findByTestId('item.epic')).toHaveTextContent('Epic: SB-25 Acme integration');
  });

  it('changing the epic is one request, with the reason it leaves the old one', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-4', itemJson({ key: 'SB-4', epic: inEpic }))
      .on('GET /orgs/SB/items', [epicSummaryJson('SB-25'), epicSummaryJson('SB-26', { title: 'Other goal' })])
      .on('PUT /items/SB-4/epic', itemJson({ key: 'SB-4', epic: { key: 'SB-26', title: 'Other goal' } }));
    const { user } = await renderApp(board, '/items/SB-4');
    await user.click(await screen.findByTestId('item.epic.set'));
    expect(screen.queryByTestId('epic.choose.SB-25')).toBeNull();
    await user.click(await screen.findByTestId('epic.choose.SB-26'));
    await user.type(screen.getByTestId('epic.remove.reason'), 'It serves the other goal');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() =>
      expect(board.sent('PUT /items/SB-4/epic')[0]?.body).toEqual({ epic: 'SB-26', reason: 'It serves the other goal' }),
    );
    expect(board.sent('PUT /items/SB-4/epic')).toHaveLength(1);
    expect(board.requests.some((r) => r.method === 'DELETE')).toBe(false);
    expect(await screen.findByTestId('item.epic')).toHaveTextContent('Epic: SB-26 Other goal');
  });

  it('a part offers no epic', async () => {
    const board = new FakeBoard().on(
      'GET /items/SB-2.1',
      itemJson({
        key: 'SB-2.1',
        epic: null,
        part_of: { key: 'SB-2', title: 'Split', number: 1, repository: 'api', tasks: '', stack: null, behind: false, base: null },
      }),
    );
    await renderApp(board, '/items/SB-2.1');
    await screen.findByTestId('item.partOf');
    expect(screen.queryByTestId('item.epic.set')).toBeNull();
  });
});

describe('filing an epic', () => {
  it('sends kind epic with a title, a goal and a project, and no space when none is chosen', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson(), projectJson('gym', 'Gym')])
      .on('GET /orgs/SB/spaces', [spaceJson()])
      .on('POST /orgs/SB/items', epicJson({ key: 'SB-31' }))
      .on('GET /items/SB-31', epicJson({ key: 'SB-31' }));
    const { user } = await renderApp(board, '/items/new');
    await screen.findByTestId('newitem.space');
    await user.click(screen.getByTestId('newitem.kind.epic'));
    // an epic may name a space; internal by default.
    expect(screen.getByTestId('newitem.space')).toHaveValue('');
    expect(screen.queryByTestId('newitem.attach')).toBeNull();
    await user.type(screen.getByTestId('newitem.title'), 'Acme integration');
    await user.type(screen.getByTestId('newitem.body'), 'Bookings and refunds');
    await user.selectOptions(screen.getByTestId('newitem.project'), 'gym');
    await user.click(screen.getByTestId('newitem.submit'));
    await waitFor(() =>
      expect(board.sent('POST /orgs/SB/items')[0]?.body).toEqual({
        title: 'Acme integration',
        body: 'Bookings and refunds',
        kind: 'epic',
        project: 'gym',
      }),
    );
    expect(await screen.findByTestId('epic.goal')).toBeInTheDocument();
  });

  it('files an epic for a space', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/spaces', [spaceJson()])
      .on('POST /orgs/SB/items', epicJson({ key: 'SB-31' }))
      .on('GET /items/SB-31', epicJson({ key: 'SB-31' }));
    const { user } = await renderApp(board, '/items/new');
    await user.selectOptions(await screen.findByTestId('newitem.space'), 'space-1');
    await user.click(screen.getByTestId('newitem.kind.epic'));
    await user.type(screen.getByTestId('newitem.title'), 'Goal');
    await user.click(screen.getByTestId('newitem.submit'));
    await waitFor(() => expect(board.sent('POST /orgs/SB/items')[0]?.body).toMatchObject({ kind: 'epic', space_id: 'space-1' }));
  });
});

describe('reporters and testers', () => {
  it.each(['reporter', 'tester'] as const)('a %s sees no epic: no chip, no lane, no epic kind, no link', async (role) => {
    // The board sends them no epic and no `epic` field.
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/items', [summaryJson({ key: 'SB-4' }), summaryJson({ key: 'SB-1' })])
      .on('GET /items/SB-4', itemJson({ key: 'SB-4' }));
    const { user } = await renderApp(board, '/', role);
    await screen.findByTestId('card.SB-4');
    expect(screen.queryByTestId('filter.epic')).toBeNull();
    expect(screen.queryByTestId('board.epics')).toBeNull();
    await user.click(screen.getByTestId('card.SB-4'));
    await screen.findByText('Statement totals overflow', { selector: 'h2' });
    expect(screen.queryByTestId('item.epic')).toBeNull();
    expect(screen.queryByTestId('item.epic.set')).toBeNull();
    await user.click(screen.getByRole('button', { name: /back/i }));
    await user.click(await screen.findByTestId('items.new'));
    await screen.findByTestId('newitem.title');
    expect(screen.queryByTestId('newitem.kind.epic')).toBeNull();
    expect(screen.getByTestId('newitem.kind.bug')).toBeInTheDocument();
  });

  it("a member of their space's epic links it, and offers no change", async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-4', itemJson({ key: 'SB-4', epic: inEpic }))
      .on('GET /items/SB-25', epicJson({ members: [memberJson('SB-4', 'Bookings feed', 'plan')], moves: [], space: spaceJson() }));
    const { user } = await renderApp(board, '/items/SB-4', 'reporter');
    expect(await screen.findByTestId('item.epic')).toHaveTextContent('Epic: SB-25 Acme integration');
    expect(screen.queryByTestId('item.epic.set')).toBeNull();
    expect(screen.queryByTestId('item.epic.remove')).toBeNull();
    await user.click(screen.getByTestId('item.epic'));
    expect(await screen.findByTestId('epic.goal')).toBeInTheDocument();
  });

  it.each(['reporter', 'tester'] as const)("a %s reads their space's epic: its card on the board, its page without staff actions", async (role) => {
    const space = spaceJson();
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/items', [
        epicSummaryJson('SB-25', { space, in_columns: false, progress: progressJson({ total: 1, closed_done: 0, closed_wont_do: 0, held: 0, by_state: { plan: 1 } }) }),
        summaryJson({ key: 'SB-4', title: 'Bookings feed', epic: inEpic }),
      ])
      .on(
        'GET /items/SB-25',
        epicJson({
          members: [memberJson('SB-4', 'Bookings feed', 'plan')],
          moves: [],
          space,
          progress: progressJson({ total: 1, closed_done: 0, closed_wont_do: 0, held: 0, by_state: { plan: 1 } }),
        }),
      );
    const { user } = await renderApp(board, '/', role);
    const card = await screen.findByTestId('card.epic.SB-25');
    expect(screen.getByTestId('card.epic.SB-25.member.SB-4')).toBeInTheDocument();
    expect(screen.queryByTestId('card.SB-4')).toBeNull();
    // They filter by the epic they read too.
    expect(screen.getByTestId('filter.epic')).toBeInTheDocument();
    await user.click(card);
    expect(await screen.findByTestId('epic.goal')).toBeInTheDocument();
    expect(screen.getByTestId('item.space')).toHaveTextContent('Acme Travel');
    expect(screen.getByTestId('epic.readOnly')).toBeInTheDocument();
    expect(screen.getByTestId('epic.member.SB-4')).toHaveTextContent('Bookings feed');
    for (const id of ['epic.add', 'epic.menu', 'epic.member.SB-4.menu', 'epic.needsYou', 'item.moveSpace', 'item.moveProject']) {
      expect(screen.queryByTestId(id)).toBeNull();
    }
    // No staff-only read on their behalf.
    expect(board.requests.some((r) => r.path === '/orgs/SB/decisions')).toBe(false);
  });
});

describe('needs you depends on who is looking', () => {
  it("a reporter's epic: their answer needs them, a held member waits for staff", async () => {
    const space = spaceJson();
    const board = new FakeBoard().on(
      'GET /items/SB-25',
      epicJson({
        members: [
          memberJson('SB-4', 'Bookings feed', 'plan', { waiting: { kind: 'reporter' }, needs_you: true }),
          memberJson('SB-5', 'Refunds feed', 'review', { waiting: { kind: 'held', station: 'check', verdict: 'fail' }, needs_you: false }),
          memberJson('SB-6', 'Export', 'spec', { waiting: { kind: 'approval', station: 'spec' }, needs_you: false }),
        ],
        moves: [],
        space,
        progress: progressJson({ total: 3, closed_done: 0, closed_wont_do: 0, held: 1, needs_you: 1, by_state: { plan: 1, spec: 1, review: 1 } }),
      }),
    );
    await renderApp(board, '/items/SB-25', 'reporter');
    await screen.findByTestId('epic.members');
    expect(screen.getByTestId('epic.progress')).toHaveTextContent('1 needs you · 2 waiting · 0 of 3 done');
    const keysIn = (g: string) =>
      [...screen.getByTestId(`epic.group.${g}`).querySelectorAll('[data-testid^="epic.member."]')]
        .map((e) => e.getAttribute('data-testid')!)
        .filter((id) => id.split('.').length === 3)
        .map((id) => id.split('.')[2]);
    expect(keysIn('needsYou')).toEqual(['SB-4']);
    expect(keysIn('waiting')).toEqual(['SB-5', 'SB-6']);
    expect(screen.getByTestId('epic.member.SB-4')).toHaveTextContent('Waits for your answer');
    expect(screen.getByTestId('epic.member.SB-5')).toHaveTextContent('The check failed, waiting for staff');
    expect(screen.getByTestId('epic.member.SB-6')).toHaveTextContent("Its spec waits for staff's approval");
    // The callout is theirs too, without the staff's decisions.
    const callout = screen.getByTestId('epic.needsYou');
    expect(callout).toHaveTextContent('1 needs you');
    expect(callout).toHaveTextContent('They wait for your answer or your test.');
    expect(within(callout).queryByTestId('epic.needsYou.decisions')).toBeNull();
    expect(board.requests.some((r) => r.path === '/orgs/SB/decisions')).toBe(false);
  });

  it("staff: the reporter's answer waits for the reporter, not for them", async () => {
    const board = new FakeBoard().on(
      'GET /items/SB-25',
      epicJson({
        members: [memberJson('SB-4', 'Bookings feed', 'plan', { waiting: { kind: 'reporter' } })],
        progress: progressJson({ total: 1, closed_done: 0, closed_wont_do: 0, held: 0, by_state: { plan: 1 } }),
      }),
    );
    await renderApp(board, '/items/SB-25');
    expect(await screen.findByTestId('epic.group.waiting')).toHaveTextContent('Waiting for the reporter to answer');
    expect(screen.queryByTestId('epic.group.needsYou')).toBeNull();
    expect(screen.queryByTestId('epic.needsYou')).toBeNull();
  });

  it.each(['staff', 'reporter'] as const)('the board: the %s marks and filters what needs them', async (role) => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/items', [
        summaryJson({ key: 'SB-1', title: 'Asks', state: 'plan', waiting: { kind: 'reporter' }, needs_you: role === 'reporter' }),
        summaryJson({ key: 'SB-2', title: 'Held', state: 'review', waiting: { kind: 'held', station: 'check', verdict: 'fail' }, needs_you: role === 'staff' }),
        summaryJson({ key: 'SB-3', title: 'Quiet', state: 'build' }),
      ]);
    const { user } = await renderApp(board, '/', role);
    await screen.findByTestId('card.SB-1');
    expect(screen.getByTestId('card.waiting.SB-1')).toHaveTextContent(
      role === 'reporter' ? 'Waits for your answer' : 'Waiting for the reporter',
    );
    expect(screen.getByTestId('card.waiting.SB-2')).toHaveTextContent(
      role === 'staff' ? 'Held by the check: fail' : 'Held by the check: fail · waiting for staff',
    );
    await user.click(screen.getByTestId('filter.needsYou'));
    expect(screen.getByTestId('filter.needsYou')).toHaveAttribute('aria-pressed', 'true');
    const mine = role === 'reporter' ? 'SB-1' : 'SB-2';
    expect(await screen.findByTestId(`card.${mine}`)).toBeInTheDocument();
    for (const k of ['SB-1', 'SB-2', 'SB-3'].filter((k) => k !== mine)) expect(screen.queryByTestId(`card.${k}`)).toBeNull();
    await user.click(screen.getByTestId('filter.needsYou'));
    expect(await screen.findByTestId('card.SB-3')).toBeInTheDocument();
  });
});

describe('spaces', () => {
  it('staff move an item to a space from its page, and back to internal', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-1', itemJson({ key: 'SB-1' }))
      .on('GET /orgs/SB/spaces', [spaceJson(), spaceJson('space-2', 'Globex')])
      .on('PUT /items/SB-1/space', (r: { body: unknown }) => {
        const to = (r.body as { space_id: string | null }).space_id;
        return { ...itemJson({ key: 'SB-1' }), space: to == null ? null : spaceJson('space-2', 'Globex') };
      });
    const { user } = await renderApp(board, '/items/SB-1');
    expect(await screen.findByTestId('item.space')).toHaveTextContent('Acme Travel');
    await user.click(screen.getByTestId('item.moveSpace'));
    await user.click(await screen.findByTestId('spaceTo.space-2'));
    await waitFor(() => expect(board.sent('PUT /items/SB-1/space')[0]?.body).toEqual({ space_id: 'space-2' }));
    expect(await screen.findByTestId('item.space')).toHaveTextContent('Globex');
    await user.click(screen.getByTestId('item.moveSpace'));
    await user.click(await screen.findByTestId('spaceTo.internal'));
    await waitFor(() => expect(board.sent('PUT /items/SB-1/space')[1]?.body).toEqual({ space_id: null }));
    expect(await screen.findByTestId('item.space')).toHaveTextContent('Internal');
  });

  it("staff give an epic a space; its page says the space", async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-25', epicJson({ members: members() }))
      .on('GET /orgs/SB/spaces', [spaceJson()])
      .on('PUT /items/SB-25/space', epicJson({ members: members(), space: spaceJson() }));
    const { user } = await renderApp(board, '/items/SB-25');
    expect(await screen.findByTestId('item.space')).toHaveTextContent('Internal');
    await user.click(screen.getByTestId('item.moveSpace'));
    await user.click(await screen.findByTestId('spaceTo.space-1'));
    await waitFor(() => expect(board.sent('PUT /items/SB-25/space')[0]?.body).toEqual({ space_id: 'space-1' }));
    expect(await screen.findByTestId('item.space')).toHaveTextContent('Acme Travel');
  });

  it('a part offers no move to a space', async () => {
    const board = new FakeBoard().on(
      'GET /items/SB-2.1',
      itemJson({
        key: 'SB-2.1',
        part_of: { key: 'SB-2', title: 'Split', number: 1, repository: 'api', tasks: '', stack: null, behind: false, base: null },
      }),
    );
    await renderApp(board, '/items/SB-2.1');
    await screen.findByTestId('item.partOf');
    expect(screen.queryByTestId('item.moveSpace')).toBeNull();
  });
});

describe('progress', () => {
  it('a done epic says so and offers close only', async () => {
    const board = new FakeBoard().on(
      'GET /items/SB-25',
      epicJson({
        state: 'done',
        members: [memberJson('SB-4', 'Bookings feed', 'close', { outcome: 'done' })],
        progress: progressJson({ total: 1, closed_done: 1, closed_wont_do: 0, held: 0, by_state: {} }),
      }),
    );
    await renderApp(board, '/items/SB-25');
    expect(await screen.findByTestId('epic.progress')).toHaveTextContent('1 of 1 done');
    expect(screen.getByTestId('epic.state')).toHaveTextContent('Done');
    expect(screen.queryByTestId('epic.needsYou')).toBeNull();
    expect(screen.getByTestId('epic.group.done')).toBeInTheDocument();
    for (const g of ['needsYou', 'moving', 'waiting']) expect(screen.queryByTestId(`epic.group.${g}`)).toBeNull();
    // No waits between members: one sentence, no graph.
    expect(screen.queryByTestId('epic.graph')).toBeNull();
    expect(screen.getByTestId('epic.graph.none')).toHaveTextContent('they can go in any order');
    expect(screen.queryByTestId('epic.order.unlinked')).toBeNull();
  });
});
