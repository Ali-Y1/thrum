import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { decodeFeatureMap, type Json } from '../../api/models';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import {
  featureMapJson,
  flowMapJson,
  mapChangeJson,
  mapEntryJson,
  mapFlowJson,
  mapProposalJson,
  projectJson,
  surveyJson,
  surveyRunJson,
  surveySettingsJson,
} from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { entryTree, fieldText, landingProject, readActions, readApi, readMenu, readShortcuts, readSteps } from './feature-map';

const map = '/orgs/AC/projects/main/feature-map';

// The screenshots become object URLs; each is given back when it goes.
let made = 0;
beforeEach(() => {
  made = 0;
  vi.spyOn(URL, 'createObjectURL').mockImplementation(() => `blob:shot-${++made}`);
  vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const earlier = surveyRunJson({
  id: 'sv-0',
  status: 'failed',
  summary: null,
  cause: 'The app did not answer at its base address.',
  seen: 0,
  added: 0,
  stale: 0,
  proposed: 0,
  cost_usd_micros: 30_000,
  created_at: '2026-11-10T06:00:00Z',
});

/**
 * A board whose map holds what is written to it: `put` replaces (or adds) an entry, `drop`
 * removes one, and the next read of the map answers with them.
 */
function mapBoard(over: Json = {}) {
  const state = featureMapJson(over);
  const entries = () => state['entries'] as Json[];
  const entry = (slug: string) => entries().find((e) => e['slug'] === slug)!;
  const put = (slug: string, next: Json) => {
    const at = entries().findIndex((e) => e['slug'] === slug);
    if (at >= 0) entries()[at] = next;
    else entries().push(next);
    return next;
  };
  const drop = (slug: string) => {
    state['entries'] = entries().filter((e) => e['slug'] !== slug);
  };
  const board = new FakeBoard()
    .on('GET /orgs/AC/projects', [projectJson()])
    .on(`GET ${map}`, () => state)
    .on(`GET ${map}/surveys`, [surveyRunJson(), earlier])
    .on(`GET ${map}/entries/invoice-list/screenshot`, 'png bytes');
  return { board, state, entry, put, drop };
}

describe('the project the feature map opens', () => {
  it('is the one last viewed on this device, else the one with the most entries, else the first', () => {
    const slugs = ['main', 'ops', 'web'];
    expect(landingProject([], 'main', [])).toBeNull();
    expect(landingProject(slugs, 'web', [])).toBe('web');
    expect(landingProject(['main'], null, [])).toBe('main');
    // Gone, or never kept: the counts decide, once every map has read or failed.
    expect(landingProject(slugs, 'gone', [3, undefined, 1])).toBeNull();
    expect(landingProject(slugs, 'gone', [3, 9, 1])).toBe('ops');
    expect(landingProject(slugs, null, [3, null, 7])).toBe('web');
    expect(landingProject(slugs, null, [2, 2, 1])).toBe('main');
    expect(landingProject(slugs, null, [0, 0, 0])).toBe('main');
    expect(landingProject(slugs, null, [null, null, null])).toBe('main');
  });
});

describe('the form of an entry', () => {
  it('reads a menu as one line or one label per line, shortcuts as "keys — does", calls as "METHOD /path"', () => {
    expect(readMenu('Accounting › Invoices')).toEqual(['Accounting', 'Invoices']);
    expect(readMenu('Accounting > Invoices')).toEqual(['Accounting', 'Invoices']);
    expect(readMenu('Accounting\nInvoices\n')).toEqual(['Accounting', 'Invoices']);
    expect(readShortcuts('Ctrl+K — searches\nEsc - closes\n')).toEqual({
      shortcuts: [
        { keys: 'Ctrl+K', does: 'searches' },
        { keys: 'Esc', does: 'closes' },
      ],
      problems: [],
    });
    expect(readShortcuts('Ctrl+S').problems).toHaveLength(1);
    expect(readApi('get /api/invoices\nPOST /api/invoices')).toEqual({
      api: [
        { method: 'GET', path: '/api/invoices' },
        { method: 'POST', path: '/api/invoices' },
      ],
      problems: [],
    });
    expect(readApi('FETCH /api/invoices').problems[0]).toMatch(/^API call 1: /);
    expect(fieldText('menu', ['Accounting', 'Invoices'])).toBe('Accounting › Invoices');
    expect(fieldText('api', [{ method: 'GET', path: '/a' }])).toBe('GET /a');
    expect(fieldText('notes', null)).toBe('none');
  });
});

describe('the feature map', () => {
  it('shows the entries by area with what needs staff, how to reach them and the screenshot in place; last seen in the detail', async () => {
    const { board } = mapBoard();
    const { user } = await renderApp(board, '/feature-map/main');
    const row = await screen.findByTestId('map.entry.invoice-list');
    expect(screen.getByTestId('map.project')).toHaveTextContent('Main');
    expect(screen.getByTestId('map.version')).toHaveTextContent('Version 7');
    expect(screen.getByTestId('map.count.seen')).toHaveTextContent('2');
    expect(screen.getByTestId('map.count.stale')).toHaveTextContent('1');
    expect(screen.getByTestId('map.count.proposals')).toHaveTextContent('1');
    expect(row).toHaveTextContent('Invoices');
    expect(row).toHaveTextContent('/accounting/invoices');
    // A row says only what needs staff: a seen entry has no status of its own.
    expect(within(row).queryByTestId('map.entry.invoice-list.status')).toBeNull();
    // A stale entry says why.
    const stale = screen.getByTestId('map.entry.invoice-new');
    expect(within(stale).getByTestId('map.entry.invoice-new.status')).toHaveTextContent('Stale');
    expect(within(stale).getByTestId('map.entry.invoice-new.reason')).toHaveTextContent('The New invoice button is gone from the list.');
    expect(within(stale).getByTestId('map.entry.invoice-new.proposals')).toHaveTextContent('1 proposal');
    // By area; those of none last, as Other.
    expect(within(screen.getByTestId('map.area.Accounting')).getAllByTestId(/^map\.entry\.[a-z-]+$/)).toHaveLength(2);
    expect(within(screen.getByTestId('map.area.Other')).getByTestId('map.entry.sign-in')).toBeInTheDocument();

    // The screenshot is fetched with the session, shown in place, and opens full size.
    const shot = within(row).getByTestId('map.entry.invoice-list.shot');
    await waitFor(() => expect(within(shot).getByRole('img')).toHaveAttribute('src', 'blob:shot-1'));
    expect(board.requests.filter((r) => r.path.endsWith('/screenshot')).map((r) => r.path)).toEqual([
      `${map}/entries/invoice-list/screenshot`,
    ]);
    expect(board.sent(`GET ${map}/entries/invoice-list/screenshot`)[0]!.credentials).toBe('same-origin');
    await user.click(shot);
    const viewer = await screen.findByTestId('map.viewer');
    expect(within(viewer).getByRole('img')).toHaveAttribute('src', 'blob:shot-1');
    await user.click(within(viewer).getByText('Close'));
    await waitFor(() => expect(screen.queryByTestId('map.viewer')).toBeNull());
    // The detail says when a run last reached it, and which.
    await user.click(within(row).getByTestId('map.entry.invoice-list.open'));
    const seen = screen.getByTestId('map.detail.invoice-list.seen');
    expect(seen).toHaveTextContent('2 days ago by EX-12');
    expect(within(seen).getByRole('link', { name: 'EX-12' })).toHaveAttribute('href', '#/items/EX-12');
    await user.click(screen.getByTestId('map.entry.sign-in.open'));
    expect(screen.getByTestId('map.detail.sign-in.seen')).toHaveTextContent('1 day ago by a survey');
    // Leaving the page gives the picture back.
    cleanup();
    expect(URL.revokeObjectURL).toHaveBeenCalledWith('blob:shot-1');
  });

  it('filters the stale ones and those with proposals, and searches titles, slugs and areas', async () => {
    const { board } = mapBoard();
    const { user } = await renderApp(board, '/feature-map/main');
    await screen.findByTestId('map.entry.invoice-list');
    await user.click(screen.getByTestId('map.filter.stale'));
    expect(screen.queryByTestId('map.entry.invoice-list')).toBeNull();
    expect(screen.getByTestId('map.entry.invoice-new')).toBeInTheDocument();
    await user.click(screen.getByTestId('map.filter.proposals'));
    expect(screen.getAllByTestId(/^map\.entry\.[a-z-]+$/).map((e) => e.dataset.testid)).toEqual(['map.entry.invoice-new']);
    await user.click(screen.getByTestId('map.filter.all'));
    await user.type(screen.getByTestId('map.search'), 'sign');
    expect(screen.getAllByTestId(/^map\.entry\.[a-z-]+$/).map((e) => e.dataset.testid)).toEqual(['map.entry.sign-in']);
  });

  it('opens an entry in place with the fields that hold something; an edit sends only those that changed, which become staff’s', async () => {
    const { board, entry, put } = mapBoard();
    board.on(`PUT ${map}/entries/invoice-list`, (r: Recorded) => {
      const edit = r.body as Json;
      return put('invoice-list', { ...entry('invoice-list'), ...edit, staff_fields: Object.keys(edit), edited_by: 'Kim' });
    });
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.entry.invoice-list.open'));
    const detail = screen.getByTestId('map.detail.invoice-list');
    expect(within(detail).getByTestId('map.detail.invoice-list.field.menu')).toHaveTextContent('Accounting › Invoices');
    expect(within(detail).getByTestId('map.detail.invoice-list.field.fields')).toHaveTextContent('NumberCustomerTotal');
    expect(within(detail).getByTestId('map.detail.invoice-list.field.shortcuts')).toHaveTextContent('Ctrl+K searches');
    expect(within(detail).getByTestId('map.detail.invoice-list.field.api')).toHaveTextContent('GET /api/invoices');
    expect(within(detail).getByTestId('map.detail.invoice-list.field.summary')).toHaveTextContent('Every invoice of the active company');
    // An empty field is not listed.
    expect(within(detail).queryByTestId('map.detail.invoice-list.field.notes')).toBeNull();
    expect(within(detail).queryByTestId('map.detail.invoice-list.staff')).toBeNull();

    await user.click(within(detail).getByTestId('map.detail.invoice-list.edit'));
    expect(screen.getByTestId('entry.menu')).toHaveValue('Accounting › Invoices');
    expect(screen.getByTestId('entry.shortcuts')).toHaveValue('Ctrl+K — searches');
    // A line the form cannot read is said, and nothing is sent.
    await user.type(screen.getByTestId('entry.api'), '{Enter}FETCH');
    await user.click(screen.getByTestId('entry.save'));
    expect(screen.getByTestId('entry.problems')).toHaveTextContent('API call 2: write "METHOD /path"');
    expect(board.sent(`PUT ${map}/entries/invoice-list`)).toHaveLength(0);
    await user.type(screen.getByTestId('entry.api'), '{Backspace>6/}');
    const title = screen.getByTestId('entry.title');
    await user.clear(title);
    await user.type(title, 'Invoice list');
    await user.type(screen.getByTestId('entry.fields'), '{Enter}Due date');
    await user.click(screen.getByTestId('entry.save'));
    await waitFor(() => expect(board.sent(`PUT ${map}/entries/invoice-list`)).toHaveLength(1));
    expect(board.sent(`PUT ${map}/entries/invoice-list`)[0]!.body).toEqual({
      title: 'Invoice list',
      fields: ['Number', 'Customer', 'Total', 'Due date'],
    });
    const staff = await screen.findByTestId('map.detail.invoice-list.staff');
    expect(staff).toHaveTextContent('staff’s: title, fields');
    expect(screen.getByTestId('map.entry.invoice-list')).toHaveTextContent('Invoice list');
  });

  it('adds an entry with its slug and the fields it was given', async () => {
    const { board, put } = mapBoard();
    board.on(`PUT ${map}/entries/payment-list`, (r: Recorded) =>
      put('payment-list', mapEntryJson({ slug: 'payment-list', area: null, ...(r.body as Json), screenshot: null, seen: null })),
    );
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.add'));
    await user.type(screen.getByTestId('entry.slug'), 'Payment-List');
    await user.type(screen.getByTestId('entry.title'), 'Payments');
    await user.type(screen.getByTestId('entry.url'), '/accounting/payments');
    await user.type(screen.getByTestId('entry.menu'), 'Accounting > Payments');
    await user.type(screen.getByTestId('entry.api'), 'get /api/payments');
    await user.click(screen.getByTestId('entry.save'));
    await waitFor(() => expect(board.sent(`PUT ${map}/entries/payment-list`)).toHaveLength(1));
    expect(board.sent(`PUT ${map}/entries/payment-list`)[0]!.body).toEqual({
      title: 'Payments',
      url: '/accounting/payments',
      menu: ['Accounting', 'Payments'],
      api: [{ method: 'GET', path: '/api/payments' }],
    });
    await user.click(await screen.findByTestId('map.entry.payment-list.open'));
    expect(screen.getByTestId('map.detail.payment-list.seen')).toHaveTextContent('No run has reached it yet');
    expect(screen.queryByTestId('map.new')).toBeNull();
  });

  it('accepts or dismisses what a run saw beside what staff wrote', async () => {
    const { board, entry, put } = mapBoard();
    put('invoice-new', {
      ...entry('invoice-new'),
      staff_fields: ['title', 'summary'],
      proposals: [mapProposalJson(), mapProposalJson({ field: 'summary', value: 'The form of an invoice.', item: 'EX-14', survey: null })],
    });
    const without = (field: string) => {
      const e = entry('invoice-new');
      return {
        ...e,
        staff_fields: (e['staff_fields'] as string[]).filter((f) => f !== field),
        proposals: (e['proposals'] as Json[]).filter((p) => p['field'] !== field),
      };
    };
    board
      .on(`POST ${map}/entries/invoice-new/proposals/title/accept`, () =>
        put('invoice-new', { ...without('title'), title: 'Create invoice' }),
      )
      .on(`POST ${map}/entries/invoice-new/proposals/summary/dismiss`, () => {
        const e = without('summary');
        return put('invoice-new', { ...e, staff_fields: [...(e['staff_fields'] as string[]), 'summary'] });
      });
    const { user } = await renderApp(board, '/feature-map/main');
    expect(await screen.findByTestId('map.entry.invoice-new.proposals')).toHaveTextContent('2 proposals');
    await user.click(screen.getByTestId('map.entry.invoice-new.open'));
    const title = screen.getByTestId('map.proposal.invoice-new.title');
    expect(title).toHaveTextContent('New invoice');
    expect(within(title).getByTestId('map.proposal.invoice-new.title.value')).toHaveTextContent('Create invoice');
    expect(title).toHaveTextContent('Seen by a survey');
    const summary = screen.getByTestId('map.proposal.invoice-new.summary');
    expect(summary).toHaveTextContent('Seen by EX-14’s verify');
    expect(screen.getByTestId('map.detail.invoice-new.staff')).toHaveTextContent('staff’s: title, what it shows');

    await user.click(within(title).getByTestId('map.proposal.invoice-new.title.accept'));
    await waitFor(() => expect(screen.queryByTestId('map.proposal.invoice-new.title')).toBeNull());
    expect(board.sent(`POST ${map}/entries/invoice-new/proposals/title/accept`)).toHaveLength(1);
    expect(screen.getByTestId('map.entry.invoice-new')).toHaveTextContent('Create invoice');
    expect(screen.getByTestId('map.detail.invoice-new.staff')).toHaveTextContent('staff’s: what it shows');

    await user.click(screen.getByTestId('map.proposal.invoice-new.summary.dismiss'));
    await waitFor(() => expect(screen.queryByTestId('map.detail.invoice-new.proposals')).toBeNull());
    expect(board.sent(`POST ${map}/entries/invoice-new/proposals/summary/dismiss`)).toHaveLength(1);
    expect(screen.getByTestId('map.detail.invoice-new.staff')).toHaveTextContent('staff’s: what it shows');
    expect(screen.queryByTestId('map.entry.invoice-new.proposals')).toBeNull();
  });

  it('marks an entry stale with a reason, shows its history, and deletes it after asking', async () => {
    const { board, entry, put, drop } = mapBoard();
    board
      .on(`POST ${map}/entries/invoice-list/mark`, (r: Recorded) => {
        const body = r.body as Json;
        return put('invoice-list', { ...entry('invoice-list'), status: body['status'], status_reason: body['reason'] ?? null });
      })
      .on(`GET ${map}/changes`, [
        mapChangeJson({ id: 'ch-3', entry: 'invoice-list', kind: 'edited', fields: { title: 'Invoice list' }, by: 'Kim', survey: null }),
        mapChangeJson({ id: 'ch-2', entry: 'invoice-list', kind: 'seen', fields: {}, item: 'EX-12', survey: null }),
      ])
      .on(`DELETE ${map}/entries/invoice-list`, () => {
        drop('invoice-list');
        return new Reply(204);
      });
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.entry.invoice-list.open'));
    await user.click(screen.getByTestId('map.detail.invoice-list.mark-stale'));
    await user.type(await screen.findByTestId('reason.field'), 'The list moved under Sales.');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() =>
      expect(board.sent(`POST ${map}/entries/invoice-list/mark`)[0]?.body).toEqual({ status: 'stale', reason: 'The list moved under Sales.' }),
    );
    expect(await screen.findByTestId('map.entry.invoice-list.reason')).toHaveTextContent('The list moved under Sales.');
    await user.click(screen.getByTestId('map.detail.invoice-list.mark-seen'));
    await waitFor(() => expect(board.sent(`POST ${map}/entries/invoice-list/mark`)[1]?.body).toEqual({ status: 'seen' }));

    await user.click(screen.getByTestId('map.detail.invoice-list.history'));
    const history = await screen.findByTestId('map.history.invoice-list');
    await waitFor(() => expect(within(history).getByTestId('map.change.ch-3')).toHaveTextContent('Edited · Kim'));
    expect(within(history).getByTestId('map.change.ch-3')).toHaveTextContent('Title: Invoice list');
    expect(within(history).getByTestId('map.change.ch-2')).toHaveTextContent('EX-12’s verify');
    expect(Object.fromEntries(board.sent(`GET ${map}/changes`)[0]!.query)).toEqual({ entry: 'invoice-list' });

    await user.click(screen.getByTestId('map.detail.invoice-list.delete'));
    await user.click(await screen.findByTestId('map.delete.confirm'));
    await waitFor(() => expect(screen.queryByTestId('map.entry.invoice-list')).toBeNull());
    expect(board.sent(`DELETE ${map}/entries/invoice-list`)).toHaveLength(1);
  });

  it('shows the last survey, its report and the earlier ones on demand; Survey now queues one and shows it', async () => {
    const { board } = mapBoard();
    const queued = surveyRunJson({
      id: 'sv-2',
      status: 'queued',
      trigger: 'manual',
      started_by: 'Kim',
      summary: null,
      seen: 0,
      added: 0,
      stale: 0,
      proposed: 0,
      cost_usd_micros: 0,
      created_at: new Date().toISOString(),
      started_at: null,
      finished_at: null,
    });
    let started = false;
    board
      .on(`GET ${map}/surveys`, () => (started ? [queued, surveyRunJson(), earlier] : [surveyRunJson(), earlier]))
      .on(`POST ${map}/surveys`, () => {
        started = true;
        return new Reply(202, queued);
      })
      .on('GET /feature-surveys/sv-1', surveyRunJson({ report: '## Screens\n\n- Invoices, new since the last survey' }));
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.tab.survey'));
    const last = await screen.findByTestId('survey.last');
    expect(last).toHaveTextContent('Done');
    expect(last).toHaveTextContent('Reached 3 screens; 1 is new.');
    expect(last).toHaveTextContent('$0.42');
    expect(last).toHaveTextContent('3 seen, 1 added, 1 stale, 1 proposed');
    expect(last).toHaveTextContent('took 12 min 0 s');
    expect(screen.queryByTestId('survey.run.sv-0')).toBeNull();
    await user.click(screen.getByTestId('survey.runs.toggle'));
    expect(await screen.findByTestId('survey.run.sv-0.cause')).toHaveTextContent('The app did not answer at its base address.');
    await user.click(within(last).getByTestId('survey.last.report-toggle'));
    expect(await screen.findByTestId('survey.last.report')).toHaveTextContent('Invoices, new since the last survey');

    await user.click(screen.getByTestId('survey.now'));
    await waitFor(() => expect(board.sent(`POST ${map}/surveys`)).toHaveLength(1));
    expect(board.sent(`POST ${map}/surveys`)[0]!.body).toEqual({});
    await waitFor(() => expect(screen.getByTestId('survey.last')).toHaveTextContent('Waiting'));
    expect(screen.getByTestId('survey.last')).toHaveTextContent('By hand (Kim)');
    expect(screen.getByTestId('survey.last')).toHaveTextContent('Waiting for a runner');
    expect(screen.getByTestId('survey.run.sv-1')).toHaveTextContent('Reached 3 screens');
  });

  it('cannot survey without a browser, and says why a survey is refused', async () => {
    const { board } = mapBoard({ survey: surveyJson({ browser: false }) });
    await renderApp(board, '/feature-map/main');
    expect(await screen.findByTestId('survey.now')).toBeDisabled();
    expect(screen.getByTestId('survey.now')).toHaveAttribute('title', 'No connection is granted to verify: a survey needs the browser');
    expect(screen.getByTestId('survey.no-browser')).toHaveTextContent('No connection is granted to verify: a survey needs the browser');
    cleanup();

    const busy = mapBoard().board.on(
      `POST ${map}/surveys`,
      new Reply(409, { error: 'conflict', message: 'the last survey of main is still running', details: [] }),
    );
    const { user } = await renderApp(busy, '/feature-map/main');
    expect(await screen.findByTestId('survey.now')).toBeEnabled();
    expect(screen.queryByTestId('survey.no-browser')).toBeNull();
    await user.click(screen.getByTestId('survey.now'));
    expect(await screen.findByTestId('survey.refused')).toHaveTextContent('the last survey of main is still running');
  });

  it('saves the survey settings whole: the fields the form does not show go back as they came', async () => {
    const { board } = mapBoard();
    board.on(`PUT ${map}/survey`, (r: Recorded) => surveyJson({ settings: r.body, schedule_text: '', next_at: null }));
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.tab.survey'));
    expect(screen.getByTestId('survey.when')).toHaveTextContent('At 06:00, only on Monday.');
    expect(screen.getByTestId('survey.next')).toHaveTextContent(/^Next in \d+ days$/);
    // The form opens on demand.
    expect(screen.queryByTestId('survey.settings')).toBeNull();
    await user.click(screen.getByTestId('survey.settings-toggle'));
    expect(screen.getByTestId('survey.schedule')).toHaveValue('0 6 * * 1');
    expect(screen.getByTestId('survey.budget')).toHaveValue('5');
    expect(screen.getByTestId('survey.save')).toBeDisabled();
    await user.clear(screen.getByTestId('survey.schedule'));
    await user.clear(screen.getByTestId('survey.budget'));
    await user.type(screen.getByTestId('survey.budget'), '2.50');
    await user.click(screen.getByTestId('survey.save'));
    await waitFor(() => expect(board.sent(`PUT ${map}/survey`)).toHaveLength(1));
    expect(board.sent(`PUT ${map}/survey`)[0]!.body).toEqual(surveySettingsJson({ schedule: null, max_usd_micros: 2_500_000 }));
    await waitFor(() => expect(screen.getByTestId('survey.when')).toHaveTextContent('By hand only'));
    expect(screen.queryByTestId('survey.next')).toBeNull();
  });

  it('opens the map with the most entries, another from its chip, then the one last viewed; an empty map says what fills it', async () => {
    const { board } = mapBoard();
    board
      .on('GET /orgs/AC/projects', [projectJson(), projectJson('ops', 'Operations')])
      .on(
        'GET /orgs/AC/projects/ops/feature-map',
        featureMapJson({
          project: 'ops',
          project_name: 'Operations',
          version: 0,
          entries: [],
          counts: { seen: 0, stale: 0, proposals: 0 },
          survey: surveyJson({ last: null }),
        }),
      )
      .on('GET /orgs/AC/projects/ops/feature-map/surveys', []);
    const { user } = await renderApp(board, '/feature-map');
    expect(await screen.findByTestId('map.project')).toHaveTextContent('Main');
    expect(window.location.hash).toBe('#/feature-map/main');
    expect(screen.getByTestId('map.project.main')).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByTestId('map.project.ops'));
    expect(await screen.findByTestId('map.empty')).toHaveTextContent('Verify runs and surveys fill it');
    expect(window.location.hash).toBe('#/feature-map/ops');
    expect(screen.getByTestId('map.version')).toHaveTextContent('Version 0');
    expect(screen.getByTestId('survey.last')).toHaveTextContent('No survey yet.');
    expect(localStorage.getItem('thrum.feature-map.AC')).toBe('ops');
    // The staff menu's link has no project: it opens the one last viewed on this device.
    const counted = board.sent(`GET ${map}`).length;
    window.location.hash = '#/feature-map';
    await waitFor(() => expect(window.location.hash).toBe('#/feature-map/ops'));
    expect(await screen.findByTestId('map.empty')).toBeInTheDocument();
    expect(board.sent(`GET ${map}`)).toHaveLength(counted);
  });

  it('opens the map with the most entries over the first when nothing is remembered or the storage fails', async () => {
    const { board } = mapBoard({ entries: [mapEntryJson()] });
    const ops = featureMapJson({ project: 'ops', project_name: 'Operations' });
    board
      .on('GET /orgs/AC/projects', [projectJson(), projectJson('ops', 'Operations'), projectJson('web', 'Web')])
      .on('GET /orgs/AC/projects/ops/feature-map', ops)
      .on('GET /orgs/AC/projects/ops/feature-map/surveys', [])
      .on('GET /orgs/AC/projects/web/feature-map', new Reply(500, { error: 'internal', message: 'down', details: [] }));
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('site data is blocked');
    });
    await renderApp(board, '/feature-map');
    expect(await screen.findByTestId('map.project')).toHaveTextContent('Operations');
    expect(window.location.hash).toBe('#/feature-map/ops');
    // Each map was read to count its entries; the one that failed counts as none.
    expect(board.sent(`GET ${map}`)).toHaveLength(1);
    expect(board.sent('GET /orgs/AC/projects/web/feature-map')).toHaveLength(1);
  });

  it('is linked from each project in the settings', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/projects', [projectJson()]);
    await renderApp(board, '/settings/projects');
    expect(await screen.findByTestId('project.featureMap.main')).toHaveAttribute('href', '#/feature-map/main');
  });

  it('is staff only: a reporter has no entry for it and is sent back to the items', async () => {
    const { board } = mapBoard();
    board.on('GET /orgs/AC/items', []);
    await renderApp(board, '/feature-map/main', 'reporter');
    expect(await screen.findByText('My issues')).toBeInTheDocument();
    expect(screen.queryByTestId('nav.feature map')).toBeNull();
    expect(board.sent(`GET ${map}`)).toHaveLength(0);
    expect(board.sent(`GET ${map}/surveys`)).toHaveLength(0);
    cleanup();

    const staff = new FakeBoard().on('GET /orgs/AC/projects', [projectJson()]).on('GET /orgs/AC/items', []);
    await renderApp(staff, '/');
    expect(await screen.findByTestId('nav.feature map')).toHaveAttribute('href', '#/feature-map');
  });
});

describe('screens inside screens, actions and flows', () => {
  /** A board whose map has a form inside the list, a flow through them and a backlog. */
  function flowBoard() {
    const state = flowMapJson();
    const flows = () => state['flows'] as Json[];
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on(`GET ${map}`, () => state)
      .on(`GET ${map}/surveys`, [surveyRunJson({ not_opened: 2 })])
      .on(`GET ${map}/entries/invoice-list/screenshot`, 'png bytes');
    const putFlow = (next: Json) => {
      const at = flows().findIndex((f) => f['slug'] === next['slug']);
      if (at >= 0) flows()[at] = next;
      else flows().push(next);
      return next;
    };
    return { board, state, flows, putFlow };
  }

  it('lists a screen under the one it lives in, with its kind and the step from there', async () => {
    const { board } = flowBoard();
    await renderApp(board, '/feature-map/main');
    const form = await screen.findByTestId('map.entry.invoice-new');
    expect(form).toHaveAttribute('data-depth', '1');
    expect(screen.getByTestId('map.entry.invoice-list')).toHaveAttribute('data-depth', '0');
    expect(within(form).getByTestId('map.entry.invoice-new.kind')).toHaveTextContent('Form');
    expect(form).toHaveTextContent('click New invoice · /accounting/invoices/new');
    expect(within(form).getByTestId('map.entry.invoice-new.stale-actions')).toHaveTextContent('1 stale action');
    // The tree, flattened: the list, then what lives in it.
    const rows = within(screen.getByTestId('map.area.Accounting')).getAllByTestId(/^map\.entry\.[a-z-]+$/);
    expect(rows.map((r) => r.getAttribute('data-testid'))).toEqual(['map.entry.invoice-list', 'map.entry.invoice-new']);
    expect(entryTree(decodeFeatureMap(flowMapJson()).entries).map((r) => [r.entry.slug, r.depth])).toEqual([
      ['invoice-list', 0],
      ['invoice-new', 1],
      ['sign-in', 0],
    ]);
    expect(screen.getByTestId('map.count.flows')).toHaveTextContent('1');
    expect(screen.getByTestId('map.count.backlog')).toHaveTextContent('2');
  });

  it('shows where each action leads, which change data, what to know first and which are stale', async () => {
    const { board } = flowBoard();
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.entry.invoice-new.open'));
    const actions = screen.getByTestId('map.actions.invoice-new');
    const save = within(actions).getByTestId('map.actions.invoice-new.Save');
    expect(save).toHaveTextContent('Save');
    expect(save).toHaveTextContent('changes data');
    expect(save).toHaveTextContent('leads to Invoices: saved as a draft');
    expect(save).toHaveAttribute('title', 'Seen 2 days ago by EX-12’s verify');
    const post = within(actions).getByTestId('map.actions.invoice-new.Save and post');
    expect(post).toHaveTextContent('Customer is disabled until a Branch is chosen');
    expect(post).toHaveTextContent('Stale');
    expect(post).toHaveTextContent('The form has no Save and post any more.');
    expect(post).toHaveTextContent('not followed yet');
    expect(screen.getByTestId('map.detail.invoice-new.field.parent')).toHaveTextContent('Invoices');
    expect(screen.getByTestId('map.detail.invoice-new.field.step')).toHaveTextContent('click New invoice');
  });

  it('edits the kind, the screen it lives in and the actions, each action on one line', async () => {
    const { board } = flowBoard();
    board.on(`PUT ${map}/entries/invoice-new`, (r: Recorded) => mapEntryJson({ slug: 'invoice-new', ...(r.body as Json), actions: [] }));
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.entry.invoice-new.open'));
    await user.click(screen.getByTestId('map.detail.invoice-new.edit'));
    expect(screen.getByTestId('entry.kind')).toHaveValue('form');
    expect(screen.getByTestId('entry.parent')).toHaveValue('invoice-list');
    expect(screen.getByTestId('entry.step')).toHaveValue('click New invoice');
    expect(screen.getByTestId('entry.actions')).toHaveValue(
      'Save ! → invoice-list: saved as a draft\nSave and post ! | Customer is disabled until a Branch is chosen',
    );
    await user.selectOptions(screen.getByTestId('entry.kind'), 'dialog');
    // `[[` types one `[`: a bracket opens a key's name to the typing helper.
    await user.type(screen.getByTestId('entry.actions'), '{Enter}Cancel [[link] -> invoice-list');
    await user.click(screen.getByTestId('entry.save'));
    await waitFor(() => expect(board.sent(`PUT ${map}/entries/invoice-new`)).toHaveLength(1));
    expect(board.sent(`PUT ${map}/entries/invoice-new`)[0]!.body).toEqual({
      kind: 'dialog',
      actions: [
        { label: 'Save', kind: 'button', to: 'invoice-list', state: 'saved as a draft', changes_data: true, condition: null },
        {
          label: 'Save and post',
          kind: 'button',
          to: null,
          state: null,
          changes_data: true,
          condition: 'Customer is disabled until a Branch is chosen',
        },
        { label: 'Cancel', kind: 'link', to: 'invoice-list', state: null, changes_data: false, condition: null },
      ],
    });
  });

  it('draws an area as boxes and arrows, opens an entry from its box, and shows a flow on it', async () => {
    const { board } = flowBoard();
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.view.diagram'));
    const diagram = screen.getByTestId('map.diagram.Accounting');
    const list = within(diagram).getByTestId('map.diagram.Accounting.node.invoice-list');
    const form = within(diagram).getByTestId('map.diagram.Accounting.node.invoice-new');
    expect(list).toHaveAccessibleName('Invoices, page. Opens the entry.');
    expect(form).toHaveAccessibleName('New invoice, form, stale. Opens the entry.');
    // The action that opens the form, and the one that saves and leads back: marked, not only coloured.
    const there = within(diagram).getByTestId('map.diagram.Accounting.edge.invoice-list.invoice-new');
    expect(there).toHaveTextContent('New invoice');
    const back = within(diagram).getByTestId('map.diagram.Accounting.edge.invoice-new.invoice-list');
    expect(back).toHaveTextContent('Save !');
    expect(back).toHaveClass('changes');
    // What the marks mean is said once, under every diagram.
    expect(screen.getAllByTestId('map.legend')).toHaveLength(1);
    expect(screen.getByTestId('map.legend')).toHaveTextContent('Red, ending in !: changes data');
    // A box opens its entry below the diagram; the keyboard does too.
    await user.click(form);
    expect(screen.getByTestId('map.detail.invoice-new')).toBeInTheDocument();
    list.focus();
    await user.keyboard('{Enter}');
    expect(screen.getByTestId('map.detail.invoice-list')).toBeInTheDocument();
    expect(screen.queryByTestId('map.detail.invoice-new')).toBeNull();

    // A flow shown on it: its screens numbered by step, its arrows thick, the rest stepping back.
    // Showing it from the Flows tab comes back to the screens.
    await user.click(screen.getByTestId('map.view.tree'));
    await user.click(screen.getByTestId('map.tab.flows'));
    await user.click(screen.getByTestId('flow.create-an-invoice.open'));
    await user.click(screen.getByTestId('flow.create-an-invoice.show'));
    expect(screen.getByTestId('map.tab.screens')).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('map.flow-shown')).toHaveTextContent('Showing Create an invoice');
    const shown = screen.getByTestId('map.diagram.Accounting');
    expect(within(shown).getByTestId('map.diagram.Accounting.node.invoice-list')).toHaveAccessibleName(
      'Invoices, page, step 1. Opens the entry.',
    );
    expect(within(shown).getByTestId('map.diagram.Accounting.node.invoice-new')).toHaveAccessibleName(
      'New invoice, form, stale, step 2 and 3. Opens the entry.',
    );
    expect(within(shown).getByTestId('map.diagram.Accounting.edge.invoice-list.invoice-new')).toHaveClass('on-flow');
    expect(within(shown).getByTestId('map.diagram.Accounting.edge.invoice-new.invoice-list')).toHaveClass('off-flow');
    expect(within(screen.getByTestId('map.diagram.Other')).getByTestId('map.diagram.Other.node.sign-in')).toHaveClass('off-flow');
    await user.click(screen.getByTestId('map.flow-clear'));
    expect(screen.queryByTestId('map.flow-shown')).toBeNull();
    expect(screen.getByTestId('map.entry.invoice-list')).toBeInTheDocument();
  });

  it('shows a flow as its steps, the stale one said, with the item it was last walked for', async () => {
    const { board } = flowBoard();
    board.on(`GET ${map}/changes`, [mapChangeJson({ id: 'ch-9', entry: null, flow: 'create-an-invoice', kind: 'created', item: 'EX-12', survey: null, fields: { title: 'Create an invoice' } })]);
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.tab.flows'));
    const row = await screen.findByTestId('flow.create-an-invoice');
    expect(row).toHaveTextContent('Create an invoice');
    expect(within(row).getByTestId('flow.create-an-invoice.steps')).toHaveTextContent('3 steps');
    expect(within(row).getByTestId('flow.create-an-invoice.stale')).toHaveTextContent('1 stale');
    await user.click(screen.getByTestId('flow.create-an-invoice.open'));
    const walked = within(row).getByTestId('flow.create-an-invoice.walked');
    expect(walked).toHaveTextContent('Walked 2 days ago for EX-12');
    expect(within(walked).getByRole('link', { name: 'EX-12' })).toHaveAttribute('href', '#/items/EX-12');
    expect(screen.getByTestId('flow.create-an-invoice.step.1')).toHaveTextContent('1Invoices›New invoice→ leads to New invoice');
    expect(screen.getByTestId('flow.create-an-invoice.step.2')).toHaveTextContent('2New invoiceChoose a Branch');
    const last = screen.getByTestId('flow.create-an-invoice.step.3');
    expect(last).toHaveTextContent('Save and post');
    expect(last).toHaveTextContent('changes data');
    expect(last).toHaveTextContent('"Save and post" is stale: The form has no Save and post any more.');
    await user.click(screen.getByTestId('flow.create-an-invoice.history'));
    expect(await screen.findByTestId('map.change.ch-9')).toHaveTextContent('Added · EX-12’s verify');
    expect(board.sent(`GET ${map}/changes`).map((r) => Object.fromEntries(r.query))).toEqual([{ flow: 'create-an-invoice' }]);
  });

  it('adds a flow from its steps as text, edits only what changed, and deletes it after asking', async () => {
    const { board, state, flows, putFlow } = flowBoard();
    board
      .on(`PUT ${map}/flows/refund-a-ticket`, (r: Recorded) =>
        putFlow(mapFlowJson({ slug: 'refund-a-ticket', ...(r.body as Json), steps: [], status: 'seen', walked: null, staff_fields: Object.keys(r.body as Json) })),
      )
      .on(`PUT ${map}/flows/create-an-invoice`, (r: Recorded) =>
        putFlow({ ...flows()[0]!, ...(r.body as Json), steps: flows()[0]!['steps'], staff_fields: Object.keys(r.body as Json) }),
      )
      .on(`DELETE ${map}/flows/create-an-invoice`, () => {
        state['flows'] = flows().filter((f) => f['slug'] !== 'create-an-invoice');
        return new Reply(204);
      });
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.tab.flows'));
    await user.click(screen.getByTestId('flow.add'));
    await user.type(screen.getByTestId('flow.slug'), 'refund-a-ticket');
    await user.type(screen.getByTestId('flow.steps'), 'no colon here');
    await user.click(screen.getByTestId('flow.save'));
    expect(screen.getByTestId('flow.problems')).toHaveTextContent('A title is required.');
    expect(screen.getByTestId('flow.problems')).toHaveTextContent('Step 1: write "screen-slug: Action label"');
    expect(board.sent(`PUT ${map}/flows/refund-a-ticket`)).toHaveLength(0);
    await user.type(screen.getByTestId('flow.title'), 'Refund a ticket');
    await user.clear(screen.getByTestId('flow.steps'));
    await user.type(screen.getByTestId('flow.steps'), 'invoice-list: New invoice{Enter}invoice-new: | Choose a Branch{Enter}invoice-new: Refund | Only on a posted invoice');
    await user.click(screen.getByTestId('flow.save'));
    await waitFor(() => expect(board.sent(`PUT ${map}/flows/refund-a-ticket`)).toHaveLength(1));
    expect(board.sent(`PUT ${map}/flows/refund-a-ticket`)[0]!.body).toEqual({
      title: 'Refund a ticket',
      steps: [
        { entry: 'invoice-list', action: 'New invoice' },
        { entry: 'invoice-new', note: 'Choose a Branch' },
        { entry: 'invoice-new', action: 'Refund', note: 'Only on a posted invoice' },
      ],
    });
    await user.click(await screen.findByTestId('flow.refund-a-ticket.open'));
    expect(screen.getByTestId('flow.refund-a-ticket.walked')).toHaveTextContent('No run has walked it yet');

    // An edit sends only the title: the steps stay the runs'.
    await user.click(screen.getByTestId('flow.create-an-invoice.open'));
    await user.click(screen.getByTestId('flow.create-an-invoice.edit'));
    expect(screen.getByTestId('flow.steps')).toHaveValue(
      'invoice-list: New invoice\ninvoice-new: | Choose a Branch\ninvoice-new: Save and post',
    );
    const title = screen.getByTestId('flow.title');
    await user.clear(title);
    await user.type(title, 'Create and post an invoice');
    await user.click(screen.getByTestId('flow.save'));
    await waitFor(() => expect(board.sent(`PUT ${map}/flows/create-an-invoice`)).toHaveLength(1));
    expect(board.sent(`PUT ${map}/flows/create-an-invoice`)[0]!.body).toEqual({ title: 'Create and post an invoice' });
    expect(await screen.findByTestId('flow.create-an-invoice.staff')).toHaveTextContent('staff’s: title');

    await user.click(screen.getByTestId('flow.create-an-invoice.delete'));
    await user.click(screen.getByTestId('flow.delete.confirm'));
    await waitFor(() => expect(board.sent(`DELETE ${map}/flows/create-an-invoice`)).toHaveLength(1));
    await waitFor(() => expect(screen.queryByTestId('flow.create-an-invoice')).toBeNull());
  });

  it('accepts or dismisses what a run walked beside what staff wrote of a flow', async () => {
    const { board, flows, putFlow } = flowBoard();
    flows()[0] = mapFlowJson({
      title: 'Create and post',
      staff_fields: ['title'],
      proposals: [mapProposalJson({ field: 'title', value: 'Create an invoice', item: 'EX-12', survey: null })],
    });
    board.on(`POST ${map}/flows/create-an-invoice/proposals/title/accept`, () =>
      putFlow(mapFlowJson({ title: 'Create an invoice', staff_fields: [], proposals: [] })),
    );
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.tab.flows'));
    expect(screen.getByTestId('flow.create-an-invoice.proposals')).toHaveTextContent('1 proposal');
    await user.click(screen.getByTestId('flow.create-an-invoice.open'));
    const proposal = screen.getByTestId('flow.proposal.create-an-invoice.title');
    expect(proposal).toHaveTextContent('Yours: Create and post');
    expect(proposal).toHaveTextContent('Walked by EX-12’s verify');
    expect(within(proposal).getByTestId('flow.proposal.create-an-invoice.title.value')).toHaveTextContent('Create an invoice');
    await user.click(within(proposal).getByTestId('flow.proposal.create-an-invoice.title.accept'));
    await waitFor(() => expect(board.sent(`POST ${map}/flows/create-an-invoice/proposals/title/accept`)).toHaveLength(1));
    await waitFor(() => expect(screen.queryByTestId('flow.proposal.create-an-invoice.title')).toBeNull());
  });

  it('says what the last survey saw and did not open', async () => {
    const { board } = flowBoard();
    const { user } = await renderApp(board, '/feature-map/main');
    await user.click(await screen.findByTestId('map.tab.survey'));
    const backlog = await screen.findByTestId('map.backlog');
    expect(backlog).toHaveTextContent('Not opened yet');
    expect(backlog).toHaveTextContent('The next survey starts here');
    expect(screen.getByTestId('map.backlog.list')).toHaveTextContent('Suppliers · Purchases menu · ran out of turns');
    expect(screen.getByTestId('map.backlog.list')).toHaveTextContent('Allocations · a tab of an invoice');
    expect(screen.getByTestId('survey.last')).toHaveTextContent('2 not opened');
    // A map with no backlog says nothing of it.
    cleanup();
    const { board: plain } = mapBoard();
    await renderApp(plain, '/feature-map/main');
    await screen.findByTestId('map.entry.invoice-list');
    expect(screen.queryByTestId('map.backlog')).toBeNull();
    expect(screen.getByTestId('flow.none')).toHaveTextContent('No flow yet');
  });

  it('reads an action and a step as one line each, and says which line it cannot read', () => {
    expect(readActions('Export\nTicket [tile] -> ticket-form | Pick a Branch first\nSave ! → : saved\n   \n[tile]').actions).toEqual([
      { label: 'Export', kind: 'button', to: null, state: null, changes_data: false, condition: null },
      { label: 'Ticket', kind: 'tile', to: 'ticket-form', state: null, changes_data: false, condition: 'Pick a Branch first' },
      { label: 'Save', kind: 'button', to: null, state: 'saved', changes_data: true, condition: null },
      { label: '[tile]', kind: 'button', to: null, state: null, changes_data: false, condition: null },
    ]);
    expect(readActions('→ nowhere').problems).toEqual(['Action 1: start with the control\'s label, such as "Save as Draft ! → invoice".']);
    expect(readSteps('invoices: Open\ninvoices: | wait\nnothing').steps).toEqual([
      { entry: 'invoices', action: 'Open' },
      { entry: 'invoices', note: 'wait' },
    ]);
    expect(readSteps('invoices:').problems).toHaveLength(1);
    expect(fieldText('actions', [{ label: 'Save', kind: 'button', to: 'invoice', state: null, changes_data: true, condition: null }])).toBe(
      'Save ! → invoice',
    );
    expect(fieldText('steps', [{ entry: 'invoices', action: 'Open' }, { entry: 'invoice', note: 'wait' }])).toBe(
      'invoices: Open; invoice: | wait',
    );
  });
});
