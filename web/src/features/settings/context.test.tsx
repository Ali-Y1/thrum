import { cleanup, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard, type Recorded } from '../../test/fake-board';
import { renderApp } from '../../test/harness';

afterEach(() => cleanup());

const doc = (version: number | null, body: string | null) => ({
  version,
  body,
  created_at: version == null ? null : '2026-10-29T09:00:00Z',
  created_by: version == null ? null : 'Kim',
});

const proposal = (status = 'proposed') => ({
  id: 'p-1',
  status,
  base_version: 1,
  body: '# AC\nAccounting for small shops.\n\n## Rulings\n- Service types have no special items.',
  reasons: [{ change: 'Added the service-type ruling', reason: 'AC-1 closed with it' }],
  cost_usd_micros: 2100,
  created_at: '2026-10-29T10:00:00Z',
  decided_by: null,
  decided_at: null,
  note: null,
  edited: false,
  accepted_version: null,
});

describe('root context', () => {
  it('saves the org context and accepts a proposal edited', async () => {
    let proposals = [proposal()];
    const board = new FakeBoard()
      .on('GET /orgs/AC/context', () => ({
        org: doc(1, 'Accounting for small shops.'),
        projects: [{ slug: 'main', name: 'Main', context: doc(null, null) }],
        open_proposals: proposals.filter((p) => p.status === 'proposed').length,
      }))
      .on('PUT /orgs/AC/context', {})
      .on('PUT /orgs/AC/projects/main/context', {})
      .on('GET /orgs/AC/context/proposals', () => proposals)
      .on('PATCH /orgs/AC/context/proposals/p-1', (r: Recorded) => {
        proposals = [{ ...proposal('accepted'), edited: (r.body as { body?: string }).body != null }];
        return proposals[0];
      });
    const { user } = await renderApp(board, '/settings/context');
    expect(await screen.findByTestId('context.proposal.p-1')).toBeInTheDocument();
    expect(within(screen.getByTestId('tab.context')).getByText('1')).toBeInTheDocument();
    expect(screen.getByTestId('context.proposal.reasons')).toHaveTextContent(
      'Added the service-type ruling: AC-1 closed with it',
    );

    // The project's context, saved.
    await user.type(screen.getByTestId('context.main.body'), 'Money is u64 micro-dollars.');
    await user.click(screen.getByTestId('context.main.save'));
    expect(board.sent('PUT /orgs/AC/projects/main/context')[0]!.body).toEqual({
      body: 'Money is u64 micro-dollars.',
    });

    // The proposal, accepted with an edit.
    const editor = screen.getByTestId('context.proposal.body');
    await user.type(editor, ' Edited.');
    expect(screen.getByTestId('context.proposal.accept')).toHaveTextContent('Accept edited');
    await user.click(screen.getByTestId('context.proposal.accept'));
    const sent = board.sent('PATCH /orgs/AC/context/proposals/p-1')[0]!.body as { status: string; body: string };
    expect(sent.status).toBe('accepted');
    expect(sent.body.endsWith('Edited.')).toBe(true);
    expect(await screen.findByTestId('context.proposals.closed')).toHaveTextContent('accepted (edited)');
  });

  it('asks the board to draft one now', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/context', { org: doc(null, null), projects: [], open_proposals: 0 })
      .on('GET /orgs/AC/context/proposals', [])
      .on('POST /orgs/AC/context/propose', { started: true });
    const { user } = await renderApp(board, '/settings/context');
    await user.click(await screen.findByTestId('context.propose'));
    expect(board.sent('POST /orgs/AC/context/propose')).toHaveLength(1);
    expect(screen.getByText('No proposal waits for you.')).toBeInTheDocument();
  });
});
