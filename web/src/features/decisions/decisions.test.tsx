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

afterEach(() => cleanup());

const answered = (o: { id: string; choice?: number | null; other?: string | null; note?: string | null }) =>
  orgDecisionJson({
    id: o.id,
    status: 'answered',
    answer: {
      choice: o.choice ?? null,
      other: o.other ?? null,
      note: o.note ?? null,
      by: { name: 'Ali' },
      at: '2026-10-21T09:00:00Z',
    },
  });

const plan = { station: 'plan', artifact_id: 'art-plan', verdict: 'pass', summary: 'Three steps.', at: '2026-10-21T08:00:00Z' };

describe('the Decisions page', () => {
  it('lists the open decisions with their item, station, question and age; the nav counts them', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/decisions', (r: { query: URLSearchParams }) =>
        r.query.get('status') === 'answered'
          ? [answered({ id: 'd-9', choice: 1, note: 'Keep the number' })]
          : [orgDecisionJson({ id: 'd-1', blocking: true }), orgDecisionJson({ id: 'd-2', item: 'SB-4' })],
      );
    const { user } = await renderApp(board, '/decisions');
    const list = await screen.findByTestId('decisions.list');
    const first = within(list).getByTestId('decision.d-1');
    expect(first).toHaveTextContent('SB-1');
    expect(first).toHaveTextContent('Statement totals overflow');
    expect(first).toHaveTextContent('Plan');
    expect(first).toHaveTextContent('Blocking');
    expect(first).toHaveTextContent('ADR-0037 is taken: which number?');
    expect(first).toHaveTextContent('The spec names the ADR it adds.');
    expect(first).toHaveTextContent(/asked .*ago|asked just now/);
    expect(within(list).getByTestId('decision.d-2')).toHaveTextContent('Answer before approving');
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
    expect(past).toHaveTextContent('by Ali');
    expect(past).toHaveTextContent('Note: Keep the number');
    expect(screen.queryByTestId('decision.d-9.answer')).toBeNull();
    expect(board.sent('GET /orgs/SB/decisions').some((r) => r.query.get('status') === 'answered')).toBe(true);
  });

  it('says when nothing is open, and opens a decision’s item', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/decisions', (r: { query: URLSearchParams }) =>
        r.query.get('status') === 'dropped' ? [] : [orgDecisionJson({ id: 'd-1' })],
      )
      .on('GET /items/SB-1', itemJson());
    const { user } = await renderApp(board, '/decisions?status=dropped');
    expect(await screen.findByTestId('decisions.empty')).toHaveTextContent('No dropped decisions');
    await user.click(screen.getByTestId('decisions.status.open'));
    await user.click(await screen.findByTestId('decision.d-1.item'));
    expect(await screen.findByText('Statement totals overflow', { selector: 'h2' })).toBeInTheDocument();
  });

  it('answering a choice sends its index; a blocking answer says the station runs again', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/decisions', [orgDecisionJson({ id: 'd-1', blocking: true })])
      .on(
        'POST /items/SB-1/decisions/d-1/answer',
        itemJson({ jobs: [{ station: 'plan', status: 'queued', created_at: '2026-10-21T09:00:00Z' }] }),
      );
    const { user } = await renderApp(board, '/decisions');
    await user.click(await screen.findByTestId('decision.d-1.option.1'));
    await user.click(screen.getByTestId('decision.d-1.answer'));
    await waitFor(() => expect(board.sent('POST /items/SB-1/decisions/d-1/answer')[0]?.body).toEqual({ choice: 1 }));
    expect(await screen.findByText('Answered. The plan runs again with your answer.')).toBeInTheDocument();
    // The list and the badge are read again.
    await waitFor(() => expect(board.sent('GET /orgs/SB/decisions').length).toBeGreaterThan(1));
  });
});

describe('decisions on an item', () => {
  it('answers with their own text, a note and a lesson', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-1', itemJson({ decisions: [decisionJson({ id: 'd-1', blocking: true })] }))
      .on('POST /items/SB-1/decisions/d-1/answer', itemJson());
    const { user } = await renderApp(board, '/items/SB-1');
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
      expect(board.sent('POST /items/SB-1/decisions/d-1/answer')[0]?.body).toEqual({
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
      'GET /items/SB-1',
      itemJson({
        decisions: [
          decisionJson({ id: 'd-1' }),
          decisionJson({
            id: 'd-0',
            status: 'answered',
            answer: { choice: null, other: 'ADR-0041', note: null, by: { name: 'Ali' }, at: '2026-10-21T09:00:00Z' },
          }),
        ],
      }),
    );
    await renderApp(board, '/items/SB-1');
    const history = await screen.findByTestId('decisions.history');
    expect(history).not.toHaveAttribute('open');
    expect(history).toHaveTextContent('1 earlier decision');
    expect(within(history).getByTestId('decision.d-0')).toHaveTextContent('Answer: ADR-0041');
    expect(screen.getByTestId('decision.d-1.answer')).toBeInTheDocument();
  });

  it('a refusal shows the board’s message', async () => {
    const board = new FakeBoard()
      .on('GET /items/SB-1', itemJson({ decisions: [decisionJson({ id: 'd-1' })] }))
      .on(
        'POST /items/SB-1/decisions/d-1/answer',
        new Reply(409, { error: 'conflict', message: 'The decision was already answered.', details: [] }),
      );
    const { user } = await renderApp(board, '/items/SB-1');
    await user.click(await screen.findByTestId('decision.d-1.answer'));
    expect(await screen.findByText('The decision was already answered.')).toBeInTheDocument();
    expect(board.sent('POST /items/SB-1/decisions/d-1/answer')[0].body).toEqual({ choice: 0 });
  });

  it('approving the plan waits for its open decision', async () => {
    const board = new FakeBoard().on(
      'GET /items/SB-1',
      itemJson({
        waiting: { kind: 'approval', station: 'plan' },
        stations: [plan],
        reruns: ['plan'],
        moves: [{ to: 'spec', requires: ['plan'], ready: true, reason: false }],
        decisions: [decisionJson({ id: 'd-1' })],
      }),
    );
    await renderApp(board, '/items/SB-1');
    expect(await screen.findByTestId('review.plan.approve')).toBeDisabled();
    expect(screen.getByTestId('review.plan.unanswered')).toHaveTextContent('Answer the open decision of the plan first.');
  });

  it('a 409 on approving still shows the board’s message', async () => {
    const board = new FakeBoard()
      .on(
        'GET /items/SB-1',
        itemJson({
          stations: [plan],
          reruns: ['plan'],
          moves: [{ to: 'spec', requires: ['plan'], ready: true, reason: false }],
        }),
      )
      .on('POST /items/SB-1/moves', new Reply(409, { error: 'conflict', message: 'answer the open decisions first' }));
    const { user } = await renderApp(board, '/items/SB-1');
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

describe('the board', () => {
  it('marks a card with open decisions', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/items', [summaryJson({ key: 'SB-1', decisions_open: 2 }), summaryJson({ key: 'SB-2' })]);
    await renderApp(board);
    expect(await screen.findByTestId('card.decisions.SB-1')).toHaveTextContent('2 decisions');
    expect(screen.queryByTestId('card.decisions.SB-2')).toBeNull();
  });
});

describe('reporters', () => {
  it('see no decisions anywhere', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/items', [summaryJson({ key: 'SB-1', decisions_open: 1 })])
      .on('GET /orgs/SB/decisions', [orgDecisionJson()])
      .on('GET /items/SB-1', itemJson({ decisions: [decisionJson({ id: 'd-1' })] }));
    const view = await renderApp(board, '/', 'reporter');
    await screen.findByTestId('card.SB-1');
    expect(screen.queryByTestId('nav.decisions')).toBeNull();
    expect(screen.queryByTestId('card.decisions.SB-1')).toBeNull();
    view.unmount();

    await renderApp(board, '/items/SB-1', 'reporter');
    await screen.findByTestId('item.state');
    expect(screen.queryByTestId('item.decisions')).toBeNull();
    expect(screen.queryByTestId('decision.d-1')).toBeNull();
    cleanup();

    await renderApp(board, '/decisions', 'reporter');
    expect(await screen.findByText('My issues')).toBeInTheDocument();
    expect(board.sent('GET /orgs/SB/decisions')).toHaveLength(0);
  });
});
