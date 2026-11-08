import { cleanup, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard, type Recorded } from '../../test/fake-board';
import { renderApp } from '../../test/harness';

afterEach(() => cleanup());

const status = (over: Record<string, unknown> = {}) => ({
  on: true,
  model: 'openai/text-embedding-3-small',
  min_similarity: 0.7,
  items: 125,
  embedded: 120,
  paused_until: null,
  failing: null,
  ...over,
});

const score = (floor: number, right: number, found: number) => ({
  search: 'meaning',
  floor,
  identifiers_first: true,
  right_among_given: right,
  found_share: found,
});

const tuning = (over: Record<string, unknown> = {}) => ({
  id: 't-1',
  status: 'proposed',
  started_at: '2026-10-29T09:00:00Z',
  finished_at: '2026-10-29T09:04:00Z',
  to_judge: 40,
  judged: 40,
  cost_usd_micros: 41000,
  base_min_similarity: 0.7,
  base_identifiers: true,
  min_similarity: 0.6,
  identifiers_first: true,
  scores: { base: score(0.7, 0.5, 0.25), best: score(0.6, 0.5, 0.75), all: [] },
  cause: null,
  decided_by: null,
  decided_at: null,
  ...over,
});

const view = (tunings: unknown[], tuned = false) => ({
  embeddings: true,
  setting: { min_similarity: tuned ? 0.6 : 0.7, identifiers_first: true, tuned },
  default_min_similarity: 0.7,
  tunings,
});

describe('search settings', () => {
  it('shows how many items are embedded, with which model and floor', async () => {
    const board = new FakeBoard().on('GET /orgs/SB/embeddings', status()).on('GET /orgs/SB/related/tuning', view([]));
    await renderApp(board, '/settings/search');
    expect(await screen.findByTestId('search.summary')).toHaveTextContent(
      '120 of 125 items embedded with openai/text-embedding-3-small. Items count as related from a similarity of 0.70.',
    );
    expect(screen.getByTestId('search.state')).toHaveTextContent('On');
    expect(screen.queryByTestId('search.failing')).toBeNull();
  });

  it('says why the calls fail', async () => {
    const board = new FakeBoard().on(
      'GET /orgs/SB/embeddings',
      status({
        failing: { since: '2026-10-29T09:00:00Z', cause: 'the embedding service answered 401 Unauthorized' },
        paused_until: '2026-10-29T09:01:00Z',
      }),
    );
    await renderApp(board, '/settings/search');
    expect(await screen.findByTestId('search.failing')).toHaveTextContent(
      'the embedding service answered 401 Unauthorized',
    );
    expect(screen.getByTestId('search.state')).toHaveTextContent('Failing');
  });

  it('explains how to turn it on when it is off', async () => {
    const board = new FakeBoard().on('GET /orgs/SB/embeddings', status({ on: false, model: null, items: 3, embedded: 0 }));
    await renderApp(board, '/settings/search');
    expect(await screen.findByTestId('search.summary')).toHaveTextContent('finds related items by words only');
    expect(screen.getByTestId('search.state')).toHaveTextContent('Off');
  });
});

describe('related items tuning', () => {
  it('shows a run going, with its progress', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/embeddings', status())
      .on(
        'GET /orgs/SB/related/tuning',
        view([
          tuning({ status: 'running', judged: 12, finished_at: null, min_similarity: null, scores: {}, judge: 'leased' }),
        ]),
      );
    await renderApp(board, '/settings/search');
    expect(await screen.findByTestId('search.running')).toHaveTextContent('Judging items on a runner: 12 of 40');
    expect(screen.getByRole('progressbar', { name: 'Tuning progress' })).toHaveAttribute('value', '12');
    expect(screen.getByTestId('search.tune')).toBeDisabled();
    expect(screen.getByTestId('search.setting')).toHaveTextContent(
      "Now: floor 0.70, shared identifiers first (the board's default).",
    );
  });

  it('says when the judge waits for a runner', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/embeddings', status())
      .on(
        'GET /orgs/SB/related/tuning',
        view([tuning({ status: 'running', judged: 0, finished_at: null, min_similarity: null, scores: {}, judge: 'queued' })]),
      );
    await renderApp(board, '/settings/search');
    expect(await screen.findByTestId('search.running')).toHaveTextContent('Waiting for a runner to judge the items…');
  });

  it('says when the judge waits for a runner', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/embeddings', status())
      .on(
        'GET /orgs/SB/related/tuning',
        view([tuning({ status: 'running', judged: 0, finished_at: null, min_similarity: null, scores: {}, judge: 'queued' })]),
      );
    await renderApp(board, '/settings/search');
    expect(await screen.findByTestId('search.running')).toHaveTextContent('Waiting for a runner to judge the items…');
  });

  it('accepts a proposed setting', async () => {
    let tunings = [
      tuning(),
      tuning({ id: 't-0', status: 'no_better', min_similarity: null, cause: 'the current setting scores best' }),
    ];
    let tuned = false;
    const board = new FakeBoard()
      .on('GET /orgs/SB/embeddings', status())
      .on('GET /orgs/SB/related/tuning', () => view(tunings, tuned))
      .on('PATCH /orgs/SB/related/tunings/t-1', (r: Recorded) => {
        tuned = (r.body as { status: string }).status === 'accepted';
        tunings = [tuning({ status: 'accepted', decided_by: 'Ali' }), tunings[1]!];
        return tunings[0];
      });
    const { user } = await renderApp(board, '/settings/search');
    expect(await screen.findByTestId('search.proposal')).toHaveTextContent('Floor 0.60 (now 0.70)');
    expect(screen.getByTestId('search.proposal.scores')).toHaveTextContent(
      'Balance of right and found 0.33 → 0.60 (right among those given 0.50 → 0.50, found 0.25 → 0.75)',
    );
    expect(screen.getByTestId('search.tunings')).toHaveTextContent('no better setting: the current setting scores best');
    await user.click(screen.getByTestId('search.proposal.accept'));
    expect(board.sent('PATCH /orgs/SB/related/tunings/t-1')[0]!.body).toEqual({ status: 'accepted' });
    expect(await screen.findByText(/floor 0.60, shared identifiers first \(tuned\)/)).toBeInTheDocument();
    expect(screen.queryByTestId('search.proposal')).toBeNull();
  });

  it('starts a run on demand', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/embeddings', status())
      .on('GET /orgs/SB/related/tuning', view([]))
      .on('POST /orgs/SB/related/tune', { tuning_id: 't-2' });
    const { user } = await renderApp(board, '/settings/search');
    await user.click(await screen.findByTestId('search.tune'));
    expect(board.sent('POST /orgs/SB/related/tune')).toHaveLength(1);
  });
});
