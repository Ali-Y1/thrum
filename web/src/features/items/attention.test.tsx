import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard, hangs, type Recorded } from '../../test/fake-board';
import {
  itemJson,
  projectJson,
  runnerHealthJson,
  runnerJson,
  strandedJson,
  summaryJson,
} from '../../test/fixtures';
import { renderApp } from '../../test/harness';

afterEach(() => cleanup());

const boardWith = (attention: unknown) =>
  new FakeBoard()
    .on('GET /orgs/AC/projects', [projectJson()])
    .on('GET /orgs/AC/items', [summaryJson({ key: 'AC-1' })])
    .on('GET /orgs/AC/attention', attention);

const ec2 = runnerJson('run-2', 'ec2', false, { online: true, health: runnerHealthJson() });

describe('what needs staff above the board', () => {
  it('names each runner that cannot work with what fixes it, and the jobs no runner may take', async () => {
    const board = boardWith({
      runners: [ec2],
      waiting: [
        strandedJson('AC-195', 'triage', 'unhealthy', ['ec2']),
        strandedJson('AC-17.3', 'build', 'unhealthy', ['ec2']),
        strandedJson('AC-20', 'verify', 'no_runner'),
      ],
    }).on('GET /items/AC-195', itemJson({ key: 'AC-195' }));
    const { user } = await renderApp(board);
    const notice = await screen.findByTestId('attention');
    expect(notice).toHaveTextContent('Needs you');
    const runner = within(notice).getByTestId('attention.runner.run-2');
    expect(runner).toHaveTextContent('Runner ec2 cannot work: Claude Code could not sign in');
    expect(runner).toHaveTextContent(/since .*ago/);
    expect(runner).toHaveTextContent('Sign Claude Code in again on runner ec2: claude auth login as the runner');
    expect(within(runner).getByText('claude auth login', { selector: 'code' })).toBeInTheDocument();
    expect(within(notice).getByTestId('attention.waiting')).toHaveTextContent(
      '3 jobs wait with no runner that may take them: AC-195 triage, AC-17.3 build (their runners cannot work); ' +
        'AC-20 verify (no runner carries its labels)',
    );
    // Each key opens its item.
    await user.click(within(notice).getByTestId('attention.job.AC-195'));
    expect(await screen.findByText('Statement totals overflow', { selector: 'h2' })).toBeInTheDocument();
  });

  it('names eight stranded jobs and counts the rest', async () => {
    const waiting = Array.from({ length: 10 }, (_, i) => strandedJson(`AC-${i + 1}`, 'build', 'offline', ['laptop']));
    await renderApp(boardWith({ runners: [], waiting }));
    const line = await screen.findByTestId('attention.waiting');
    expect(line).toHaveTextContent(
      '10 jobs wait with no runner that may take them: AC-1 build, AC-2 build, AC-3 build, AC-4 build, AC-5 build, ' +
        'AC-6 build, AC-7 build, AC-8 build (no runner with their labels is online); and 2 more',
    );
    expect(screen.queryByTestId('attention.runner.run-2')).toBeNull();
  });

  it('says one stranded job as one', async () => {
    await renderApp(boardWith({ runners: [], waiting: [strandedJson('AC-4', 'plan', 'paused', ['ec2'])] }));
    expect(await screen.findByTestId('attention.waiting')).toHaveTextContent(
      '1 job waits with no runner that may take it: AC-4 plan (its runners are paused)',
    );
  });

  it('shows nothing while the board needs nothing', async () => {
    const board = boardWith({ runners: [], waiting: [] });
    await renderApp(board);
    await screen.findByTestId('card.AC-1');
    await waitFor(() => expect(board.sent('GET /orgs/AC/attention')).toHaveLength(1));
    expect(screen.queryByTestId('attention')).toBeNull();
  });

  it('is never asked for a reporter, whom the board refuses', async () => {
    const board = boardWith({ runners: [ec2], waiting: [] });
    await renderApp(board, '/', 'reporter');
    await screen.findByTestId('card.AC-1');
    expect(board.sent('GET /orgs/AC/attention')).toHaveLength(0);
    expect(screen.queryByTestId('attention')).toBeNull();
  });

  it('is read again whenever the board changes', async () => {
    let attention: unknown = { runners: [], waiting: [] };
    let release!: () => void;
    const changed = new Promise<void>((resolve) => (release = resolve));
    let waited = 0;
    const board = boardWith(() => attention);
    // The first read of the change count answers; the first wait for news answers once released.
    board.hang.delete('/orgs/AC/changes');
    board.on('GET /orgs/AC/changes', async (r: Recorded) => {
      if (!r.query.has('seen')) return { version: 1 };
      waited += 1;
      if (waited > 1) return hangs;
      await changed;
      return { version: 2 };
    });
    await renderApp(board);
    await waitFor(() => expect(board.sent('GET /orgs/AC/attention')).toHaveLength(1));
    expect(screen.queryByTestId('attention')).toBeNull();
    attention = { runners: [ec2], waiting: [] };
    release();
    expect(await screen.findByTestId('attention.runner.run-2')).toHaveTextContent('Runner ec2 cannot work');
    expect(board.sent('GET /orgs/AC/attention')).toHaveLength(2);
  });
});

describe('the runners page', () => {
  it('says whether each runner is online, and why one cannot work with what fixes it', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/runners', [
      runnerJson(),
      runnerJson('run-2', 'ec2', false, { online: false, health: runnerHealthJson() }),
    ]);
    await renderApp(board, '/runners');
    expect(await screen.findByTestId('runner.run-1')).toHaveTextContent('Device · build · active · online');
    expect(screen.queryByTestId('runner.health.run-1')).toBeNull();
    expect(screen.getByTestId('runner.run-2')).toHaveTextContent('Device · build · active · offline');
    expect(screen.getByTestId('runner.health.run-2')).toHaveTextContent(
      /^Cannot work: Claude Code could not sign in · since .* · checks again at \d{4}-\d{2}-\d{2} \d{2}:\d{2}$/,
    );
    expect(screen.getByTestId('runner.run-2')).toHaveTextContent('Invalid API key · Please run /login');
    expect(screen.getByTestId('runner.fix.run-2')).toHaveTextContent('Sign Claude Code in again on runner ec2');
  });
});
