import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  decodeFeatures,
  decodeItemFeatures,
  decodeProject,
  featuresByArea,
  problemText,
  subFeatureStatus,
  type Json,
} from '../../api/models';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import {
  featureMapJson,
  itemJson,
  projectJson,
  repositoryJson,
  surveyRunJson,
  surveySettingsJson,
  triageArtifactJson,
} from '../../test/fixtures';
import { renderApp } from '../../test/harness';

const map = '/orgs/AC/projects/main/feature-map';

beforeEach(() => {
  vi.spyOn(URL, 'createObjectURL').mockImplementation(() => 'blob:evidence');
  vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const resultJson = (over: Json = {}): Json => ({
  sub_feature: 'add-line',
  status: 'proved',
  at: '2026-11-19T10:00:00Z',
  item: 'AC-7',
  artifact_id: 'art-7',
  entry_points: ['Invoices › New'],
  evidence: [{ name: '01-line.png', media_type: 'image/png', bytes: 2048 }],
  requests: ['req-1'],
  second_view: null,
  reason: null,
  ...over,
});

const featureJson = (over: Json = {}): Json => ({
  repository: 'acme-api',
  id: 'issue-invoice',
  path: '.thrum/features/issue-invoice.md',
  url: 'https://github.com/acme/acme-api/blob/a1b2c3d/.thrum/features/issue-invoice.md',
  title: 'Issue an invoice',
  area: 'Sales',
  summary: 'A user issues an invoice to a customer.',
  screens: [
    { slug: 'invoice-list', title: 'Invoices' },
    { slug: 'nowhere', title: null },
  ],
  sub_features: [
    { id: 'add-line', text: 'adds a line', last: resultJson(), last_proved: { at: '2026-11-19T10:00:00Z', item: 'AC-7' } },
    {
      id: 'save-draft',
      text: 'saves it as a draft',
      last: resultJson({ sub_feature: 'save-draft', status: 'failed', reason: 'Save did nothing', evidence: [] }),
      last_proved: null,
    },
    { id: 'post', text: 'posts it', last: resultJson({ sub_feature: 'post', status: 'unreachable', reason: 'no customer', evidence: [] }), last_proved: null },
    { id: 'print', text: 'prints it', last: null, last_proved: null },
  ],
  entry_points: ['Invoices › New'],
  problems: [],
  warnings: ['the feature map has no screen nowhere'],
  sha: 'a1b2c3d4e5',
  read_at: '2026-11-20T08:00:00Z',
  ...over,
});

const brokenJson = (): Json =>
  featureJson({
    id: 'refund',
    title: 'refund',
    area: null,
    path: '.thrum/features/refund.md',
    url: null,
    screens: [],
    sub_features: [],
    entry_points: [],
    warnings: ['README.md does not list it'],
    problems: [
      { line: 0, message: '`## Sub-features` is missing' },
      { line: 3, message: 'area is missing' },
    ],
  });

const upkeepRunJson = (over: Json = {}): Json => ({
  id: 'up-1',
  project: 'main',
  status: 'done',
  trigger: 'manual',
  started_by: 'Sam',
  outcome: 'changed',
  summary: 'Two feature files corrected.',
  pull_requests: [
    { repository: 'acme-api', url: 'https://github.com/acme/acme-api/pull/400', branch: 'thrum/features-upkeep-2026-11-20' },
  ],
  findings: [{ feature: 'issue-invoice', text: 'Save does nothing on stage.', source: 'src/invoices.rs' }],
  cause: null,
  cost_usd_micros: 900_000,
  created_at: '2026-11-20T07:00:00Z',
  started_at: '2026-11-20T07:00:10Z',
  finished_at: '2026-11-20T07:20:00Z',
  ...over,
});

const featuresJson = (over: Json = {}): Json => ({
  project: 'main',
  project_name: 'Main',
  sources: [
    {
      repository: 'acme-api',
      github_full_name: 'acme/acme-api',
      branch: 'main',
      sha: 'a1b2c3d4e5',
      read_at: '2026-11-20T08:00:00Z',
      trigger: 'push',
      error: null,
      error_at: null,
      readme_problems: [{ line: 8, message: 'it lists gone.md, which is not there' }],
      ignored: [],
    },
    {
      repository: 'acme-web',
      github_full_name: 'acme/acme-web',
      branch: null,
      sha: null,
      read_at: null,
      trigger: 'lazy',
      error: 'GitHub answered 403 Forbidden for /repos/acme/acme-web',
      error_at: '2026-11-20T08:00:00Z',
      readme_problems: [],
      ignored: [],
    },
  ],
  features: [featureJson(), brokenJson()],
  counts: { features: 2, with_problems: 1, proved: 1, failed: 1, unreachable: 1, not_run: 0, untested: 1 },
  upkeep: {
    settings: surveySettingsJson({ schedule: null }),
    schedule_text: '',
    next_at: null,
    last: upkeepRunJson(),
    browser: true,
  },
  ...over,
});

function featuresBoard() {
  return new FakeBoard()
    .on('GET /orgs/AC/projects', [projectJson()])
    .on(`GET ${map}`, featureMapJson())
    .on(`GET ${map}/surveys`, [surveyRunJson()])
    .on(`GET ${map}/features`, featuresJson())
    .on(`POST ${map}/features/refresh`, { refreshed: [], features: featuresJson({ features: [featureJson()] }) })
    .on(`POST ${map}/upkeeps`, new Reply(202, upkeepRunJson({ id: 'up-2', status: 'queued', outcome: null, summary: null, pull_requests: [], findings: [] })))
    .on(`GET ${map}/features/issue-invoice`, {
      ...featureJson(),
      text: '---\nid: issue-invoice\n---\n# Issue an invoice\n',
      sub_features: (featureJson()['sub_features'] as Json[]).map((s) => ({ ...s, history: s['last'] ? [s['last']] : [] })),
      notes: [{ kind: 'drift', text: 'The button says Create, not New.', item: 'AC-7', at: '2026-11-19T10:00:00Z' }],
    })
    .on('GET /artifacts/art-7/files/01-line.png', 'png bytes');
}

describe('the features models', () => {
  it('reads features, an item’s features and a project’s doctor', () => {
    const f = decodeFeatures(featuresJson());
    expect(f.counts).toEqual({ features: 2, withProblems: 1, proved: 1, failed: 1, unreachable: 1, notRun: 0, untested: 1 });
    expect(f.features[0]!.subFeatures.map(subFeatureStatus)).toEqual(['proved', 'failed', 'unreachable', 'untested']);
    expect(f.features[0]!.subFeatures[0]!.lastProved?.item).toBe('AC-7');
    expect(f.upkeep.last?.pullRequests[0]?.branch).toBe('thrum/features-upkeep-2026-11-20');
    expect(featuresByArea(f.features).map((g) => g.area)).toEqual(['Sales', 'Other']);
    expect(f.features[1]!.problems.map(problemText)).toEqual(['`## Sub-features` is missing', 'line 3: area is missing']);
    // An older board sends no upkeep.
    expect(decodeFeatures({ project: 'main', features: [] }).upkeep.last).toBeNull();

    const item = decodeItemFeatures({
      named: [{ id: 'issue-invoice', repository: 'acme-api', change: 'change', sub_features: ['add-line'], title: 'Issue an invoice' }],
      runs: [{ artifact_id: 'art-7', at: '2026-11-19T10:00:00Z', results: [{ ...resultJson(), feature: 'issue-invoice', repository: 'acme-api' }], notes: [], left_out: [] }],
      deploy: { state: 'waiting', text: 'waiting for deploy of api#5 (stage runs 372c9eb)', waiting: ['api#5 (stage runs 372c9eb)'], since: '2026-11-20T08:00:00Z', next_at: '2026-11-20T08:05:00Z', attempts: 1 },
    });
    expect(item.runs[0]!.results[0]!.feature).toBe('issue-invoice');
    expect(item.deploy?.nextAt?.toISOString()).toBe('2026-11-20T08:05:00.000Z');

    const p = decodeProject({ ...projectJson(), doctor: { 'acme-api': { url: 'https://api.stage.example.com/v', pointer: '/git_sha' } } });
    expect(p.doctor['acme-api']).toEqual({ url: 'https://api.stage.example.com/v', pointer: '/git_sha', label: null });
    expect(decodeProject(projectJson()).doctor).toEqual({});
  });
});

describe('the Features tab', () => {
  it('lists the features by area with a dot per sub-feature, the last proof, problems, the file and its screens', async () => {
    const board = featuresBoard();
    await renderApp(board, '/feature-map/main?tab=features');
    const row = await screen.findByTestId('feature.acme-api.issue-invoice');
    expect(within(screen.getByTestId('features.area.Sales')).getByText('Issue an invoice')).toBeInTheDocument();
    const dots = within(screen.getByTestId('feature.acme-api.issue-invoice.dots')).getAllByRole('img');
    expect(dots.map((d) => d.getAttribute('aria-label'))).toEqual([
      'add-line: proved',
      'save-draft: failed',
      'post: unreachable',
      'print: not tested yet',
    ]);
    expect(dots.map((d) => d.className)).toEqual([
      'feature-dot feature-dot-proved',
      'feature-dot feature-dot-failed',
      'feature-dot feature-dot-unreachable',
      'feature-dot feature-dot-untested',
    ]);
    expect(screen.getByTestId('feature.acme-api.issue-invoice.proved')).toHaveTextContent('by AC-7');
    expect(screen.getByTestId('feature.acme-api.issue-invoice.file')).toHaveAttribute(
      'href',
      'https://github.com/acme/acme-api/blob/a1b2c3d/.thrum/features/issue-invoice.md',
    );
    const screens = screen.getByTestId('feature.acme-api.issue-invoice.screens');
    expect(within(screens).getByRole('link', { name: 'Invoices' })).toHaveAttribute('href', '#/feature-map/main?entry=invoice-list');
    expect(screens).toHaveTextContent('nowhere (not on the map)');
    expect(row).toHaveTextContent('the feature map has no screen nowhere');
    // A file with problems says each with its line, and is never proved.
    expect(screen.getByTestId('feature.acme-api.refund.problems')).toHaveTextContent(
      '.thrum/features/refund.md line 3: area is missing',
    );
    expect(screen.getByTestId('feature.acme-api.refund.proved')).toHaveTextContent('Never proved');
    expect(screen.getByTestId('features.area.Other')).toBeInTheDocument();
    // The repositories: the commit read, and why one could not be read.
    expect(screen.getByTestId('features.source.acme-api')).toHaveTextContent('main at a1b2c3d');
    expect(screen.getByTestId('features.source.acme-api')).toHaveTextContent('README.md line 8: it lists gone.md');
    expect(screen.getByTestId('features.source.acme-web.error')).toHaveTextContent('403 Forbidden');
    expect(screen.getByTestId('features.count.failed')).toHaveTextContent('1');
  });

  it('opens a feature with each sub-feature’s results, their evidence, the notes and the file', async () => {
    const board = featuresBoard();
    const { user } = await renderApp(board, '/feature-map/main?tab=features');
    await user.click(await screen.findByTestId('feature.acme-api.issue-invoice.toggle'));
    const detail = await screen.findByTestId('feature.acme-api.issue-invoice.detail');
    await waitFor(() => expect(within(detail).getByTestId('feature.acme-api.issue-invoice.detail.sub.add-line')).toBeInTheDocument());
    expect(board.sent(`GET ${map}/features/issue-invoice`)[0]?.query.get('repository')).toBe('acme-api');
    const failed = within(detail).getByTestId('feature.acme-api.issue-invoice.detail.sub.save-draft');
    expect(failed).toHaveTextContent('Save did nothing');
    expect(within(detail).getByTestId('feature.acme-api.issue-invoice.detail.sub.print')).toHaveTextContent(
      'No verify reported on it yet.',
    );
    // The picture comes from the artifact's files.
    const proved = within(detail).getByTestId('feature.acme-api.issue-invoice.detail.sub.add-line');
    await waitFor(() => expect(within(proved).getByAltText('01-line.png')).toHaveAttribute('src', 'blob:evidence'));
    // What the feature looks like now: the pictures of its last results as a
    // slideshow, each said with its sub-feature and the item whose verify saved it.
    const slides = within(detail).getByTestId('feature.acme-api.issue-invoice.detail.slides');
    expect(within(slides).getByTestId('feature.acme-api.issue-invoice.detail.slides.count')).toHaveTextContent('1 of 1');
    expect(within(slides).getByTestId('feature.acme-api.issue-invoice.detail.slides.title')).toHaveTextContent('Step 1 · Line');
    expect(slides).toHaveTextContent('add-line · AC-7,');
    await waitFor(() => expect(within(slides).getByAltText('01-line.png')).toHaveAttribute('src', 'blob:evidence'));
    // However many places show it, its bytes are fetched once.
    expect(board.sent('GET /artifacts/art-7/files/01-line.png')).toHaveLength(1);
    await user.click(screen.getByTestId('feature.acme-api.issue-invoice.pictures'));
    const viewer = await screen.findByTestId('evidence.viewer');
    expect(within(viewer).getByTestId('evidence.viewer.title')).toHaveTextContent('Step 1 · Line');
    await user.click(within(viewer).getByText('Close'));
    await waitFor(() => expect(screen.queryByTestId('evidence.viewer')).toBeNull());
    expect(board.sent('GET /artifacts/art-7/files/01-line.png')).toHaveLength(1);
    expect(within(detail).getByTestId('feature.acme-api.issue-invoice.detail.notes')).toHaveTextContent(
      'The button says Create, not New.',
    );
    await user.click(within(detail).getByTestId('feature.acme-api.issue-invoice.detail.text-toggle'));
    expect(within(detail).getByTestId('feature.acme-api.issue-invoice.detail.text')).toHaveTextContent('# Issue an invoice');
  });

  it('reads the repositories again on Refresh and starts an upkeep, whose draft pull request and findings it shows', async () => {
    const board = featuresBoard();
    const { user } = await renderApp(board, '/feature-map/main?tab=features');
    const upkeep = await screen.findByTestId('upkeep.panel');
    expect(within(upkeep).getByTestId('upkeep.outcome')).toHaveTextContent('changed');
    expect(within(upkeep).getByTestId('upkeep.pull')).toHaveAttribute('href', 'https://github.com/acme/acme-api/pull/400');
    expect(within(upkeep).getByTestId('upkeep.findings')).toHaveTextContent('Save does nothing on stage.');
    await user.click(within(upkeep).getByTestId('upkeep.now'));
    await waitFor(() => expect(board.sent(`POST ${map}/upkeeps`)).toHaveLength(1));
    await waitFor(() => expect(within(screen.getByTestId('upkeep.panel')).getByTestId('upkeep.last')).toHaveTextContent('Waiting for a runner'));

    await user.click(screen.getByTestId('features.refresh'));
    await waitFor(() => expect(board.sent(`POST ${map}/features/refresh`)).toHaveLength(1));
    await waitFor(() => expect(screen.queryByTestId('feature.acme-api.refund')).not.toBeInTheDocument());
  });

  it('is read only once its tab is chosen, and the map stays the first tab', async () => {
    const board = featuresBoard();
    const { user } = await renderApp(board, '/feature-map/main');
    await screen.findByTestId('map.entries');
    expect(board.sent(`GET ${map}/features`)).toHaveLength(0);
    await user.click(screen.getByTestId('map.tab.features'));
    await screen.findByTestId('features');
    expect(board.sent(`GET ${map}/features`)).toHaveLength(1);
  });
});

const itemFeaturesJson = (over: Json = {}): Json => ({
  named: [
    { id: 'issue-invoice', repository: 'acme-api', change: 'change', sub_features: ['add-line', 'save-draft'], title: 'Issue an invoice' },
    { id: 'gone', repository: null, change: 'uses', sub_features: [], title: null },
  ],
  runs: [
    {
      artifact_id: 'art-7',
      at: '2026-11-19T10:00:00Z',
      results: [
        { ...resultJson(), feature: 'issue-invoice', repository: 'acme-api' },
        { ...resultJson({ sub_feature: 'save-draft', status: 'failed', reason: 'Save did nothing', evidence: [] }), feature: 'issue-invoice', repository: 'acme-api' },
      ],
      notes: [{ feature: 'issue-invoice', kind: 'gotcha', text: 'Pick a branch first.' }],
      left_out: [],
    },
  ],
  deploy: null,
  ...over,
});

describe('an item’s features', () => {
  it('shows what the spec names, what verify proved, and that verify waits for a deploy', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'test' }))
      .on(
        'GET /items/AC-1/features',
        itemFeaturesJson({
          deploy: {
            state: 'waiting',
            text: 'waiting for deploy of api#5 (stage runs 372c9eb)',
            waiting: ['api#5 (stage runs 372c9eb)'],
            since: '2026-11-20T08:00:00Z',
            next_at: '2099-11-20T08:05:00Z',
            attempts: 2,
          },
        }),
      );
    await renderApp(board, '/items/AC-1');
    const section = await screen.findByTestId('item.features');
    expect(within(section).getByTestId('item.features.deploy')).toHaveTextContent('Waiting for deploy of api#5 (stage runs 372c9eb)');
    expect(within(section).getByTestId('item.features.deploy')).toHaveTextContent('checked 2 times');
    expect(within(section).getByTestId('item.features.named.issue-invoice')).toHaveTextContent('the change changes it, add-line, save-draft');
    expect(within(section).getByTestId('item.features.named.gone')).toHaveTextContent('no repository defines it');
    const failed = within(section).getByTestId('item.features.result.issue-invoice.save-draft');
    expect(within(failed).getByRole('img')).toHaveAttribute('aria-label', 'failed');
    expect(failed).toHaveTextContent('Save did nothing');
    expect(within(section).getByTestId('item.features.run.art-7.notes')).toHaveTextContent('Pick a branch first.');
  });

  it('says the wait is held for staff after six hours', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'test' }))
      .on(
        'GET /items/AC-1/features',
        itemFeaturesJson({
          named: [],
          runs: [],
          deploy: { state: 'held', text: 'waiting for deploy of api#5 (stage runs 372c9eb)', waiting: [], since: '2026-11-20T02:00:00Z', next_at: null, attempts: 7 },
        }),
      );
    await renderApp(board, '/items/AC-1');
    expect(await screen.findByTestId('item.features.deploy')).toHaveTextContent('Held for staff: waiting for deploy of api#5');
  });

  it('shows nothing when the board has nothing to say, and nothing to a tester', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'test' }))
      .on('GET /items/AC-1/features', itemFeaturesJson({ named: [], runs: [], deploy: null }));
    await renderApp(board, '/items/AC-1');
    await screen.findByTestId('item.description');
    await waitFor(() => expect(board.sent('GET /items/AC-1/features')).toHaveLength(1));
    expect(screen.queryByTestId('item.features')).not.toBeInTheDocument();
    cleanup();
    const tester = new FakeBoard().on('GET /items/AC-1', itemJson({ state: 'test' })).on('GET /items/AC-1/features', itemFeaturesJson());
    await renderApp(tester, '/items/AC-1', 'tester');
    await screen.findByTestId('item.description');
    expect(tester.sent('GET /items/AC-1/features')).toHaveLength(0);
  });

  it('on a verify artifact, shows that run’s results only', async () => {
    const verify = { ...triageArtifactJson(), id: 'art-7', item: 'AC-1', station: { kind: 'verify', name: 'verify', version: '7' } };
    const board = new FakeBoard()
      .on('GET /artifacts/art-7', verify)
      .on('GET /items/AC-1/features', itemFeaturesJson())
      .on('GET /artifacts/art-7/files/01-line.png', 'png bytes');
    await renderApp(board, '/artifacts/art-7');
    const section = await screen.findByTestId('artifact.features');
    expect(within(section).getByTestId('item.features.run.art-7')).toBeInTheDocument();
    expect(within(section).queryByTestId('item.features.named')).not.toBeInTheDocument();
  });
});

describe('the doctor of a repository', () => {
  it('is set as a form and removed, through the project endpoint', async () => {
    const project: Json = {
      ...projectJson('main', 'Main', [repositoryJson()]),
      doctor: {},
    };
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', () => [project])
      .on('PATCH /orgs/AC/projects/main', (r: Recorded) => {
        const patch = (r.body as Json)['doctor'] as Json;
        const doctor = { ...(project['doctor'] as Json) };
        for (const [name, v] of Object.entries(patch)) {
          if (v == null) delete doctor[name];
          else doctor[name] = v;
        }
        project['doctor'] = doctor;
        return project;
      });
    const { user } = await renderApp(board, '/settings/projects');
    await user.click(await screen.findByTestId('repository.acme-api.doctor.add'));
    const dialog = await screen.findByRole('dialog');
    const url = within(dialog).getByLabelText(/Address that says what commit stage runs/);
    await user.type(url, 'ftp://x');
    const inputs = within(dialog).getAllByRole('textbox');
    expect((inputs[1] as HTMLInputElement).value).toBe('/git_sha');
    await user.clear(url);
    await user.type(url, 'https://api.stage.example.com/api/v1/version');
    await user.click(within(dialog).getByRole('button', { name: 'Save' }));
    await waitFor(() =>
      expect(board.sent('PATCH /orgs/AC/projects/main')[0]?.body).toEqual({
        doctor: { 'acme-api': { url: 'https://api.stage.example.com/api/v1/version', pointer: '/git_sha' } },
      }),
    );
    const line = await screen.findByTestId('repository.acme-api.doctor');
    await waitFor(() => expect(line).toHaveTextContent('stage: https://api.stage.example.com/api/v1/version /git_sha'));
    await user.click(within(line).getByTestId('repository.acme-api.doctor.remove'));
    await waitFor(() =>
      expect(board.sent('PATCH /orgs/AC/projects/main')[1]?.body).toEqual({ doctor: { 'acme-api': null } }),
    );
    expect(await screen.findByTestId('repository.acme-api.doctor.add')).toBeInTheDocument();
  });
});
