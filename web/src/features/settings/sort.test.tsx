import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { lineDiff } from '../../api/models';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import { renderApp } from '../../test/harness';

afterEach(() => cleanup());

const base = { model: 'typesafe/jev-1.13', threshold: 0.85, labels: [{ name: 'type', instructions: 'What kind?' }] };
const draft = { model: 'typesafe/jev-1.13', threshold: 0.9, labels: [{ name: 'type', instructions: 'What kind?' }] };

const sortJson = (openProposals: number) => ({
  version: 3,
  file: base,
  created_at: '2026-10-28T09:00:00Z',
  created_by: 'Sam',
  key: true,
  open_proposals: openProposals,
});

const proposalJson = (over: Record<string, unknown> = {}) => ({
  id: 'p-1',
  status: 'proposed',
  base_version: 3,
  base,
  draft,
  scores: [
    {
      question: 'label:type',
      examples: 40,
      current: { agree: 30, auto_set: 36, auto_set_agree: 29 },
      draft: { agree: 35, auto_set: 32, auto_set_agree: 31 },
    },
    {
      question: 'all',
      examples: 40,
      current: { agree: 30, auto_set: 36, auto_set_agree: 29 },
      draft: { agree: 35, auto_set: 32, auto_set_agree: 31 },
    },
  ],
  regressions: [{ item: 'AC-9', question: 'label:type', source: 'confirmed', truth: 'error', draft: 'feature' }],
  reasons: [{ change: 'threshold', reason: 'Fewer wrong labels set by themselves.' }],
  examples: 40,
  cost_usd_micros: 81000,
  created_at: '2026-10-28T10:00:00Z',
  decided_by: null,
  decided_at: null,
  note: null,
  edited: false,
  accepted_version: null,
  ...over,
});

describe('sort tuning', () => {
  it('shows a proposal with its scores, regressions, reasons and changes, and accepts it edited', async () => {
    let proposals = [proposalJson(), proposalJson({ id: 'p-0', status: 'rejected', decided_by: 'Kim' })];
    const board = new FakeBoard()
      .on('GET /orgs/AC/sort', () => sortJson(proposals.filter((p) => p.status === 'proposed').length))
      .on('GET /orgs/AC/sort/proposals', () => proposals)
      .on('PATCH /orgs/AC/sort/proposals/p-1', () => {
        proposals = [proposalJson({ status: 'accepted', edited: true, accepted_version: 4 }), proposals[1]!];
        return proposals[0];
      });
    const { user } = await renderApp(board, '/settings/sort');
    expect(await screen.findByTestId('sort.proposal.p-1')).toBeInTheDocument();
    expect(within(screen.getByTestId('tab.sort')).getByText('1')).toBeInTheDocument();
    const scores = screen.getByTestId('sort.scores');
    expect(scores).toHaveTextContent('label:type4030/40 · 75%36/40 · 90%29/36 · 81%35/40 · 88%32/40 · 80%');
    expect(screen.getByTestId('sort.regressions')).toHaveTextContent('AC-9 · label:type (confirmed): error → feature');
    expect(screen.getByTestId('sort.reasons')).toHaveTextContent('threshold: Fewer wrong labels set by themselves.');
    expect(screen.getByTestId('sort.diff')).toHaveTextContent('- "threshold": 0.85,');
    expect(screen.getByTestId('sort.diff')).toHaveTextContent('+ "threshold": 0.9,');
    expect(screen.getByTestId('sort.proposals.closed')).toHaveTextContent('rejected by Kim');

    await user.click(screen.getByTestId('sort.proposal.edit'));
    const threshold = screen.getByTestId('sort.proposal.form.threshold');
    expect(threshold).toHaveValue('0.9');
    await user.clear(threshold);
    await user.type(threshold, '0.8');
    await user.type(screen.getByTestId('sort.proposal.note'), 'A bit lower');
    await user.click(screen.getByTestId('sort.proposal.accept'));
    await waitFor(() => expect(board.sent('PATCH /orgs/AC/sort/proposals/p-1')).toHaveLength(1));
    expect(board.sent('PATCH /orgs/AC/sort/proposals/p-1')[0]!.body).toEqual({
      status: 'accepted',
      note: 'A bit lower',
      file: { ...draft, threshold: 0.8 },
    });
    expect(await screen.findByText('No proposal waits for you.')).toBeInTheDocument();
  });

  it('rejects a proposal, tunes by hand, and says why a stale one cannot be accepted', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/sort', sortJson(1))
      .on('GET /orgs/AC/sort/proposals', [proposalJson()])
      .on('POST /orgs/AC/sort/tune', new Reply(202, { started: true }))
      .on(
        'PATCH /orgs/AC/sort/proposals/p-1',
        new Reply(409, {
          error: 'conflict',
          message: 'the sort file changed since this proposal was drafted: it is stale',
          details: [],
        }),
      );
    const { user } = await renderApp(board, '/settings/sort');
    await user.click(await screen.findByTestId('sort.tune'));
    await waitFor(() => expect(board.sent('POST /orgs/AC/sort/tune')).toHaveLength(1));
    await user.click(screen.getByTestId('sort.proposal.reject'));
    await user.click(screen.getByText('Reject', { selector: 'button:not([data-testid])' }));
    await waitFor(() => expect(board.sent('PATCH /orgs/AC/sort/proposals/p-1')).toHaveLength(1));
    expect(board.sent('PATCH /orgs/AC/sort/proposals/p-1')[0]!.body).toEqual({ status: 'rejected' });
    expect(await screen.findByText(/it is stale/)).toBeInTheDocument();
  });

  it('accepts an edited draft uploaded as JSON', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/sort', sortJson(1))
      .on('GET /orgs/AC/sort/proposals', [proposalJson()])
      .on('PATCH /orgs/AC/sort/proposals/p-1', proposalJson({ status: 'accepted', edited: true, accepted_version: 4 }));
    const { user } = await renderApp(board, '/settings/sort');
    await user.click(await screen.findByTestId('sort.proposal.edit'));
    const uploaded = { ...draft, threshold: 0.7, tuning: false };
    await user.upload(
      screen.getByTestId('sort.proposal.json.file'),
      new File([JSON.stringify(uploaded)], 'draft.json', { type: 'application/json' }),
    );
    expect(screen.getByTestId('sort.proposal.form.threshold')).toHaveValue('0.7');
    expect(screen.getByTestId('sort.proposal.form.tuning')).not.toBeChecked();
    await user.click(screen.getByTestId('sort.proposal.accept'));
    await waitFor(() => expect(board.sent('PATCH /orgs/AC/sort/proposals/p-1')).toHaveLength(1));
    expect(board.sent('PATCH /orgs/AC/sort/proposals/p-1')[0]!.body).toEqual({ status: 'accepted', file: uploaded });
  });

  it('accepts a draft unedited when the form is opened but nothing changes', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/sort', sortJson(1))
      .on('GET /orgs/AC/sort/proposals', [proposalJson()])
      .on('PATCH /orgs/AC/sort/proposals/p-1', proposalJson({ status: 'accepted', accepted_version: 4 }));
    const { user } = await renderApp(board, '/settings/sort');
    await user.click(await screen.findByTestId('sort.proposal.edit'));
    await user.click(screen.getByTestId('sort.proposal.accept'));
    await waitFor(() => expect(board.sent('PATCH /orgs/AC/sort/proposals/p-1')).toHaveLength(1));
    expect(board.sent('PATCH /orgs/AC/sort/proposals/p-1')[0]!.body).toEqual({ status: 'accepted' });
  });

  it('diffs lines as kept, removed and added', () => {
    expect(lineDiff('a\nb\nc', 'a\nB\nc\nd')).toEqual([
      { kind: 'same', text: 'a' },
      { kind: 'removed', text: 'b' },
      { kind: 'added', text: 'B' },
      { kind: 'same', text: 'c' },
      { kind: 'added', text: 'd' },
    ]);
  });
});

describe('the sort file form', () => {
  const settings = (file: unknown, version = 3) => ({
    version,
    file,
    created_at: '2026-10-28T09:00:00Z',
    created_by: 'Sam',
    key: true,
    open_proposals: 0,
  });

  it('edits the file in the form and saves it with every field it did not show', async () => {
    const file = { ...base, priority: { instructions: 'How urgent?', criteria: { urgent: 'a', high: 'b', normal: 'c', low: 'd' } } };
    const board = new FakeBoard()
      .on('GET /orgs/AC/sort', settings(file))
      .on('GET /orgs/AC/sort/proposals', [])
      .on('PUT /orgs/AC/sort', (r: Recorded) => settings(r.body, 4));
    const { user } = await renderApp(board, '/settings/sort');
    expect(await screen.findByTestId('sort.form.labels.0.name')).toHaveValue('type');
    expect(screen.getByTestId('sort.save')).toBeDisabled();

    await user.click(screen.getByTestId('sort.form.labels.0.options.add'));
    await user.type(screen.getByTestId('sort.form.labels.0.options.0.label'), 'error');
    await user.type(screen.getByTestId('sort.form.labels.0.options.0.criteria'), 'Something is broken');
    await user.type(screen.getByTestId('sort.form.priority.low'), '!');
    await user.click(screen.getByTestId('sort.form.tuning'));
    await user.type(screen.getByTestId('sort.form.timeout'), '30');
    await user.click(screen.getByTestId('sort.form.thinking'));
    await user.type(screen.getByTestId('sort.form.thinking.instructions'), 'How hard?');
    await user.type(screen.getByTestId('sort.form.thinking.levels.0.plan.model'), 'haiku');
    await user.selectOptions(screen.getByTestId('sort.form.thinking.levels.1.build.effort'), 'xhigh');
    await user.click(screen.getByTestId('sort.save'));
    await waitFor(() => expect(board.sent('PUT /orgs/AC/sort')).toHaveLength(1));
    expect(board.sent('PUT /orgs/AC/sort')[0]!.body).toEqual({
      ...file,
      labels: [{ name: 'type', instructions: 'What kind?', options: [{ label: 'error', criteria: 'Something is broken' }] }],
      priority: { instructions: 'How urgent?', criteria: { urgent: 'a', high: 'b', normal: 'c', low: 'd!' } },
      tuning: false,
      timeout_seconds: 30,
      thinking: {
        instructions: 'How hard?',
        complexity: [
          { level: 'simple', criteria: '', stations: { plan: { model: 'haiku' } } },
          { level: 'involved', criteria: '', stations: { build: { effort: 'xhigh' } } },
        ],
      },
    });
    expect(await screen.findByText(/Version 4 by Sam/)).toBeInTheDocument();
  });

  it('saves how long a label decision waits before the board settles it, 0 for never', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/sort', settings({ ...base, settle_after_hours: 48 }))
      .on('GET /orgs/AC/sort/proposals', [])
      .on('PUT /orgs/AC/sort', (r: Recorded) => settings(r.body, 4));
    const { user } = await renderApp(board, '/settings/sort');
    const field = await screen.findByTestId('sort.form.settleAfter');
    expect(field).toHaveValue(48);
    await user.clear(field);
    await user.type(field, '0');
    await user.click(screen.getByTestId('sort.save'));
    await waitFor(() => expect(board.sent('PUT /orgs/AC/sort')).toHaveLength(1));
    expect(board.sent('PUT /orgs/AC/sort')[0]!.body).toEqual({ ...base, settle_after_hours: 0 });
  });

  it('fills the form from an uploaded file, saves it, and downloads it', async () => {
    const uploaded = {
      model: 'typesafe/jev-1.14',
      labels: [
        { name: 'module', instructions: 'Which part?', threshold: 0.9, options: [{ label: 'none', criteria: 'No module' }] },
      ],
    };
    const board = new FakeBoard()
      .on('GET /orgs/AC/sort', { version: null, file: null, key: false, open_proposals: 0 })
      .on('PUT /orgs/AC/sort', (r: Recorded) => settings(r.body, 1));
    const { user } = await renderApp(board, '/settings/sort');
    expect(await screen.findByText('No sort file: items are not sorted')).toBeInTheDocument();
    expect(screen.getByTestId('sort.save')).toBeDisabled();
    await user.upload(
      screen.getByTestId('sort.json.file'),
      new File([JSON.stringify(uploaded)], 'sort.json', { type: 'application/json' }),
    );
    expect(screen.getByTestId('sort.form.model')).toHaveValue('typesafe/jev-1.14');
    expect(screen.getByTestId('sort.form.labels.0.threshold')).toHaveValue('0.9');

    const blobs: Blob[] = [];
    const create = vi.spyOn(URL, 'createObjectURL').mockImplementation((b) => {
      blobs.push(b as Blob);
      return 'blob:sort';
    });
    const revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
    try {
      await user.click(screen.getByTestId('sort.json.download'));
      expect(JSON.parse(await blobs[0]!.text())).toEqual(uploaded);
    } finally {
      create.mockRestore();
      revoke.mockRestore();
      click.mockRestore();
    }

    await user.click(screen.getByTestId('sort.save'));
    await waitFor(() => expect(board.sent('PUT /orgs/AC/sort')).toHaveLength(1));
    expect(board.sent('PUT /orgs/AC/sort')[0]!.body).toEqual(uploaded);
    expect(await screen.findByText(/Version 1 by Sam/)).toBeInTheDocument();
  });
});
