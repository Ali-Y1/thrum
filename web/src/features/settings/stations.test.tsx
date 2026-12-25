import { cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { Json } from '../../api/models';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import { orgDetailJson, projectJson, standardWorkflowJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';

afterEach(() => cleanup());

type Steps = Record<string, { station: string; budget: Record<string, number> }[]>;

/** The step of [station] in a workflow document. */
const stepOf = (workflow: Json, station: string) =>
  Object.values(workflow['stations'] as Steps)
    .flat()
    .find((s) => s.station === station)!;

/**
 * A board whose verify station reads its budget from the org's workflow, as the real one
 * does; `workflow()` is what it holds now.
 */
function boardWithVerify() {
  let workflow = standardWorkflowJson();
  const board = new FakeBoard()
    .on('GET /orgs/AC/projects', [projectJson()])
    .on('GET /orgs/AC/connections', [])
    .on('GET /orgs/AC', () => ({ ...orgDetailJson(), workflow }))
    .on('GET /orgs/AC/stations/verify', () => ({
      station: 'verify',
      column: 'test',
      place: 0,
      model: null,
      effort: null,
      budget: stepOf(workflow, 'verify').budget,
      runner_labels: ['stage-access'],
      tools: { tools: ['Read'], git: [], commands: false, edits: false, refused: [] },
      definition: { version: '1', body: 'You verify.', custom: false },
      builtin: 'You verify.',
      versions: [],
      lessons: [],
    }))
    .on('PUT /orgs/AC/workflow', (r: Recorded) => {
      workflow = r.body as Json;
      return { ...orgDetailJson(), workflow };
    });
  return { board, workflow: () => workflow };
}

describe("a station's budget", () => {
  it('staff change the dollars alone: the step keeps its minutes and tokens, the workflow everything else', async () => {
    const { board, workflow } = boardWithVerify();
    const standard = standardWorkflowJson();
    const { user } = await renderApp(board, '/stations/verify');
    expect(await screen.findByTestId('station.budget')).toHaveTextContent('4 000 000 tokens · 30 min · $3.00');

    await user.click(screen.getByTestId('station.budget.edit'));
    expect(screen.getByText('Verify: budget for one run')).toBeInTheDocument();
    expect(screen.getByTestId('budget.usd')).toHaveValue('3');
    expect(screen.getByTestId('budget.minutes')).toHaveValue('30');
    expect(screen.getByTestId('budget.tokens')).toHaveValue('4000000');
    await user.clear(screen.getByTestId('budget.usd'));
    await user.type(screen.getByTestId('budget.usd'), '10');
    await user.click(screen.getByTestId('budget.save'));

    await waitFor(() => expect(board.sent('PUT /orgs/AC/workflow')).toHaveLength(1));
    // Only verify's dollars differ from the workflow the board held.
    const expected = standardWorkflowJson();
    stepOf(expected, 'verify').budget['usd_micros'] = 10_000_000;
    expect(workflow()).toEqual(expected);
    expect(stepOf(workflow(), 'verify').budget).toEqual({ ...stepOf(standard, 'verify').budget, usd_micros: 10_000_000 });
    // The page reads the station again and shows what the board now holds.
    await waitFor(() => expect(screen.getByTestId('station.budget')).toHaveTextContent('4 000 000 tokens · 30 min · $10.00'));
  });

  it('the minutes and the tokens are saved as seconds and a count; what does not read is said and not sent', async () => {
    const { board, workflow } = boardWithVerify();
    const { user } = await renderApp(board, '/stations/verify');
    await user.click(await screen.findByTestId('station.budget.edit'));
    await user.clear(screen.getByTestId('budget.usd'));
    await user.type(screen.getByTestId('budget.usd'), 'ten');
    await user.clear(screen.getByTestId('budget.minutes'));
    await user.type(screen.getByTestId('budget.minutes'), '0');
    await user.clear(screen.getByTestId('budget.tokens'));
    await user.click(screen.getByTestId('budget.save'));
    expect(screen.getByText('An amount in US dollars, such as 10 or 2.50; 0 is no dollar ceiling.')).toBeInTheDocument();
    expect(screen.getByText('A whole number of minutes, at least 1.')).toBeInTheDocument();
    expect(screen.getByText('A whole number of tokens, at least 1.')).toBeInTheDocument();
    expect(board.sent('PUT /orgs/AC/workflow')).toHaveLength(0);

    await user.clear(screen.getByTestId('budget.usd'));
    await user.type(screen.getByTestId('budget.usd'), '3');
    await user.clear(screen.getByTestId('budget.minutes'));
    await user.type(screen.getByTestId('budget.minutes'), '45');
    await user.type(screen.getByTestId('budget.tokens'), '6 000 000');
    await user.click(screen.getByTestId('budget.save'));
    await waitFor(() => expect(board.sent('PUT /orgs/AC/workflow')).toHaveLength(1));
    expect(stepOf(workflow(), 'verify').budget).toEqual({ tokens: 6_000_000, seconds: 2_700, usd_micros: 3_000_000 });
    await waitFor(() => expect(screen.getByTestId('station.budget')).toHaveTextContent('6 000 000 tokens · 45 min · $3.00'));
  });

  it('saving what is already there sends nothing; a refusal is shown and the budget stays', async () => {
    const { board } = boardWithVerify();
    board.on(
      'PUT /orgs/AC/workflow',
      new Reply(422, {
        error: 'validation',
        message: 'the workflow is not valid',
        details: ['test: verify: the budget must allow some tokens and some seconds'],
      }),
    );
    const { user } = await renderApp(board, '/stations/verify');
    await user.click(await screen.findByTestId('station.budget.edit'));
    await user.click(screen.getByTestId('budget.save'));
    await waitFor(() => expect(screen.queryByTestId('budget.save')).toBeNull());
    expect(board.sent('PUT /orgs/AC/workflow')).toHaveLength(0);

    await user.click(screen.getByTestId('station.budget.edit'));
    await user.clear(screen.getByTestId('budget.usd'));
    await user.type(screen.getByTestId('budget.usd'), '0');
    await user.click(screen.getByTestId('budget.save'));
    expect(await screen.findByText('test: verify: the budget must allow some tokens and some seconds')).toBeInTheDocument();
    expect(board.sent('PUT /orgs/AC/workflow')[0]?.body).toMatchObject({ schema: 'workflow/v2' });
    expect(screen.getByTestId('station.budget')).toHaveTextContent('4 000 000 tokens · 30 min · $3.00');
  });

  it('a station no column runs has no budget to change', async () => {
    const { board } = boardWithVerify();
    board.on('GET /orgs/AC/stations/sort', {
      station: 'sort',
      column: null,
      place: null,
      model: null,
      effort: null,
      budget: null,
      runner_labels: [],
      tools: {},
      definition: { version: '1', body: 'You sort.', custom: false },
      builtin: 'You sort.',
      versions: [],
      lessons: [],
    });
    await renderApp(board, '/stations/sort');
    expect(await screen.findByTestId('station.configuration')).toHaveTextContent('No column: the workflow does not run it');
    expect(screen.queryByTestId('station.budget')).toBeNull();
    expect(screen.queryByTestId('station.budget.edit')).toBeNull();
  });
});
