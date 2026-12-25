import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard, Reply } from '../../test/fake-board';
import {
  decisionJson,
  itemJson,
  orgDecisionJson,
  projectJson,
  specV3ArtifactJson,
  summaryJson,
} from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import type { Json } from '../../api/models';
import { formatTime } from '../../shared/lib/format';

afterEach(() => cleanup());

const answered = (o: { id: string; choice?: number | null; other?: string | null; note?: string | null }) =>
  orgDecisionJson({
    id: o.id,
    status: 'answered',
    answer: {
      choice: o.choice ?? null,
      other: o.other ?? null,
      note: o.note ?? null,
      by: { name: 'Kim' },
      at: '2026-10-21T09:00:00Z',
    },
  });

const plan = { station: 'plan', artifact_id: 'art-plan', verdict: 'pass', summary: 'Three steps.', at: '2026-10-21T08:00:00Z' };

describe('the Decisions page', () => {
  it('lists the open decisions with their item, station, question and age; the nav counts them', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/decisions', (r: { query: URLSearchParams }) =>
        r.query.get('status') === 'answered'
          ? [answered({ id: 'd-9', choice: 1, note: 'Keep the number' })]
          : [orgDecisionJson({ id: 'd-1', blocking: true }), orgDecisionJson({ id: 'd-2', item: 'AC-4' })],
      );
    const { user } = await renderApp(board, '/decisions');
    const list = await screen.findByTestId('decisions.list');
    // Each stands under its item.
    const group = within(list).getByTestId('decisions.group.AC-1');
    expect(within(group).getByTestId('decisions.group.AC-1.item')).toHaveTextContent('AC-1');
    expect(within(group).getByTestId('decisions.group.AC-1.item')).toHaveTextContent('Statement totals overflow');
    const first = within(group).getByTestId('decision.d-1');
    expect(first).toHaveTextContent('Plan');
    expect(first).toHaveTextContent('Blocking');
    expect(first).toHaveTextContent('ADR-0037 is taken: which number?');
    expect(first).toHaveTextContent('The spec names the ADR it adds.');
    expect(first).toHaveTextContent(/asked .*ago|asked just now/);
    expect(within(within(list).getByTestId('decisions.group.AC-4')).getByTestId('decision.d-2')).toHaveTextContent(
      'Answer before approving',
    );
    expect(screen.getByTestId('nav.decisions')).toBeInTheDocument();
    expect(await screen.findByTestId('nav.decisions.badge')).toHaveTextContent('2');
    // The recommended option is marked and chosen to start with; its effect shows.
    expect(screen.getByTestId('decision.d-1.option.0')).toBeChecked();
    expect(first).toHaveTextContent('Recommended');
    expect(first).toHaveTextContent('The next free number');

    // History: the answer, who, when and the note.
    await user.click(screen.getByTestId('decisions.status.answered'));
    const past = await screen.findByTestId('decision.d-9');
    expect(past).toHaveTextContent('Answer: Confirm ADR-0037');
    expect(past).toHaveTextContent('by Kim');
    expect(past).toHaveTextContent('Note: Keep the number');
    expect(screen.queryByTestId('decision.d-9.answer')).toBeNull();
    expect(board.sent('GET /orgs/AC/decisions').some((r) => r.query.get('status') === 'answered')).toBe(true);
  });

  it('says when nothing is open, and opens a decision’s item', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/decisions', (r: { query: URLSearchParams }) =>
        r.query.get('status') === 'dropped' ? [] : [orgDecisionJson({ id: 'd-1' })],
      )
      .on('GET /items/AC-1', itemJson());
    const { user } = await renderApp(board, '/decisions?status=dropped');
    expect(await screen.findByTestId('decisions.empty')).toHaveTextContent('No dropped decisions');
    await user.click(screen.getByTestId('decisions.status.open'));
    await user.click(await screen.findByTestId('decisions.group.AC-1.item'));
    expect(await screen.findByText('Statement totals overflow', { selector: 'h2' })).toBeInTheDocument();
  });

  it('answering a choice sends its index; a blocking answer says the station runs again', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/decisions', [orgDecisionJson({ id: 'd-1', blocking: true })])
      .on(
        'POST /items/AC-1/decisions/d-1/answer',
        itemJson({ jobs: [{ station: 'plan', status: 'queued', created_at: '2026-10-21T09:00:00Z' }] }),
      );
    const { user } = await renderApp(board, '/decisions');
    await user.click(await screen.findByTestId('decision.d-1.option.1'));
    await user.click(screen.getByTestId('decision.d-1.answer'));
    await waitFor(() => expect(board.sent('POST /items/AC-1/decisions/d-1/answer')[0]?.body).toEqual({ choice: 1 }));
    expect(await screen.findByText('Answered. The plan runs again with your answer.')).toBeInTheDocument();
    // The list and the badge are read again.
    await waitFor(() => expect(board.sent('GET /orgs/AC/decisions').length).toBeGreaterThan(1));
  });
});

describe('decisions on an item', () => {
  it('answers with their own text, a note and a lesson', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ decisions: [decisionJson({ id: 'd-1', blocking: true })] }))
      .on('POST /items/AC-1/decisions/d-1/answer', itemJson());
    const { user } = await renderApp(board, '/items/AC-1');
    const section = await screen.findByTestId('item.decisions');
    expect(section).toHaveTextContent('Blocking');
    // Nothing written yet: Other cannot be sent.
    await user.click(within(section).getByLabelText('Other'));
    expect(screen.getByTestId('decision.d-1.answer')).toBeDisabled();
    await user.type(screen.getByTestId('decision.d-1.other'), 'ADR-0041');
    await user.type(screen.getByTestId('decision.d-1.note'), 'Both are taken');
    await user.click(screen.getByTestId('decision.d-1.lesson'));
    await user.click(screen.getByTestId('decision.d-1.answer'));
    await waitFor(() =>
      expect(board.sent('POST /items/AC-1/decisions/d-1/answer')[0]?.body).toEqual({
        other: 'ADR-0041',
        note: 'Both are taken',
        lesson: true,
      }),
    );
    // The item it answered has no open decision left.
    await waitFor(() => expect(screen.queryByTestId('item.decisions')).toBeNull());
  });

  it('keeps answered ones in a collapsed history', async () => {
    const board = new FakeBoard().on(
      'GET /items/AC-1',
      itemJson({
        decisions: [
          decisionJson({ id: 'd-1' }),
          decisionJson({
            id: 'd-0',
            status: 'answered',
            answer: { choice: null, other: 'ADR-0041', note: null, by: { name: 'Kim' }, at: '2026-10-21T09:00:00Z' },
          }),
        ],
      }),
    );
    await renderApp(board, '/items/AC-1');
    const history = await screen.findByTestId('decisions.history');
    expect(history).not.toHaveAttribute('open');
    expect(history).toHaveTextContent('1 earlier decision');
    expect(within(history).getByTestId('decision.d-0')).toHaveTextContent('Answer: ADR-0041');
    expect(screen.getByTestId('decision.d-1.answer')).toBeInTheDocument();
  });

  it('a refusal shows the board’s message', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ decisions: [decisionJson({ id: 'd-1' })] }))
      .on(
        'POST /items/AC-1/decisions/d-1/answer',
        new Reply(409, { error: 'conflict', message: 'The decision was already answered.', details: [] }),
      );
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('decision.d-1.answer'));
    expect(await screen.findByText('The decision was already answered.')).toBeInTheDocument();
    expect(board.sent('POST /items/AC-1/decisions/d-1/answer')[0].body).toEqual({ choice: 0 });
  });

  it('approving the plan waits for its open decision', async () => {
    const board = new FakeBoard().on(
      'GET /items/AC-1',
      itemJson({
        waiting: { kind: 'approval', station: 'plan' },
        stations: [plan],
        reruns: ['plan'],
        moves: [{ to: 'spec', requires: ['plan'], ready: true, reason: false }],
        decisions: [decisionJson({ id: 'd-1' })],
      }),
    );
    await renderApp(board, '/items/AC-1');
    expect(await screen.findByTestId('review.plan.approve')).toBeDisabled();
    expect(screen.getByTestId('review.plan.unanswered')).toHaveTextContent('Answer the open decision of the plan first.');
  });

  it('a 409 on approving still shows the board’s message', async () => {
    const board = new FakeBoard()
      .on(
        'GET /items/AC-1',
        itemJson({
          stations: [plan],
          reruns: ['plan'],
          moves: [{ to: 'spec', requires: ['plan'], ready: true, reason: false }],
        }),
      )
      .on('POST /items/AC-1/moves', new Reply(409, { error: 'conflict', message: 'answer the open decisions first' }));
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('review.plan.approve'));
    expect(await screen.findByText('answer the open decisions first')).toBeInTheDocument();
  });

  it('an artifact shows the decisions it asks', async () => {
    const spec = specV3ArtifactJson();
    spec['decisions'] = [
      {
        id: 'adr-number',
        question: 'Which ADR number?',
        why: 'ADR-0037 is taken',
        options: [{ label: 'ADR-0040', effect: 'the next free one', recommended: true }, { label: 'ADR-0037' }],
      },
    ];
    const board = new FakeBoard().on(`GET /artifacts/${String(spec['id'])}`, spec);
    await renderApp(board, `/artifacts/${String(spec['id'])}`);
    const asked = await screen.findByTestId('artifact.decision.adr-number');
    expect(asked).toHaveTextContent('Which ADR number?');
    expect(asked).toHaveTextContent('ADR-0037 is taken');
    expect(asked).toHaveTextContent('Recommended');
    expect(asked).toHaveTextContent('Other: an answer of your own');
  });
});

describe('taking the recommended options of an item', () => {
  const module = {
    question: 'Which module?',
    options: [
      { label: 'Invoices', effect: null, recommended: false },
      { label: 'Reports', effect: 'It goes to the reports queue.', recommended: true },
    ],
  };
  const space = {
    question: 'Which space?',
    options: [
      { label: 'Skyla', effect: null, recommended: false },
      { label: 'Internal', effect: null, recommended: false },
    ],
  };
  type Status = Record<string, string>;
  /** AC-1's three triage decisions, each with the status the board holds for it; d-3 recommends nothing. */
  const asked = (status: Status = {}) => [
    decisionJson({ id: 'd-1', station: 'triage', blocking: true, status: status['d-1'] ?? 'open' }),
    decisionJson({ id: 'd-2', station: 'triage', blocking: true, status: status['d-2'] ?? 'open', ...module }),
    decisionJson({ id: 'd-3', station: 'triage', blocking: true, status: status['d-3'] ?? 'open', ...space }),
  ];
  /**
   * A board that keeps what was answered: every answer comes back as the item with its
   * decisions as they then stand. [after] changes them further (a rerun that drops the rest).
   */
  function boardOf(after: (status: Status, answered: string) => void = () => {}, jobs: Json[] = []) {
    const status: Status = {};
    const item = () => itemJson({ decisions: asked(status), jobs });
    const board = new FakeBoard()
      .on('GET /items/AC-1', item)
      .on('GET /orgs/AC/decisions', () => [
        ...asked(status)
          .filter((d) => d['status'] === 'open')
          .map((d) => ({ ...d, item: { key: 'AC-1', title: 'Statement totals overflow', state: 'plan' } })),
        orgDecisionJson({ id: 'd-9', item: 'AC-4' }),
      ]);
    for (const id of ['d-1', 'd-2', 'd-3']) {
      board.on(`POST /items/AC-1/decisions/${id}/answer`, () => {
        status[id] = 'answered';
        after(status, id);
        return item();
      });
    }
    return board;
  }
  const answers = (board: FakeBoard) =>
    board.requests.filter((r) => r.method === 'POST' && r.path.endsWith('/answer')).map((r) => [r.path, r.body]);

  it('on the Decisions page, shows what it would answer and answers nothing until confirmed', async () => {
    const board = boardOf();
    const { user } = await renderApp(board, '/decisions');
    const group = await screen.findByTestId('decisions.group.AC-1');
    expect(within(group).getAllByTestId(/^decision\.d-\d$/)).toHaveLength(3);
    const button = within(group).getByTestId('decisions.group.AC-1.takeRecommended');
    expect(button).toHaveTextContent('Take the recommended (2)');
    expect(screen.getByTestId('decisions.group.AC-4.takeRecommended')).toHaveTextContent('Take the recommended (1)');

    await user.click(button);
    expect(screen.getByText('Take the recommended option of 2 decisions?')).toBeInTheDocument();
    const first = screen.getByTestId('takeRecommended.d-1');
    expect(first).toHaveTextContent('ADR-0037 is taken: which number?');
    expect(first).toHaveTextContent('Take ADR-0040');
    expect(first).toHaveTextContent('The next free number');
    const second = screen.getByTestId('takeRecommended.d-2');
    expect(second).toHaveTextContent('Which module?');
    expect(second).toHaveTextContent('Reports');
    expect(second).toHaveTextContent('It goes to the reports queue.');
    expect(screen.queryByTestId('takeRecommended.d-3')).toBeNull();
    expect(screen.getByTestId('takeRecommended.left')).toHaveTextContent(
      '1 decision with no recommended option stays open for you to choose.',
    );
    // Looking is not answering, and neither is going back.
    expect(answers(board)).toEqual([]);
    await user.click(screen.getByText('Back'));
    expect(screen.queryByTestId('takeRecommended.confirm')).toBeNull();
    expect(answers(board)).toEqual([]);

    await user.click(screen.getByTestId('decisions.group.AC-1.takeRecommended'));
    await user.click(screen.getByTestId('takeRecommended.confirm'));
    // The ordinary answer, one per decision, of that item only; the one nobody recommends is left.
    await waitFor(() =>
      expect(answers(board)).toEqual([
        ['/items/AC-1/decisions/d-1/answer', { choice: 0 }],
        ['/items/AC-1/decisions/d-2/answer', { choice: 1 }],
      ]),
    );
    expect(await screen.findByText('Answered 2 decisions with the recommended option.')).toBeInTheDocument();
    // The list is read again: only the open one is left under AC-1, with nothing to take.
    await waitFor(() => expect(screen.queryByTestId('decision.d-1')).toBeNull());
    expect(screen.getByTestId('decision.d-3')).toBeInTheDocument();
    expect(screen.queryByTestId('decisions.group.AC-1.takeRecommended')).toBeNull();
  });

  it('on the item page, takes them after the same list; the last answer of a held run says its station runs again', async () => {
    const jobs: Json[] = [];
    // d-3 was answered by hand before: the two left are all that hold the triage.
    const board = boardOf((status) => {
      status['d-3'] = 'answered';
      if (status['d-1'] && status['d-2']) jobs.push({ station: 'triage', status: 'queued', created_at: '2026-10-21T09:00:00Z' });
    }, jobs);
    const { user } = await renderApp(board, '/items/AC-1');
    const section = await screen.findByTestId('item.decisions');
    const button = within(section).getByTestId('item.decisions.takeRecommended');
    expect(button).toHaveTextContent('Take the recommended (2)');
    await user.click(button);
    expect(screen.getByTestId('takeRecommended.list').querySelectorAll('li')).toHaveLength(2);
    expect(answers(board)).toEqual([]);
    await user.click(screen.getByTestId('takeRecommended.confirm'));
    await waitFor(() => expect(answers(board)).toHaveLength(2));
    expect(
      await screen.findByText('Answered 2 decisions with the recommended option. The triage runs again with your answers.'),
    ).toBeInTheDocument();
  });

  it('leaves alone a decision that is no longer open when its turn comes', async () => {
    // Answering d-1 runs the station again, which drops its other open decisions.
    const board = boardOf((status, answered) => {
      if (answered === 'd-1') status['d-2'] = 'dropped';
    });
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('item.decisions.takeRecommended'));
    await user.click(screen.getByTestId('takeRecommended.confirm'));
    expect(
      await screen.findByText('Answered 1 decision with the recommended option. 1 decision was no longer open.'),
    ).toBeInTheDocument();
    expect(answers(board)).toEqual([['/items/AC-1/decisions/d-1/answer', { choice: 0 }]]);
  });

  it('a refusal half way is shown, and what was answered before it stands', async () => {
    const board = boardOf().on(
      'POST /items/AC-1/decisions/d-2/answer',
      new Reply(409, { error: 'conflict', message: 'the decision is not open', details: [] }),
    );
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('item.decisions.takeRecommended'));
    await user.click(screen.getByTestId('takeRecommended.confirm'));
    expect(await screen.findByText('the decision is not open')).toBeInTheDocument();
    expect(answers(board).map(([path]) => path)).toEqual([
      '/items/AC-1/decisions/d-1/answer',
      '/items/AC-1/decisions/d-2/answer',
    ]);
    // The page shows the item as the first answer left it: d-1 answered, d-2 still to answer.
    await waitFor(() => expect(screen.queryByTestId('decision.d-1.answer')).toBeNull());
    expect(screen.getByTestId('decision.d-2.answer')).toBeInTheDocument();
    expect(screen.getByTestId('item.decisions.takeRecommended')).toHaveTextContent('Take the recommended (1)');
  });

  it('offers nothing where no open decision has a recommended option', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ decisions: [decisionJson({ id: 'd-3', ...space })] }))
      .on('GET /orgs/AC/decisions', [orgDecisionJson({ id: 'd-3', ...space })]);
    const view = await renderApp(board, '/items/AC-1');
    expect(await screen.findByTestId('decision.d-3.answer')).toBeInTheDocument();
    expect(screen.queryByTestId('item.decisions.takeRecommended')).toBeNull();
    view.unmount();
    await renderApp(board, '/decisions');
    expect(await screen.findByTestId('decisions.group.AC-1')).toBeInTheDocument();
    expect(screen.queryByTestId('decisions.group.AC-1.takeRecommended')).toBeNull();
  });
});

describe('decisions the board settles', () => {
  const settles = '2026-10-23T08:00:00Z';
  const sortDecision = (id: string, item = 'AC-4') =>
    orgDecisionJson({ id, item, station: 'sort', settles_at: settles });

  it('lists them apart from the ones staff must answer, each saying when; the nav counts only the others', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/decisions', [
      orgDecisionJson({ id: 'd-1', blocking: true }),
      sortDecision('d-5'),
      sortDecision('d-6', 'AC-6'),
    ]);
    await renderApp(board, '/decisions');
    const list = await screen.findByTestId('decisions.list');
    expect(within(list).getByTestId('decision.d-1')).toHaveTextContent('Blocking');
    expect(within(list).queryByTestId('decision.d-5')).toBeNull();
    const settling = screen.getByTestId('decisions.settling');
    expect(settling).toHaveTextContent('The board settles these unless you answer');
    const d5 = within(settling).getByTestId('decision.d-5');
    expect(d5).toHaveTextContent('AC-4');
    expect(d5).toHaveTextContent('Settles by itself');
    expect(within(d5).getByTestId('decision.d-5.settles')).toHaveTextContent(
      `The board takes the recommended option at ${formatTime(new Date(settles))} unless you answer.`,
    );
    // Staff may still answer it first.
    expect(within(d5).getByTestId('decision.d-5.answer')).toBeEnabled();
    expect(within(settling).getByTestId('decision.d-6')).toBeInTheDocument();
    expect(await screen.findByTestId('nav.decisions.badge')).toHaveTextContent('1');
  });

  it('says nothing waits for staff when the board settles every open one, with no badge', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/decisions', [sortDecision('d-5')]);
    await renderApp(board, '/decisions');
    expect(await screen.findByTestId('decisions.none')).toHaveTextContent('No decision waits for your answer.');
    expect(within(screen.getByTestId('decisions.settling')).getByTestId('decision.d-5')).toBeInTheDocument();
    expect(screen.queryByTestId('decisions.empty')).toBeNull();
    expect(screen.queryByTestId('nav.decisions.badge')).toBeNull();
  });

  it('says one the board settled was settled by the board, not by a person', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/decisions', (r: { query: URLSearchParams }) =>
      r.query.get('status') === 'answered'
        ? [
            orgDecisionJson({
              id: 'd-7',
              station: 'sort',
              status: 'answered',
              answer: { choice: 0, other: null, note: null, by: { name: null }, at: '2026-10-23T08:01:00Z', settled: true },
            }),
          ]
        : [],
    );
    await renderApp(board, '/decisions?status=answered');
    const d7 = await screen.findByTestId('decision.d-7');
    expect(d7).toHaveTextContent('Answer: Take ADR-0040');
    expect(d7).toHaveTextContent('Settled by the board');
    expect(d7).not.toHaveTextContent('by Kim');
  });

  it('on the item page, an open one says when the board takes the recommended option', async () => {
    const board = new FakeBoard().on(
      'GET /items/AC-1',
      itemJson({ decisions: [decisionJson({ id: 'd-5', station: 'sort', settles_at: settles })] }),
    );
    await renderApp(board, '/items/AC-1');
    const section = await screen.findByTestId('item.decisions');
    expect(within(section).getByTestId('decision.d-5.settles')).toHaveTextContent(
      `The board takes the recommended option at ${formatTime(new Date(settles))} unless you answer.`,
    );
    // It waits for nobody: the item does not ask staff to choose.
    expect(section).not.toHaveTextContent('A station asks you to choose.');
  });
});

describe('the board', () => {
  it('marks a card with open decisions', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/items', [summaryJson({ key: 'AC-1', decisions_open: 2 }), summaryJson({ key: 'AC-2' })]);
    await renderApp(board);
    expect(await screen.findByTestId('card.decisions.AC-1')).toHaveTextContent('2 decisions');
    expect(screen.queryByTestId('card.decisions.AC-2')).toBeNull();
  });
});

describe('reporters', () => {
  it('see no decisions anywhere', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/items', [summaryJson({ key: 'AC-1', decisions_open: 1 })])
      .on('GET /orgs/AC/decisions', [orgDecisionJson()])
      .on('GET /items/AC-1', itemJson({ decisions: [decisionJson({ id: 'd-1' })] }));
    const view = await renderApp(board, '/', 'reporter');
    await screen.findByTestId('card.AC-1');
    expect(screen.queryByTestId('nav.decisions')).toBeNull();
    expect(screen.queryByTestId('card.decisions.AC-1')).toBeNull();
    view.unmount();

    await renderApp(board, '/items/AC-1', 'reporter');
    await screen.findByTestId('item.state');
    expect(screen.queryByTestId('item.decisions')).toBeNull();
    expect(screen.queryByTestId('decision.d-1')).toBeNull();
    cleanup();

    await renderApp(board, '/decisions', 'reporter');
    expect(await screen.findByText('My issues')).toBeInTheDocument();
    expect(board.sent('GET /orgs/AC/decisions')).toHaveLength(0);
  });
});
