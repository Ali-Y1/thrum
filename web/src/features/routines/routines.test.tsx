import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard, Reply } from '../../test/fake-board';
import { projectJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { readSchedule, writeSchedule } from './routines';

afterEach(() => cleanup());

const body = {
  title: 'Production errors',
  project: 'main',
  instructions: 'Read the error logs.',
  schedule: '0 7 * * *',
  timezone: 'UTC',
  enabled: true,
  model: 'claude-sonnet-5-5',
  effort: 'medium',
  max_usd_micros: 2_000_000,
  max_turns: 40,
  timeout_seconds: 1800,
  queue_seconds: 3600,
  runner_labels: [],
  connections: [{ connection: 'grafana', tools: [] }],
  findings: { item_kind: 'bug', labels: ['routine'] },
};

const runJson = (o: Record<string, unknown> = {}) => ({
  id: 'run-1',
  status: 'done',
  trigger: 'schedule',
  started_by: null,
  summary: 'Two problems in the last day.',
  cause: null,
  cost_usd_micros: 150_000,
  proposed: 2,
  repeats: 0,
  created_at: '2026-11-05T07:00:00Z',
  started_at: '2026-11-05T07:00:10Z',
  finished_at: '2026-11-05T07:04:10Z',
  ...o,
});

const routineJson = (o: Record<string, unknown> = {}) => ({
  name: 'prod-errors',
  title: 'Production errors',
  project: 'main',
  enabled: true,
  schedule: '0 7 * * *',
  schedule_text: 'At 07:00.',
  timezone: 'UTC',
  next_run_at: '2099-11-06T07:00:00Z',
  last_run: runJson(),
  recent: [
    { id: 'run-1', status: 'done', created_at: '2026-11-05T07:00:00Z' },
    { id: 'run-0', status: 'failed', created_at: '2026-11-04T07:00:00Z' },
  ],
  proposed: 1,
  body,
  updated_by: 'Kim',
  updated_at: '2026-11-05T06:00:00Z',
  ...o,
});

const findingJson = (o: Record<string, unknown> = {}) => ({
  id: 'f-1',
  run_id: 'run-1',
  routine: 'prod-errors',
  routine_title: 'Production errors',
  title: 'Invoice export times out',
  body: '41 timeouts on /invoices/export.',
  severity: 'high',
  status: 'proposed',
  repeat_of: null,
  seen: 1,
  last_seen_at: '2026-11-05T07:04:00Z',
  item: null,
  matches: [{ key: 'AC-9', title: 'Export is slow', state: 'build', outcome: null, similarity: 0.62 }],
  decided_by: null,
  decided_at: null,
  created_at: '2026-11-05T07:04:00Z',
  ...o,
});

const connectionJson = (o: Record<string, unknown> = {}) => ({
  name: 'grafana',
  title: 'Grafana',
  description: 'Production logs.',
  template: 'grafana',
  enabled: true,
  kind: 'http',
  body: { title: 'Grafana', server: { type: 'http', url: 'https://grafana.example/mcp' } },
  secrets: [],
  health: 'ok',
  health_message: '2 tools',
  checked_at: '2026-11-05T06:00:00Z',
  tools: [
    { name: 'query_loki_logs', description: 'Query logs.' },
    { name: 'search_dashboards', description: 'Find dashboards.' },
  ],
  routines: [],
  updated_by: 'Kim',
  updated_at: '2026-11-05T06:00:00Z',
  ...o,
});

const runView = (o: Record<string, unknown> = {}) => ({
  ...runJson(),
  org: 'AC',
  routine: 'prod-errors',
  routine_title: 'Production errors',
  report: '## Errors\n\n- 41 timeouts',
  reported_at: '2026-11-05T07:04:00Z',
  findings: [findingJson()],
  ...o,
});

describe('a routine schedule', () => {
  it('reads the usual cron shapes as choices, and the rest as cron', () => {
    expect(readSchedule('0 7 * * 1-5').kind).toBe('weekdays');
    expect(readSchedule('30 * * * *')).toMatchObject({ kind: 'hourly', minute: 30 });
    expect(readSchedule('5 */6 * * *')).toMatchObject({ kind: 'every', every: 6, minute: 5 });
    expect(readSchedule('0 9 * * 1')).toMatchObject({ kind: 'weekly', day: 1, hour: 9 });
    expect(readSchedule('0 9 1 * *').kind).toBe('custom');
    expect(writeSchedule({ ...readSchedule('0 7 * * *'), kind: 'weekdays', hour: 8, minute: 15 })).toBe('15 8 * * 1-5');
  });
});

describe('Routines', () => {
  it('shows each routine as a card that opens it, the figures, and what waits; a finding is filed in one click', async () => {
    let filed = false;
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/routines', [routineJson()])
      .on('GET /orgs/AC/routine-findings', () => (filed ? [] : [findingJson()]))
      .on('POST /routine-findings/f-1/file', () => {
        filed = true;
        return findingJson({ status: 'filed', item: { key: 'AC-14', title: 'Invoice export times out', state: 'plan' } });
      });
    const { user } = await renderApp(board, '/routines');
    const card = await screen.findByTestId('routine.prod-errors');
    expect(card.tagName).toBe('A');
    expect(card).toHaveAttribute('href', '#/routines/prod-errors');
    expect(card).toHaveTextContent('Production errors');
    expect(card).toHaveTextContent('At 07:00.');
    expect(card).toHaveTextContent('Two problems in the last day.');
    expect(within(card).getByTestId('routine.prod-errors.proposed')).toHaveTextContent('1 waiting');
    expect(within(card).getByLabelText('Recent runs').children).toHaveLength(2);
    expect(screen.getByTestId('routines.figures')).toHaveTextContent('1 of 1');
    expect(await screen.findByTestId('nav.routines.badge')).toHaveTextContent('1');
    const finding = await screen.findByTestId('finding.f-1');
    expect(finding).toHaveTextContent('Invoice export times out');
    expect(within(finding).getByTestId('finding.f-1.matches')).toHaveTextContent('AC-9 Export is slow (build)');
    await user.click(within(finding).getByTestId('finding.f-1.file'));
    expect(await screen.findByText('Filed AC-14.')).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByTestId('routines.waiting')).not.toBeInTheDocument());
  });

  it('filters what waits by severity; adds a finding to the item it is like, or dismisses it', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/routines', [routineJson()])
      .on('GET /orgs/AC/routine-findings', [findingJson(), findingJson({ id: 'f-2', title: 'Login fails', severity: 'low', matches: [] })])
      .on('POST /routine-findings/f-1/attach', findingJson({ status: 'attached' }))
      .on('POST /routine-findings/f-2/dismiss', findingJson({ id: 'f-2', status: 'dismissed' }));
    const { user } = await renderApp(board, '/routines');
    await screen.findByTestId('finding.f-2');
    await user.click(screen.getByTestId('inbox.severity.high'));
    expect(screen.queryByTestId('finding.f-2')).not.toBeInTheDocument();
    await user.click(screen.getByTestId('inbox.severity.all'));
    await user.click(screen.getByTestId('finding.f-1.attach'));
    expect(screen.getByTestId('form.item')).toHaveValue('AC-9');
    await user.click(screen.getByTestId('form.submit'));
    await waitFor(() => expect(board.sent('POST /routine-findings/f-1/attach')[0]?.body).toEqual({ item: 'AC-9' }));
    await user.click(screen.getByTestId('finding.f-2.dismiss'));
    await waitFor(() => expect(board.sent('POST /routine-findings/f-2/dismiss')).toHaveLength(1));
  });

  it('creates a routine with a form: a schedule by choice, a connection with some of its tools', async () => {
    let tries = 0;
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/routines', [])
      .on('GET /orgs/AC/routine-findings', [])
      .on('GET /orgs/AC/connections', [connectionJson()])
      .on('PUT /orgs/AC/routines/prod-errors', () => {
        tries += 1;
        return tries === 1
          ? new Reply(422, { error: 'invalid', message: 'the routine is refused', details: ['instructions are empty: say what the routine checks'] })
          : routineJson();
      })
      .on('GET /orgs/AC/routines/prod-errors', { routine: routineJson(), runs: [runJson()] });
    const { user } = await renderApp(board, '/routines');
    expect(await screen.findByTestId('routines.empty')).toHaveTextContent('No routines yet');
    await user.click(screen.getByTestId('routines.new'));
    await user.type(await screen.findByTestId('routine.name'), 'prod-errors');
    await user.type(screen.getByTestId('routine.title'), 'Production errors');
    await user.click(screen.getByTestId('routine.schedule.daily'));
    fireEvent.change(screen.getByTestId('routine.time'), { target: { value: '06:30' } });
    await user.click(await screen.findByTestId('routine.connection.grafana.on'));
    await user.click(screen.getByTestId('routine.connection.grafana.tools.some'));
    await user.click(screen.getByTestId('routine.save'));
    expect(await screen.findByText(/instructions are empty/)).toBeInTheDocument();
    const sent = board.sent('PUT /orgs/AC/routines/prod-errors')[0]?.body as Record<string, unknown>;
    expect(sent['title']).toBe('Production errors');
    expect(sent['schedule']).toBe('30 6 * * *');
    expect(sent['connections']).toEqual([{ connection: 'grafana', tools: ['query_loki_logs'] }]);
    expect(sent['project']).toBe('main');
  });

  it('fills the form from an uploaded JSON file', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/routine-findings', [])
      .on('GET /orgs/AC/connections', [connectionJson()]);
    const { user } = await renderApp(board, '/routines/new');
    const file = new File([JSON.stringify({ ...body, title: 'From a file', schedule: '15 */4 * * *' })], 'r.json', {
      type: 'application/json',
    });
    await user.upload(await screen.findByTestId('routine.json.file'), file);
    await waitFor(() => expect(screen.getByTestId('routine.title')).toHaveValue('From a file'));
    expect(screen.getByTestId('routine.schedule.every')).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByTestId('routine.json.download')).toBeInTheDocument();
  });

  it('shows a routine in tabs: what waits and its runs; a whole run row opens the run; pause and run now', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/routine-findings', [findingJson()])
      .on('GET /orgs/AC/connections', [connectionJson()])
      .on('GET /orgs/AC/routines/prod-errors', {
        routine: routineJson(),
        runs: [runJson(), runJson({ id: 'run-0', status: 'skipped', summary: null, cause: "the org's monthly cap is reached", proposed: 0 })],
      })
      .on('PUT /orgs/AC/routines/prod-errors', routineJson({ enabled: false, next_run_at: null }))
      .on('POST /orgs/AC/routines/prod-errors/run', runJson({ id: 'run-2', status: 'queued', trigger: 'manual', summary: null }))
      .on('GET /routine-runs/run-1', runView())
      .on('GET /routine-runs/run-2', runView({ id: 'run-2', status: 'queued', summary: null, report: null, findings: [], cost_usd_micros: 0 }));
    const { user } = await renderApp(board, '/routines/prod-errors');
    expect(await screen.findByTestId('routine.figures')).toHaveTextContent('1 of 1');
    expect(screen.getByTestId('routine.tabs.overview')).toHaveTextContent('1');
    expect(screen.getByTestId('finding.f-1')).toBeInTheDocument();
    await user.click(screen.getByTestId('routine.tabs.runs'));
    const runs = screen.getAllByTestId('routine.runs')[1]!;
    expect(within(runs).getByTestId('run.run-0')).toHaveTextContent("the org's monthly cap is reached");
    expect(within(runs).getByTestId('run.run-1')).toHaveTextContent('4 min 0 s');
    await user.click(screen.getByTestId('routine.toggle'));
    await waitFor(() =>
      expect((board.sent('PUT /orgs/AC/routines/prod-errors')[0]?.body as Record<string, unknown>)['enabled']).toBe(false),
    );
    // Anywhere on the row opens the run: its figures, its findings, its report.
    await user.click(within(runs).getByTestId('run.run-1').querySelector('.small')!);
    expect(await screen.findByTestId('run.summary')).toHaveTextContent('Done');
    expect(screen.getByTestId('run.summary')).toHaveTextContent('4 min 0 s');
    expect(screen.getByTestId('run.findings')).toHaveTextContent('Invoice export times out');
    expect(screen.getByTestId('run.report')).toHaveTextContent('41 timeouts');
  });

  it('runs a routine now and shows the run waiting for a runner', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/routine-findings', [])
      .on('GET /orgs/AC/connections', [connectionJson()])
      .on('GET /orgs/AC/routines/prod-errors', { routine: routineJson(), runs: [runJson()] })
      .on('POST /orgs/AC/routines/prod-errors/run', runJson({ id: 'run-2', status: 'queued', trigger: 'manual', summary: null }))
      .on('GET /routine-runs/run-2', runView({ id: 'run-2', status: 'queued', summary: null, report: null, findings: [], cost_usd_micros: 0 }));
    const { user } = await renderApp(board, '/routines/prod-errors');
    await user.click(await screen.findByTestId('routine.run'));
    expect(await screen.findByTestId('run.waiting')).toHaveTextContent('Waiting for a runner');
    expect(screen.queryByTestId('run.findings')).not.toBeInTheDocument();
  });
});
