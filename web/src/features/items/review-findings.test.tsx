import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { decodeReviewFinding, reviewFindingPlace, type Json } from '../../api/models';
import { FakeBoard } from '../../test/fake-board';
import { itemJson, reviewFindingJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';

afterEach(() => cleanup());

const wrongJson = (over: Json = {}): Json =>
  reviewFindingJson({
    outcome: 'wrong',
    computed: 'ignored',
    basis: 'window_kept',
    pull_end: 'merged',
    wrong_by: 'Sam',
    wrong_at: '2026-12-11T11:00:00Z',
    wrong_reason: 'Not a bug.',
    ...over,
  });

describe('review findings on the item page', () => {
  it('lists the findings by review, newest first, with their outcomes', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'review' }))
      .on('GET /items/AC-1/review-findings', [
        reviewFindingJson({ outcome: 'fixed', computed: 'fixed', basis: 'window_changed', pull_end: 'merged' }),
        wrongJson({ id: 'rf-2', ordinal: 2, severity: 'nit', repository: 'acme-api', line: null, file: 'README.md' }),
        reviewFindingJson({ id: 'rf-3', artifact_id: 'art-r1', round: 1, severity: 'blocking', reviewed_at: '2026-12-10T10:00:00Z' }),
      ]);
    await renderApp(board, '/items/AC-1');
    const panel = await screen.findByTestId('item.reviewFindings');
    const rounds = within(panel).getAllByTestId(/^reviewFindings\.round\./);
    expect(rounds.map((r) => r.dataset['testid'])).toEqual(['reviewFindings.round.2', 'reviewFindings.round.1']);
    const fixed = within(panel).getByTestId('reviewFindings.rf-1');
    expect(fixed).toHaveTextContent('src/profit.rs:12');
    expect(fixed).toHaveTextContent('A major problem. Fix: Do the right thing.');
    expect(within(fixed).getByTestId('reviewFindings.rf-1.outcome')).toHaveTextContent('fixed');
    expect(within(fixed).getByTestId('reviewFindings.rf-1.basis')).toHaveTextContent('the lines around it changed');
    const wrong = within(panel).getByTestId('reviewFindings.rf-2');
    expect(wrong).toHaveTextContent('acme-api: README.md');
    expect(within(wrong).getByTestId('reviewFindings.rf-2.outcome')).toHaveTextContent('wrong');
    expect(within(wrong).getByTestId('reviewFindings.rf-2.wrong')).toHaveTextContent(/wrong — by Sam, .*: Not a bug\./);
    expect(within(wrong).getByTestId('reviewFindings.rf-2.restore')).toBeInTheDocument();
    expect(within(panel).getByTestId('reviewFindings.rf-3.outcome')).toHaveTextContent('open');
  });

  it('is absent for a reporter, and when there are no findings', async () => {
    const reporter = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'review' }))
      .on('GET /items/AC-1/review-findings', [reviewFindingJson()]);
    await renderApp(reporter, '/items/AC-1', 'reporter');
    await screen.findByTestId('item.description');
    expect(reporter.sent('GET /items/AC-1/review-findings')).toHaveLength(0);
    expect(screen.queryByTestId('item.reviewFindings')).not.toBeInTheDocument();
    cleanup();
    const none = new FakeBoard().on('GET /items/AC-1', itemJson({ state: 'review' })).on('GET /items/AC-1/review-findings', []);
    await renderApp(none, '/items/AC-1');
    await waitFor(() => expect(none.sent('GET /items/AC-1/review-findings')).toHaveLength(1));
    expect(screen.queryByTestId('item.reviewFindings')).not.toBeInTheDocument();
  });

  it('Mark wrong sends the reason and shows the finding as wrong', async () => {
    let marked = false;
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'review' }))
      .on('GET /items/AC-1/review-findings', () => [marked ? wrongJson() : reviewFindingJson()])
      .on('POST /review-findings/rf-1/wrong', () => {
        marked = true;
        return wrongJson();
      });
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('reviewFindings.rf-1.markWrong'));
    await user.type(await screen.findByTestId('form.reason'), 'Not a bug.');
    await user.click(screen.getByTestId('form.submit'));
    await waitFor(() => expect(screen.getByTestId('reviewFindings.rf-1.outcome')).toHaveTextContent('wrong'));
    expect(board.sent('POST /review-findings/rf-1/wrong').map((r) => r.body)).toEqual([{ reason: 'Not a bug.' }]);
    expect(screen.getByTestId('reviewFindings.rf-1.wrong')).toHaveTextContent('by Sam');
  });

  it('Mark wrong without a reason sends none; Restore calls restore', async () => {
    let wrong = false;
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'review' }))
      .on('GET /items/AC-1/review-findings', () => [wrong ? wrongJson({ wrong_reason: null }) : reviewFindingJson()])
      .on('POST /review-findings/rf-1/wrong', () => {
        wrong = true;
        return wrongJson({ wrong_reason: null });
      })
      .on('POST /review-findings/rf-1/restore', () => {
        wrong = false;
        return reviewFindingJson();
      });
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('reviewFindings.rf-1.markWrong'));
    await user.click(await screen.findByTestId('form.submit'));
    await user.click(await screen.findByTestId('reviewFindings.rf-1.restore'));
    await waitFor(() => expect(screen.getByTestId('reviewFindings.rf-1.outcome')).toHaveTextContent('open'));
    expect(board.sent('POST /review-findings/rf-1/wrong').map((r) => r.body)).toEqual([{}]);
    expect(board.sent('POST /review-findings/rf-1/restore').map((r) => r.body)).toEqual([{}]);
  });

  it('decodes a finding and says where it points', () => {
    const f = decodeReviewFinding(wrongJson({ repository: 'api' }));
    expect([f.outcome, f.computed, f.basis, f.wrongBy, f.wrongReason]).toEqual(['wrong', 'ignored', 'window_kept', 'Sam', 'Not a bug.']);
    expect(f.wrongAt?.toISOString()).toBe('2026-12-11T11:00:00.000Z');
    expect(reviewFindingPlace(f)).toBe('api: src/profit.rs:12');
    expect(reviewFindingPlace(decodeReviewFinding(reviewFindingJson({ line: null })))).toBe('src/profit.rs');
    expect(() => decodeReviewFinding(reviewFindingJson({ outcome: 'maybe' }))).toThrow('outcome');
  });
});
