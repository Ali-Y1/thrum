import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard } from '../../test/fake-board';
import { orgDetailJson, projectJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { browserArgs, browserTools, fromJson } from './connections';

afterEach(() => cleanup());

const connectionJson = (o: Record<string, unknown> = {}) => ({
  name: 'grafana',
  title: 'Grafana',
  description: 'Production logs.',
  template: 'grafana',
  enabled: true,
  kind: 'http',
  body: {
    title: 'Grafana',
    description: 'Production logs.',
    template: 'grafana',
    server: { type: 'http', url: 'https://grafana.example/mcp', headers: { Authorization: 'Bearer ${GRAFANA_TOKEN}' } },
    grants: { stations: [] },
  },
  secrets: ['GRAFANA_TOKEN'],
  health: 'unknown',
  health_message: null,
  checked_at: null,
  tools: null,
  routines: ['prod-errors'],
  updated_by: 'Kim',
  updated_at: '2026-11-05T06:00:00Z',
  ...o,
});

const secretJson = { name: 'GRAFANA_TOKEN', project: null, stations: [], sessions: false, connections: true, board_own: false, key_matches: true, opens: true, set_by: 'Kim', set_at: '2026-11-05T06:00:00Z' };

const board = () =>
  new FakeBoard()
    .on('GET /orgs/AC/projects', [projectJson()])
    .on('GET /orgs/AC/routine-findings', [])
    .on('GET /orgs/AC/secrets', [secretJson]);

describe('Connections', () => {
  it('lists the connections with their health and who uses them, and the presets to start from', async () => {
    // The old address still opens it, as a page of the settings.
    await renderApp(board().on('GET /orgs/AC/connections', [connectionJson()]), '/connections');
    const tile = await screen.findByTestId('connection.grafana');
    expect(tile).toHaveAttribute('href', '#/settings/connections/grafana');
    expect(window.location.hash).toBe('#/settings/connections');
    expect(tile).toHaveTextContent('Not checked');
    expect(tile).toHaveTextContent('Used by: routine prod-errors');
    const presets = screen.getByTestId('connections.templates');
    for (const t of ['grafana', 'github', 'sentry', 'browser', 'http', 'stdio']) {
      expect(within(presets).getByTestId(`template.${t}`)).toBeInTheDocument();
    }
    // Under Integrations in the settings' side nav, no longer in the main nav.
    expect(screen.getByTestId('tab.connections')).toHaveAttribute('aria-current', 'page');
    expect(screen.queryByTestId('nav.connections')).toBeNull();
    expect(screen.queryByTestId('nav.runners')).toBeNull();
    expect(screen.queryByTestId('nav.secrets')).toBeNull();
    expect(screen.getByTestId('nav.settings')).toBeInTheDocument();
  });

  it('starts a GitHub connection from its preset, warns of a token in clear, and saves the form', async () => {
    const b = board().on('GET /orgs/AC/connections', []).on('PUT /orgs/AC/connections/github', connectionJson({ name: 'github' }));
    const { user } = await renderApp(b, '/connections/new?template=github');
    expect(await screen.findByTestId('connection.url')).toHaveValue('https://api.githubcopilot.com/mcp/');
    expect(screen.getByTestId('connection.name')).toHaveValue('github');
    expect(screen.getByTestId('connection.secrets')).toHaveTextContent('${GRAFANA_TOKEN}');
    const value = screen.getByTestId('connection.headers.0.value');
    await user.clear(value);
    await user.type(value, 'Bearer ghp_in_clear');
    expect(screen.getByTestId('connection.clear')).toHaveTextContent('Authorization holds a credential in clear');
    await user.clear(value);
    await user.type(value, 'Bearer ${{GITHUB_TOKEN}');
    expect(screen.queryByTestId('connection.clear')).not.toBeInTheDocument();
    await user.click(screen.getByTestId('grant.review.on'));
    await user.click(screen.getByTestId('connection.save'));
    await waitFor(() => expect(b.sent('PUT /orgs/AC/connections/github')).toHaveLength(1));
    const sent = b.sent('PUT /orgs/AC/connections/github')[0]!.body as Record<string, unknown>;
    expect(sent['server']).toEqual({ type: 'http', url: 'https://api.githubcopilot.com/mcp/', headers: { Authorization: 'Bearer ${GITHUB_TOKEN}' } });
    expect(sent['grants']).toEqual({ stations: [{ station: 'review', tools: [] }] });
  });

  it('starts the browser from its preset: a command granted to verify, its files in THRUM_OUT_DIR', async () => {
    const b = board().on('GET /orgs/AC/connections', []).on('PUT /orgs/AC/connections/browser', connectionJson({ name: 'browser' }));
    const { user } = await renderApp(b, '/connections/new?template=browser');
    expect(await screen.findByTestId('connection.name')).toHaveValue('browser');
    await user.click(screen.getByTestId('connection.save'));
    await waitFor(() => expect(b.sent('PUT /orgs/AC/connections/browser')).toHaveLength(1));
    const sent = b.sent('PUT /orgs/AC/connections/browser')[0]!.body as Record<string, unknown>;
    expect(sent['template']).toBe('browser');
    expect(sent['server']).toEqual({ type: 'stdio', command: 'npx', args: browserArgs, env: {} });
    expect(browserArgs).toContain('--output-dir=${THRUM_OUT_DIR}');
    expect(browserArgs.find((a) => a.startsWith('@playwright/mcp@'))).toMatch(/@\d+\.\d+\.\d+$/);
    expect(sent['grants']).toEqual({ stations: [{ station: 'verify', tools: browserTools }] });
    expect(browserTools).not.toContain('browser_run_code_unsafe');
    expect(browserTools).not.toContain('browser_evaluate');
  });

  it('checks a connection, then grants a station only some of the tools it found', async () => {
    const checked = connectionJson({ health: 'ok', health_message: '2 tools', tools: [
      { name: 'query_loki_logs', description: 'Query logs.' },
      { name: 'search_dashboards', description: 'Find dashboards.' },
    ] });
    const b = board()
      .on('GET /orgs/AC/connections', [connectionJson()])
      .on('GET /orgs/AC/connections/grafana', connectionJson())
      .on('POST /orgs/AC/connections/grafana/check', checked)
      .on('PUT /orgs/AC/connections/grafana', checked);
    const { user } = await renderApp(b, '/connections/grafana');
    const check = await screen.findByTestId('connection.check');
    b.on('GET /orgs/AC/connections/grafana', checked);
    await user.click(check);
    expect(await screen.findByText('It works: 2 tools.')).toBeInTheDocument();
    expect(await screen.findByText('query_loki_logs', { selector: '.mono' })).toBeInTheDocument();
    await user.click(screen.getByTestId('grant.triage.on'));
    await user.click(screen.getByTestId('grant.triage.tools.some'));
    await user.click(screen.getByTestId('connection.save'));
    await waitFor(() => expect(b.sent('PUT /orgs/AC/connections/grafana')).toHaveLength(1));
    const sent = b.sent('PUT /orgs/AC/connections/grafana')[0]!.body as { grants: unknown };
    expect(sent.grants).toEqual({ stations: [{ station: 'triage', tools: ['query_loki_logs'] }] });
  });

  it('reads Claude Code’s mcpServers JSON as a connection', async () => {
    expect(fromJson({ mcpServers: { Sentry: { type: 'http', url: 'https://mcp.sentry.dev/mcp' } } })).toEqual({
      name: 'Sentry',
      body: { title: 'Sentry', server: { type: 'http', url: 'https://mcp.sentry.dev/mcp', headers: {} }, grants: { stations: [] } },
    });
    expect(fromJson({ command: 'mcp-grafana', env: { GRAFANA_URL: 'x' } })?.body.server).toEqual({
      type: 'stdio',
      command: 'mcp-grafana',
      args: [],
      env: { GRAFANA_URL: 'x' },
    });
    expect(fromJson({ nothing: true })).toBeNull();
    const b = board().on('GET /orgs/AC/connections', []);
    const { user } = await renderApp(b, '/connections/new');
    const file = new File([JSON.stringify({ mcpServers: { sentry: { url: 'https://mcp.sentry.dev/mcp' } } })], 'mcp.json', {
      type: 'application/json',
    });
    await user.upload(await screen.findByTestId('connection.json.file'), file);
    await waitFor(() => expect(screen.getByTestId('connection.url')).toHaveValue('https://mcp.sentry.dev/mcp'));
    expect(screen.getByTestId('connection.name')).toHaveValue('sentry');
  });
});

describe('a station page', () => {
  it('grants the station a connection and some of its tools, saved on the connection', async () => {
    const checked = connectionJson({ health: 'ok', health_message: '2 tools', tools: [
      { name: 'query_loki_logs', description: 'Query logs.' },
      { name: 'search_dashboards', description: 'Find dashboards.' },
    ] });
    const granted = (tools: string[]) =>
      connectionJson({ ...checked, body: { ...checked.body, grants: { stations: [{ station: 'triage', tools }] } } });
    const b = board()
      .on('GET /orgs/AC', orgDetailJson())
      .on('GET /orgs/AC/connections', [checked])
      .on('GET /orgs/AC/stations/triage', {
        station: 'triage', column: 'plan', place: 0, model: null, effort: null, budget: null, runner_labels: [],
        tools: {}, definition: { version: '1', body: 'You triage.', custom: false }, builtin: 'You triage.',
        versions: [], lessons: [],
      })
      .on('PUT /orgs/AC/connections/grafana', (r: { body: { grants: { stations: { tools: string[] }[] } } }) =>
        granted(r.body.grants.stations[0]?.tools ?? []),
      );
    const { user } = await renderApp(b, '/stations/triage');
    const row = await screen.findByTestId('station.connection.grafana');
    expect(row).toHaveTextContent('Grafana');
    expect(row).toHaveTextContent('Works');
    await user.click(within(row).getByTestId('station.connection.grafana.on'));
    await waitFor(() => expect(b.sent('PUT /orgs/AC/connections/grafana')).toHaveLength(1));
    expect((b.sent('PUT /orgs/AC/connections/grafana')[0]!.body as { grants: unknown }).grants).toEqual({
      stations: [{ station: 'triage', tools: [] }],
    });
    expect(await screen.findByText('Grafana: granted to Triage.')).toBeInTheDocument();
    await user.click(await screen.findByTestId('station.connection.grafana.tools.some'));
    await waitFor(() => expect(b.sent('PUT /orgs/AC/connections/grafana')).toHaveLength(2));
    expect((b.sent('PUT /orgs/AC/connections/grafana')[1]!.body as { grants: unknown }).grants).toEqual({
      stations: [{ station: 'triage', tools: ['query_loki_logs'] }],
    });
  });
});
