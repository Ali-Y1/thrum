import { describe, expect, it } from 'vitest';
import {
  decodeArtifact,
  decodeInsights,
  decodeItem,
  decodeItemSummary,
  decodeOrgDetail,
  decodePartLine,
  decodeProject,
  decodeStationView,
  FormatError,
  isMerged,
  isProjectSlug,
  partEdges,
  stackLabel,
  stateLabel,
  stationsOf,
  waitingLabel,
  withStationThinking,
  workingJob,
  sessionCommand,
  aiShare,
  insightsEmpty,
  kindCounts,
  lessonsLine,
  trend,
  definitionLabel,
  answerText,
  decodeDecision,
  decodeOrgDecision,
  decisionsBeforeApproving,
  epicStateLabel,
  groupByEpic,
  progressLine,
  barSegments,
  countsLine,
  epicCounts,
  memberFromSummary,
  needsYouOnly,
  waitsOnLabel,
  decodeGitHubView,
  decodeGitHubDisconnected,
  decodeHistorySynced,
  decodeAccountSession,
  decodeAuthEvent,
  decodeAuthResult,
  decodeMe,
  decodeMfaStatus,
  decodePasskeyAdded,
  decodeSignInAnswer,
  decodeTotpConfirmed,
  decodeTotpSetup,
  isMfaNeeded,
} from './models';
import {
  decisionJson,
  insightsJson,
  itemJson,
  orgDecisionJson,
  orgDetailJson,
  partRowJson,
  specV3ArtifactJson,
  standardWorkflowJson,
  summaryJson,
  triageArtifactJson,
  epicJson,
  epicSummaryJson,
  memberJson,
  progressJson,
  githubJson,
  installationJson,
} from '../test/fixtures';

describe('artifacts', () => {
  it('reads the triage example of schemas/examples', () => {
    const a = decodeArtifact(triageArtifactJson());
    expect(a.schema).toBe('artifact/v2');
    expect(a.item).toBe('EX-12');
    expect(a.column).toBe('plan');
    expect(a.station).toEqual({ kind: 'triage', name: 'triage', version: '1' });
    expect(a.modelName).toBe('claude-opus-5-5');
    expect(a.cost).toEqual({ tokensIn: 18400, tokensOut: 1200, usdMicros: 310000 });
    expect(a.verdict).toBe('pass');
    expect(a.next).toBeNull();
  });

  it('reads a v3 spec', () => {
    const a = decodeArtifact(specV3ArtifactJson());
    expect(a.schema).toBe('artifact/v3');
    expect(a.verdict).toBe('pass');
  });

  it('refuses a document without its required fields', () => {
    const j = triageArtifactJson();
    delete j['verdict'];
    expect(() => decodeArtifact(j)).toThrow(FormatError);
  });
});

describe('items', () => {
  it("reads an epic's board choice, null for other items", () => {
    expect(decodeItemSummary(epicSummaryJson('AC-25', { in_columns: false })).inColumns).toBe(false);
    expect(decodeItemSummary(epicSummaryJson('AC-25')).inColumns).toBe(true);
    expect(decodeItemSummary(summaryJson({ key: 'AC-1' })).inColumns).toBeNull();
  });

  it('reads a summary, with defaults for what a board leaves out', () => {
    const j = summaryJson({ key: 'AC-1', waiting: { kind: 'held', station: 'check', verdict: 'fail' } });
    delete j['jobs'];
    delete j['parts'];
    const s = decodeItemSummary(j);
    expect(s.key).toBe('AC-1');
    expect(s.jobs).toEqual([]);
    expect(s.parts).toEqual([]);
    expect(s.space?.name).toBe('Acme Travel');
    // Staff read it: a held station is theirs.
    expect(s.waiting?.on).toBe('staff');
    expect(s.needsYou).toBe(true);
    expect(waitingLabel(s.waiting!, s.needsYou)).toBe('Held by the check: fail');
    // An older board without these fields: nobody is said to need you.
    const old = summaryJson({ key: 'AC-2', waiting: { kind: 'held', station: 'check', verdict: 'fail' } });
    delete old['needs_you'];
    delete (old['waiting'] as Record<string, unknown>)['on'];
    const o = decodeItemSummary(old);
    expect([o.needsYou, o.waiting?.on]).toEqual([false, null]);
  });

  it('says what an item waits for: what is yours, else who it waits for', () => {
    const w = (kind: string, station: string | null = null, verdict: string | null = null) => ({ kind, station, verdict, on: null });
    expect(waitingLabel(w('reporter'), true)).toBe('Waits for your answer');
    expect(waitingLabel(w('reporter'), false)).toBe('Waiting for the reporter');
    expect(waitingLabel(w('approval', 'spec'), true)).toBe('Spec to approve');
    expect(waitingLabel(w('approval', 'spec'), false)).toBe('Spec waiting for staff');
    expect(waitingLabel(w('tester'), true)).toBe('Waits for your test');
    expect(waitingLabel(w('tester'), false)).toBe('Waiting for a tester');
    expect(waitingLabel(w('held', 'review', 'needs_human'), true)).toBe('Held by the review: needs human');
    expect(waitingLabel(w('held', 'review', 'needs_human'), false)).toBe(
      'Held by the review: needs human · waiting for staff',
    );
    expect(waitingLabel(w('blocked'), false)).toBeNull();
    expect(['reporter', 'staff', 'tester', null].map(waitsOnLabel)).toEqual(['the reporter', 'staff', 'a tester', 'someone']);
  });

  it('reads an item with its moves, context and timeline', () => {
    const i = decodeItem(itemJson());
    expect(i.moves.map((m) => [m.to, m.ready, m.reason])).toEqual([
      ['spec', false, false],
      ['close', true, true],
    ]);
    expect(i.context).toEqual({ page: '/reports/statement', app_version: '2.14.0' });
    expect(i.columnStations).toEqual(['triage', 'plan']);
    expect(i.timeline[0].kind).toBe('filed');
    expect(i.timeline[0].actor).toEqual({ kind: 'reporter', name: 'Ana' });
  });

  it('reads duplicates, and an item from before them has none', () => {
    const old = decodeItem(itemJson());
    expect(old.duplicateOf).toBeNull();
    expect(old.duplicates).toEqual([]);
    const i = decodeItem({
      ...itemJson({ key: 'AC-9' }),
      duplicate_of: { key: null, title: null, state: 'build', outcome: null, released_version: null },
      duplicates: [{ key: 'AC-12', title: 'Totals cut off', reporter: 'Ana', space: null, at: '2026-10-28T10:00:00Z' }],
    });
    expect(i.duplicateOf).toEqual({ key: null, title: null, state: 'build', outcome: null, releasedVersion: null });
    expect(i.duplicates).toEqual([
      { key: 'AC-12', title: 'Totals cut off', reporter: 'Ana', space: null, at: new Date('2026-10-28T10:00:00Z') },
    ]);
  });

  it('a move without `ready` is ready', () => {
    const i = decodeItem(itemJson({ moves: [{ to: 'spec' }] }));
    expect(i.moves[0]).toEqual({ to: 'spec', requires: [], ready: true, reason: false });
  });

  it('prefers a running job to a queued one', () => {
    const s = decodeItemSummary(
      summaryJson({
        key: 'AC-1',
        jobs: [
          { station: 'triage', status: 'queued', created_at: '2026-10-17T09:00:00Z' },
          { station: 'plan', status: 'leased', created_at: '2026-10-17T09:00:00Z', by: 'laptop' },
        ],
      }),
    );
    expect(workingJob(s.jobs)?.station).toBe('plan');
  });
});

describe('session command', () => {
  const run = (station: string, verdict: string) => ({
    station,
    artifact_id: `art-${station}`,
    verdict,
    summary: '',
    at: '2026-10-17T09:00:00Z',
    approved: false,
  });
  const queued = (station: string) => ({ station, status: 'queued', created_at: '2026-10-17T09:00:00Z' });

  it("names the column's first station that has not passed", () => {
    expect(sessionCommand(decodeItem(itemJson({ stations: [run('triage', 'pass')] })))).toBe('/thrum:station AC-1 plan');
    expect(sessionCommand(decodeItem(itemJson({ state: 'review', stations: [run('check', 'pass')] })))).toBe(
      '/thrum:station AC-1 review',
    );
  });

  it('builds with /thrum:build', () => {
    expect(sessionCommand(decodeItem(itemJson({ key: 'AC-11.1', state: 'build', jobs: [queued('build')] })))).toBe(
      '/thrum:build AC-11.1',
    );
  });

  it('takes the held station', () => {
    const i = decodeItem(
      itemJson({ state: 'review', waiting: { kind: 'held', station: 'check', verdict: 'fail' }, stations: [run('check', 'fail')] }),
    );
    expect(sessionCommand(i)).toBe('/thrum:station AC-1 check');
  });

  it('offers none while a station runs, the chat waits for the reporter, or everything passed', () => {
    const leased = { ...queued('plan'), status: 'leased', by: 'laptop' };
    expect(sessionCommand(decodeItem(itemJson({ jobs: [leased] })))).toBeNull();
    expect(sessionCommand(decodeItem(itemJson({ waiting: { kind: 'reporter' } })))).toBeNull();
    const passed = itemJson({ state: 'spec', waiting: { kind: 'approval', station: 'spec' }, stations: [run('spec', 'pass')] });
    expect(sessionCommand(decodeItem(passed))).toBeNull();
  });

  it('offers none on an item split into parts past Spec: its parts are built', () => {
    expect(sessionCommand(decodeItem(itemJson({ state: 'build', parts: [partRowJson('AC-1.1', 1, 'acme-api', 'build', 'API')] })))).toBeNull();
  });
});

describe('parts', () => {
  it('reads a part row with its stack place and pull request', () => {
    const p = decodePartLine(
      partRowJson('AC-1.2', 2, 'api', 'build', 'second', {
        waits: [{ key: 'AC-1.1', until: 'stack', reached: false }],
        stack: { index: 2, size: 2 },
        pullRequest: 7,
      }),
    );
    expect(stackLabel(p.repository, p.stack)).toBe('api 2/2');
    expect(p.pullRequest?.url).toBe('https://github.com/acme/api/pull/7');
    expect(partEdges(p)).toEqual([{ key: 'AC-1.1', until: 'stack', reached: false }]);
  });

  it('reads `after` as merged waits from an older board', () => {
    const j = partRowJson('AC-1.2', 2, 'api', 'build', 'second');
    j['after'] = ['AC-1.1'];
    j['waits'] = [];
    expect(partEdges(decodePartLine(j))).toEqual([{ key: 'AC-1.1', until: 'merged', reached: false }]);
  });

  it('a part is merged in Test, Ship, or closed as done', () => {
    expect(isMerged({ state: 'test', outcome: null })).toBe(true);
    expect(isMerged({ state: 'ship', outcome: null })).toBe(true);
    expect(isMerged({ state: 'close', outcome: 'done' })).toBe(true);
    expect(isMerged({ state: 'close', outcome: 'wont_do' })).toBe(false);
    expect(isMerged({ state: 'review', outcome: null })).toBe(false);
  });
});

describe('workflow', () => {
  it('reads the standard workflow: seven columns and its stations once each', () => {
    const o = decodeOrgDetail(orgDetailJson());
    const wf = o.workflow!;
    expect(Object.keys(wf.stations)).toEqual(['plan', 'spec', 'build', 'review', 'test', 'ship', 'close']);
    expect(wf.filedBy).toEqual(['reporter', 'tester', 'staff']);
    const stations = stationsOf(wf).map((s) => s.station);
    expect(stations[0]).toBe('triage');
    expect(new Set(stations).size).toBe(stations.length);
  });

  it('sets a station model and effort in every column, leaving the input alone', () => {
    const wf = standardWorkflowJson();
    const before = JSON.stringify(wf);
    const out = withStationThinking(wf, 'triage', ' opus ', 'high');
    expect(JSON.stringify(wf)).toBe(before);
    const steps = Object.values(out['stations'] as Record<string, { station: string; model?: string; effort?: string }[]>)
      .flat()
      .filter((s) => s.station === 'triage');
    expect(steps.length).toBeGreaterThan(0);
    for (const s of steps) expect([s.model, s.effort]).toEqual(['opus', 'high']);
    const cleared = withStationThinking(out, 'triage', null, null);
    const again = Object.values(cleared['stations'] as Record<string, Record<string, unknown>[]>)
      .flat()
      .filter((s) => s['station'] === 'triage');
    for (const s of again) expect('model' in s || 'effort' in s).toBe(false);
  });
});

describe('names', () => {
  it('labels the columns, old states included', () => {
    expect(stateLabel('plan')).toBe('Plan');
    expect(stateLabel('in_progress')).toBe('In progress');
    expect(stateLabel('something_new')).toBe('Something new');
  });

  it('checks project slugs', () => {
    expect(isProjectSlug('main')).toBe(true);
    expect(isProjectSlug('safar-books-2')).toBe(true);
    expect(isProjectSlug('Main')).toBe(false);
    expect(isProjectSlug('a--b')).toBe(false);
    expect(isProjectSlug('-a')).toBe(false);
    expect(isProjectSlug('a'.repeat(41))).toBe(false);
  });

  it('reads a project with its fix loop, off and three rounds by default', () => {
    const before = decodeProject({ slug: 'main', name: 'Main', repositories: [] });
    expect([before.autoFix, before.autoFixMaxRounds]).toEqual([false, 3]);
    const fixing = decodeProject({
      slug: 'acme',
      name: 'Acme',
      ship_on_verify: true,
      auto_fix: true,
      auto_fix_max_rounds: 5,
      repositories: [],
    });
    expect([fixing.shipOnVerify, fixing.autoFix, fixing.autoFixMaxRounds]).toEqual([true, true, 5]);
  });
});

describe('stations and insights', () => {
  it('says how a station does', () => {
    const v = decodeStationView({
      station: 'plan',
      definition: { version: 'custom-3', body: 'x', custom: true },
      active_lessons: 2,
      proposed_lessons: 1,
      sent_back_30d: 1,
      sent_back_previous_30d: 4,
    });
    expect(definitionLabel(v.definition)).toBe("this organization's v3");
    expect(lessonsLine(v)).toBe('2 lessons · 1 to review');
    expect(trend(v)).toBe(-1);
  });

  it('reads insights and their totals', () => {
    const i = decodeInsights(insightsJson());
    expect(kindCounts(i, 'feature').done).toBe(4);
    expect(kindCounts(i, 'task')).toEqual({ kind: 'task', open: 0, filed: 0, done: 0 });
    expect(i.pullRequests.syncedAt).not.toBeNull();
    expect(i.commits.syncedAt).toBeNull();
    expect(aiShare(i.commits)).toBeNull();
    expect(insightsEmpty(i)).toBe(false);
    expect(insightsEmpty(decodeInsights({}))).toBe(true);
  });
});

describe('decisions', () => {
  it('reads an open decision with its options', () => {
    const d = decodeDecision(decisionJson({ blocking: true }));
    expect(d).toMatchObject({
      id: 'd-1',
      key: 'adr-number',
      station: 'plan',
      artifactId: 'art-plan',
      question: 'ADR-0037 is taken: which number?',
      why: 'The spec names the ADR it adds.',
      other: true,
      blocking: true,
      status: 'open',
      answer: null,
    });
    expect(d.options).toEqual([
      { label: 'Take ADR-0040', effect: 'The next free number', recommended: true },
      { label: 'Confirm ADR-0037', effect: null, recommended: false },
    ]);
    expect(d.askedAt.toISOString()).toBe('2026-10-21T08:00:00.000Z');
    expect(answerText(d)).toBeNull();
  });

  it('reads answers: a choice, or text of their own', () => {
    const chose = decodeDecision(
      decisionJson({ status: 'answered', answer: { choice: 1, other: null, note: 'Keep it', by: { name: 'Ali' }, at: '2026-10-21T09:00:00Z' } }),
    );
    expect(chose.answer).toMatchObject({ choice: 1, other: null, note: 'Keep it', by: 'Ali' });
    expect(answerText(chose)).toBe('Confirm ADR-0037');
    const own = decodeDecision(
      decisionJson({ status: 'answered', answer: { choice: null, other: 'ADR-0041', note: null, by: { name: null }, at: '2026-10-21T09:00:00Z' } }),
    );
    expect(own.answer?.by).toBeNull();
    expect(answerText(own)).toBe('ADR-0041');
  });

  it('defaults `other` to true and refuses a decision without its question', () => {
    const j = decisionJson();
    delete j['other'];
    expect(decodeDecision(j).other).toBe(true);
    delete j['question'];
    expect(() => decodeDecision(j)).toThrow(FormatError);
  });

  it('reads the org list with each item, and the counts and lists of items', () => {
    const d = decodeOrgDecision(orgDecisionJson({ item: 'AC-4' }));
    expect(d.item).toEqual({ key: 'AC-4', title: 'Statement totals overflow', state: 'plan' });
    expect(decodeItemSummary(summaryJson({ key: 'AC-1', decisions_open: 2 })).decisionsOpen).toBe(2);
    const old = summaryJson({ key: 'AC-1' });
    delete old['decisions_open'];
    expect(decodeItemSummary(old).decisionsOpen).toBe(0);
    expect(decodeItem(itemJson({ decisions: [decisionJson()] })).decisions).toHaveLength(1);
  });

  it('a v3 artifact carries the decisions it asks', () => {
    const j = specV3ArtifactJson();
    j['decisions'] = [
      { id: 'adr-number', question: 'Which number?', options: [{ label: '0040', recommended: true }, { label: '0037' }] },
    ];
    const a = decodeArtifact(j);
    expect(a.decisions).toEqual([
      {
        id: 'adr-number',
        question: 'Which number?',
        why: null,
        options: [
          { label: '0040', effect: null, recommended: true },
          { label: '0037', effect: null, recommended: false },
        ],
        other: true,
      },
    ]);
    expect(decodeArtifact(triageArtifactJson()).decisions).toEqual([]);
  });

  it('only open, non-blocking decisions of the artifact up for approval stand before approving', () => {
    const plan = { station: 'plan', artifact_id: 'art-plan', verdict: 'pass', summary: '', at: '2026-10-21T08:00:00Z' };
    const item = decodeItem(
      itemJson({
        stations: [plan],
        decisions: [
          decisionJson({ id: 'open' }),
          decisionJson({ id: 'blocking', blocking: true }),
          decisionJson({ id: 'older', artifact_id: 'art-old' }),
          decisionJson({ id: 'answered', status: 'answered', answer: { choice: 0, by: { name: 'Ali' }, at: '2026-10-21T09:00:00Z' } }),
          decisionJson({ id: 'spec', station: 'spec' }),
        ],
      }),
    );
    expect(decisionsBeforeApproving(item, 'plan').map((d) => d.id)).toEqual(['open']);
    expect(decisionsBeforeApproving(item, 'spec').map((d) => d.id)).toEqual(['spec']);
  });
});

describe('epics', () => {
  it("counts who an epic needs from the board's per-reader progress and the list", () => {
    const m = (o: Parameters<typeof summaryJson>[0]) => memberFromSummary(decodeItemSummary(summaryJson(o)));
    const members = [
      m({ key: 'AC-1', waiting: { kind: 'approval', station: 'plan' } }),
      m({ key: 'AC-2', waiting: { kind: 'reporter' } }),
      m({ key: 'AC-3', blocked: true, blocked_by: [{ key: 'AC-1', title: '', state: 'plan', until: 'merged', reached: false }] }),
      m({ key: 'AC-4', waiting: { kind: 'tester' } }),
    ];
    // Staff: the approval in the list and a held member the progress counts; the reporter's
    // answer and the tester's test wait for someone else.
    const staff = decodeItemSummary(epicSummaryJson('AC-25', { progress: progressJson({ needs_you: 2 }) })).progress!;
    const c = epicCounts(staff, members);
    expect(c).toEqual({ total: 10, needYou: 2, moving: 2, waiting: 3, closed: 3 });
    expect(countsLine(c)).toBe('2 need you · 2 moving · 3 waiting · 3 of 10 done');
    // The list alone never counts fewer than it shows.
    expect(epicCounts({ ...staff, needsYou: 0 }, members).needYou).toBe(1);
    // A reporter: their answer only; the approval waits for staff.
    const asReporter = [
      m({ key: 'AC-1', waiting: { kind: 'approval', station: 'plan' }, needs_you: false }),
      m({ key: 'AC-2', waiting: { kind: 'reporter' }, needs_you: true }),
    ];
    const mine = decodeItemSummary(epicSummaryJson('AC-25', { progress: progressJson({ total: 2, closed_done: 0, closed_wont_do: 0, held: 0, needs_you: 1 }) })).progress!;
    expect(countsLine(epicCounts(mine, asReporter))).toBe('1 needs you · 1 waiting · 0 of 2 done');
    expect(countsLine({ total: 0, needYou: 0, moving: 0, waiting: 0, closed: 0 })).toBe('No members yet');
    expect(countsLine({ total: 2, needYou: 1, moving: 0, waiting: 0, closed: 1 })).toBe('1 needs you · 1 of 2 done');
  });

  it("the board's Needs you filter keeps what waits for the reader, an epic for its members", () => {
    const list = [
      epicSummaryJson('AC-25', { progress: progressJson({ needs_you: 1 }) }),
      epicSummaryJson('AC-26', { progress: progressJson({ needs_you: 0 }) }),
      epicSummaryJson('AC-27', { progress: progressJson({ needs_you: 1 }) }),
      summaryJson({ key: 'AC-1', epic: { key: 'AC-25', title: 'A' }, waiting: { kind: 'reporter' }, needs_you: true }),
      summaryJson({ key: 'AC-2', epic: { key: 'AC-25', title: 'A' }, waiting: { kind: 'held', station: 'check' }, needs_you: false }),
      summaryJson({ key: 'AC-3', epic: { key: 'AC-26', title: 'B' } }),
      summaryJson({ key: 'AC-4', waiting: { kind: 'tester' }, needs_you: true }),
      summaryJson({ key: 'AC-5', waiting: { kind: 'tester' }, needs_you: false }),
    ].map(decodeItemSummary);
    const only = needsYouOnly(groupByEpic(list));
    expect(only.epics.map((g) => [g.epic.key, g.members.map((m) => m.key)])).toEqual([
      ['AC-25', ['AC-1']],
      // Its member that needs you is not in the list (another filter): the epic stays.
      ['AC-27', []],
    ]);
    expect(only.loose.map((i) => i.key)).toEqual(['AC-4']);
  });

  it("the bar: closed first, then the columns from Ship back to Plan, zeros left out", () => {
    const p = decodeItemSummary(epicSummaryJson('AC-25')).progress!;
    expect(barSegments(p).map((s) => [s.key, s.count, s.tone])).toEqual([
      ['closed', 3, 'state-close'],
      ['review', 1, 'state-review'],
      ['build', 2, 'state-build'],
      ['plan', 4, 'state-plan'],
    ]);
  });


  it('reads an epic in the list: its own state and its progress', () => {
    const e = decodeItemSummary(epicSummaryJson('AC-25'));
    expect(e.kind).toBe('epic');
    expect(e.state).toBe('open');
    expect(e.space).toBeNull();
    expect(e.epic).toBeNull();
    expect(e.progress).toEqual({
      total: 10,
      closedDone: 2,
      closedWontDo: 1,
      byState: { plan: 4, spec: 0, build: 2, review: 1, test: 0, ship: 0 },
      held: 1,
      working: 0,
      needsYou: 1,
    });
    expect(progressLine(e.progress!)).toBe('3 of 10 closed · 4 in Plan · 2 in Build · 1 in Review · 1 held');
    expect(progressLine({ total: 0, closedDone: 0, closedWontDo: 0, byState: {}, held: 0, working: 2, needsYou: 0 })).toBe(
      '0 of 0 closed · 2 working',
    );
    expect(['open', 'done', 'wont_do'].map(epicStateLabel)).toEqual(['Open', 'Done', "Won't do"]);
  });

  it("reads a member's epic; none when absent (a reporter) or null", () => {
    expect(decodeItemSummary(summaryJson({ key: 'AC-4', epic: { key: 'AC-25', title: 'Acme' } })).epic).toEqual({
      key: 'AC-25',
      title: 'Acme',
    });
    expect(decodeItemSummary(summaryJson({ key: 'AC-4', epic: null })).epic).toBeNull();
    expect(decodeItemSummary(summaryJson({ key: 'AC-4' })).epic).toBeNull();
    expect(decodeItemSummary(summaryJson({ key: 'AC-4' })).progress).toBeNull();
    expect(decodeItem(itemJson({ key: 'AC-4', epic: { key: 'AC-25', title: 'Acme' } })).epic?.key).toBe('AC-25');
  });

  it("reads an epic's members with their waits and work", () => {
    const e = decodeItem(
      epicJson({
        members: [
          memberJson('AC-4', 'Bookings', 'build', {
            parts: 2,
            jobs: [{ station: 'build', status: 'queued', created_at: '2026-10-21T08:00:00Z' }],
          }),
          memberJson('AC-5', 'Refunds', 'plan', { blocked: true, waits: [{ key: 'AC-4', until: 'released', reached: false }] }),
          memberJson('AC-6', 'Export', 'close', { outcome: 'done', kind: 'bug' }),
          memberJson('AC-7', 'Nightly', 'review', { waiting: { kind: 'held', station: 'review', verdict: 'fail' } }),
        ],
        progress: progressJson({ total: 3, closed_done: 1, closed_wont_do: 0 }),
      }),
    );
    expect(e.members.map((m) => [m.key, m.kind, m.state, m.outcome, m.parts, m.working, m.blocked])).toEqual([
      ['AC-4', 'feature', 'build', null, 2, true, false],
      ['AC-5', 'feature', 'plan', null, 0, false, true],
      ['AC-6', 'bug', 'close', 'done', 0, false, false],
      ['AC-7', 'feature', 'review', null, 0, false, false],
    ]);
    expect(e.members[0].waiting).toBeNull();
    expect(e.members[3].waiting).toEqual({ kind: 'held', station: 'review', verdict: 'fail', on: 'staff' });
    expect(e.members.map((m) => m.needsYou)).toEqual([false, false, false, true]);
    expect(e.moves.map((m) => [m.to, m.reason])).toEqual([['close', true]]);
    expect(e.members[1].waits).toEqual([{ key: 'AC-4', until: 'released', reached: false }]);
    expect(e.members[0].jobs[0].status).toBe('queued');
    // Any other item has none.
    expect(decodeItem(itemJson()).members).toEqual([]);
  });

  it('groups the board: members under their listed epic, in list order; the rest loose', () => {
    const groups = groupByEpic(
      [
        summaryJson({ key: 'AC-5', epic: { key: 'AC-25', title: 'A' } }),
        epicSummaryJson('AC-25'),
        summaryJson({ key: 'AC-1', epic: null }),
        summaryJson({ key: 'AC-4', epic: { key: 'AC-25', title: 'A' } }),
        summaryJson({ key: 'AC-7', epic: { key: 'AC-30', title: 'not listed' } }),
        epicSummaryJson('AC-26'),
      ].map(decodeItemSummary),
    );
    expect(groups.epics.map((g) => [g.epic.key, g.members.map((m) => m.key)])).toEqual([
      ['AC-25', ['AC-5', 'AC-4']],
      ['AC-26', []],
    ]);
    expect(groups.loose.map((i) => i.key)).toEqual(['AC-1', 'AC-7']);
  });
});

describe('GitHub', () => {
  it('reads the app, the installations and how each repository is read', () => {
    const g = decodeGitHubView(githubJson({ installations: [installationJson({ suspended_at: '2026-10-26T10:00:00Z' })] }));
    expect(g.app).toEqual({ configured: true, slug: 'thrum-board', problems: [] });
    expect(g.token).toBe(false);
    expect(g.warning).toBeNull();
    const i = g.installations[0];
    expect(i.installationId).toBe(41);
    expect(i.accountLogin).toBe('acme');
    expect(i.repositorySelection).toBe('selected');
    expect(i.repositories).toEqual(['acme/acme-api']);
    expect(i.suspendedAt?.toISOString()).toBe('2026-10-26T10:00:00.000Z');
    expect(i.connectedAt.toISOString()).toBe('2026-10-26T09:00:00.000Z');
    expect(g.repositories.map((r) => [r.name, r.via, r.error])).toEqual([
      ['acme-api', 'app', null],
      ['acme-web', null, 'GitHub answered 404'],
    ]);
    expect(g.repositories[1].syncedAt).toBeNull();
  });

  it('reads a board without an app, and refuses one without `app` or an installation without its id', () => {
    const g = decodeGitHubView({
      app: { configured: false, slug: null, problems: ['THRUM_GITHUB_APP_ID is not set'] },
      token: true,
      warning: 'No repository is read',
    });
    expect(g.app.problems).toEqual(['THRUM_GITHUB_APP_ID is not set']);
    expect(g.installations).toEqual([]);
    expect(g.repositories).toEqual([]);
    expect(g.warning).toBe('No repository is read');
    expect(() => decodeGitHubView({ token: true })).toThrow(FormatError);
    const noId = installationJson();
    delete noId['installation_id'];
    expect(() => decodeGitHubView(githubJson({ installations: [noId] }))).toThrow(FormatError);
  });

  it('reads what a history sync answers, and refuses one without its count', () => {
    const s = decodeHistorySynced({
      repositories: 2,
      failed: [{ repository: 'a/b', error: 'GitHub answered 403' }],
      without_credentials: ['c/d'],
    });
    expect(s).toEqual({ repositories: 2, failed: [{ repository: 'a/b', error: 'GitHub answered 403' }], withoutCredentials: ['c/d'] });
    expect(() => decodeHistorySynced({ failed: [] })).toThrow(FormatError);
  });

  it('reads what a disconnect answers', () => {
    const d = decodeGitHubDisconnected({
      installation_id: 41,
      account_login: 'acme',
      uninstall_url: 'https://github.com/x',
      message: 'Forgotten.',
    });
    expect(d).toEqual({ installationId: 41, accountLogin: 'acme', uninstallUrl: 'https://github.com/x', message: 'Forgotten.' });
  });
});

describe('authentication', () => {
  const user = { id: 'u-1', email: 'a@b.c', name: 'A', is_admin: false };

  it('a session in a cookie has no token; one for another origin has', () => {
    expect(decodeAuthResult({ user }).token).toBeNull();
    expect(decodeAuthResult({ token: 't-1', user }).token).toBe('t-1');
  });

  it('tells a second step from a session', () => {
    const step = decodeSignInAnswer({ mfa_required: true, ticket: 'tick', methods: ['passkey', 'recovery_code'] });
    expect(step).toEqual({ mfaRequired: true, ticket: 'tick', methods: ['passkey', 'recovery_code'] });
    expect(isMfaNeeded(step)).toBe(true);
    expect(isMfaNeeded(decodeSignInAnswer({ user }))).toBe(false);
    expect(() => decodeSignInAnswer({ mfa_required: true, methods: [] })).toThrow(FormatError);
  });

  it('reads whether the board holds this person at enrolment', () => {
    expect(decodeMe({ user, memberships: [], must_enrol_mfa: true }).mustEnrolMfa).toBe(true);
    expect(decodeMe({ user, memberships: [] }).mustEnrolMfa).toBe(false);
  });

  it('reads a session and an event, with their unknown ends', () => {
    const s = decodeAccountSession({
      id: 's-1',
      created_at: '2026-10-31T08:00:00Z',
      last_seen_at: '2026-10-31T09:00:00Z',
      expires_at: '2026-11-01T08:00:00Z',
      ip: null,
      user_agent: null,
      current: false,
    });
    expect(s).toMatchObject({ id: 's-1', ip: null, userAgent: null, current: false });
    expect(s.lastSeenAt.toISOString()).toBe('2026-10-31T09:00:00.000Z');
    const e = decodeAuthEvent({ kind: 'signed_in', ip: '203.0.113.7', user_agent: 'Firefox', at: '2026-10-31T08:00:00Z' });
    expect(e).toMatchObject({ kind: 'signed_in', ip: '203.0.113.7', userAgent: 'Firefox' });
  });

  it('reads what protects an account', () => {
    const m = decodeMfaStatus({
      has_password: true,
      totp: true,
      passkeys: [{ id: 'pk-1', name: 'Laptop', created_at: '2026-10-30T09:00:00Z', last_used_at: '2026-10-31T09:00:00Z' }],
      recovery_codes: 9,
      totp_available: true,
      passkeys_available: false,
    });
    expect(m).toMatchObject({ totp: true, recoveryCodes: 9, totpAvailable: true, passkeysAvailable: false });
    expect(m.passkeys[0].lastUsedAt?.toISOString()).toBe('2026-10-31T09:00:00.000Z');
  });

  it('reads a TOTP setup, and recovery codes only when the first factor brought them', () => {
    expect(decodeTotpSetup({ secret: 'ABC', uri: 'otpauth://x', qr: ['10', '01'] })).toEqual({
      secret: 'ABC',
      uri: 'otpauth://x',
      qr: ['10', '01'],
    });
    expect(decodeTotpConfirmed({ recovery_codes: null }).recoveryCodes).toBeNull();
    expect(decodeTotpConfirmed({ recovery_codes: ['AAAA-BBBB'] }).recoveryCodes).toEqual(['AAAA-BBBB']);
    expect(decodePasskeyAdded({ id: 'pk-1', name: 'Laptop', recovery_codes: null }).recoveryCodes).toBeNull();
  });
});
