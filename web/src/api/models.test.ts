import { describe, expect, it } from 'vitest';
import {
  budgetText,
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
  readBudget,
  stackLabel,
  stateLabel,
  stationsOf,
  waitingForYou,
  waitingLabel,
  boardMergeLabel,
  waitSetByLabel,
  withStationBudget,
  withStationThinking,
  withoutFinished,
  workingJob,
  sessionCommand,
  aiShare,
  insightsEmpty,
  percentLabel,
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
  decodePairing,
  isMfaNeeded,
  decodeFeatureMap,
  decodeMapChange,
  actionLine,
  decodeSurveyRun,
  entryEdit,
  entryValues,
  readActionLine,
  readStepLine,
  stepLine,
  isEntrySlug,
  attentionEmpty,
  awaitsStaff,
  causeLabel,
  decisionsByItem,
  recommendedAnswers,
  decodeAttention,
  decodeRunner,
  settlesItself,
  strandedLabel,
} from './models';
import {
  decisionJson,
  insightsJson,
  itemJson,
  orgDecisionJson,
  orgDetailJson,
  partRowJson,
  reviewArtifactJson,
  reviewVerifiedArtifactJson,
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
  featureMapJson,
  flowMapJson,
  mapChangeJson,
  surveyRunJson,
  surveySettingsJson,
  runnerHealthJson,
  runnerJson,
  strandedJson,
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

  it('reads a review with and without verified findings', () => {
    const verified = decodeArtifact(reviewVerifiedArtifactJson());
    expect(verified.station.kind).toBe('review');
    expect(verified.verdict).toBe('fail');
    expect(verified.body).toContain('## Verification\n\n- [major] lib/statement/box.dart:18: confirmed:');
    expect(verified.body).toContain('- [blocking] lib/statement/box.dart:41: rejected:');
    const unverified = decodeArtifact(reviewArtifactJson());
    expect(unverified.verdict).toBe('fail');
    expect(unverified.body).not.toContain('## Verification');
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
    expect(waitingLabel(w('merge'), true)).toBe('Waits for you to merge');
    expect(waitingLabel(w('merge'), false)).toBe('Waiting for staff to merge');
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

  it("reads what a part's row waits for: its merge", () => {
    const j = partRowJson('AC-1.1', 1, 'api', 'review', 'first', { pullRequest: 5 });
    expect([decodePartLine(j).waiting, decodePartLine(j).needsYou]).toEqual([null, false]);
    j['waiting'] = { kind: 'merge', on: 'staff' };
    j['needs_you'] = true;
    const p = decodePartLine(j);
    expect(p.waiting).toEqual({ kind: 'merge', station: null, verdict: null, on: 'staff' });
    expect(waitingLabel(p.waiting!, p.needsYou)).toBe('Waits for you to merge');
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

  it("changes the named parts of a station's budget and nothing else of the workflow", () => {
    const wf = standardWorkflowJson();
    const before = JSON.stringify(wf);
    type Steps = Record<string, { station: string; budget: Record<string, number>; runner_labels?: string[] }[]>;
    const verify = (j: typeof wf) => (j['stations'] as Steps)['test']!.find((s) => s.station === 'verify')!;
    const out = withStationBudget(wf, 'verify', { usdMicros: 10_000_000 });
    expect(JSON.stringify(wf)).toBe(before);
    expect(verify(out).budget).toEqual({ ...verify(wf).budget, usd_micros: 10_000_000 });
    // Everything but that one number is as it was.
    verify(out).budget['usd_micros'] = verify(wf).budget['usd_micros']!;
    expect(out).toEqual(wf);
    const all = withStationBudget(wf, 'verify', { usdMicros: 0, seconds: 2_700, tokens: 6_000_000 });
    expect(verify(all).budget).toEqual({ tokens: 6_000_000, seconds: 2_700, usd_micros: 0 });
    expect(verify(all).runner_labels).toEqual(verify(wf).runner_labels);
    // A station no column runs changes nothing.
    expect(withStationBudget(wf, 'sort', { usdMicros: 1 })).toEqual(wf);
  });

  it('reads a budget form as only what was changed, and says what does not read', () => {
    const budget = { tokens: 4_000_000, seconds: 1_800, usdMicros: 3_000_000 };
    const shown = budgetText(budget);
    expect(shown).toEqual({ usd: '3', minutes: '30', tokens: '4000000' });
    expect(readBudget(budget, shown)).toEqual({ change: {}, errors: {} });
    expect(readBudget(budget, { ...shown, usd: '$10' })).toEqual({ change: { usdMicros: 10_000_000 }, errors: {} });
    expect(readBudget(budget, { ...shown, usd: '3.00' }).change).toEqual({});
    expect(readBudget(budget, { usd: '0', minutes: '45', tokens: '6,000,000' })).toEqual({
      change: { usdMicros: 0, seconds: 2_700, tokens: 6_000_000 },
      errors: {},
    });
    expect(readBudget(budget, { usd: 'ten', minutes: '1.5', tokens: '0' })).toEqual({
      change: {},
      errors: {
        usd: 'An amount in US dollars, such as 10 or 2.50; 0 is no dollar ceiling.',
        minutes: 'A whole number of minutes, at least 1.',
        tokens: 'A whole number of tokens, at least 1.',
      },
    });
    // A budget that is no whole minute keeps its seconds until the minutes are retyped.
    const odd = { ...budget, seconds: 90 };
    expect(budgetText(odd).minutes).toBe('1.5');
    expect(readBudget(odd, { ...budgetText(odd), usd: '4' }).change).toEqual({ usdMicros: 4_000_000 });
    expect(readBudget(odd, { ...budgetText(odd), minutes: '2' }).change).toEqual({ seconds: 120 });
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
    expect(isProjectSlug('acme-books-2')).toBe(true);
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

  it('reads whether staff approve plans and the board marks pull requests ready', () => {
    const before = decodeProject({ slug: 'main', name: 'Main', repositories: [] });
    expect([before.approvePlans, before.readyAfterBuild]).toEqual([true, false]);
    const specOnly = decodeProject({
      slug: 'acme',
      name: 'Acme',
      approve_plans: false,
      ready_after_build: true,
      repositories: [],
    });
    expect([specOnly.approvePlans, specOnly.readyAfterBuild]).toEqual([false, true]);
  });

  it('reads whether the build agent resolves merge conflicts', () => {
    const before = decodeProject({ slug: 'main', name: 'Main', repositories: [] });
    expect(before.agentResolvesConflicts).toBe(false);
    const on = decodeProject({
      slug: 'acme',
      name: 'Acme',
      agent_resolves_conflicts: true,
      repositories: [],
    });
    expect(on.agentResolvesConflicts).toBe(true);
    // Off unless the board says so.
    expect(before.mergeAfterReview).toBe(false);
    expect(decodeProject({ slug: 'm', name: 'M', merge_after_review: true, repositories: [] }).mergeAfterReview).toBe(
      true,
    );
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
    // Merges wait for staff too; a board before it sends none.
    expect([i.waiting.merge, waitingForYou(i)]).toEqual([0, 2]);
    const merges = insightsJson();
    (merges['waiting'] as Record<string, number>)['merge'] = 3;
    expect(waitingForYou(decodeInsights(merges))).toBe(5);
  });

  it('reads how reviews do, zero when a board sends none', () => {
    const r = decodeInsights(insightsJson()).reviews;
    expect([r.runs, r.firstRound, r.wrongRate, r.fixedShare]).toEqual([3, { items: 2, passed: 1 }, 0.2, 0.667]);
    expect(r.bySeverity.map((s) => s.severity)).toEqual(['blocking', 'major', 'minor', 'nit']);
    expect(r.bySeverity[3]).toMatchObject({ findings: 0, perReview: null });
    expect(r.outcomes).toEqual({ fixed: 2, ignored: 1, wrong: 1, dropped: 1, open: 1, unknown: 0 });
    expect(decodeInsights({}).reviews).toMatchObject({ runs: 0, bySeverity: [], wrongRate: null, fixedShare: null });
    expect([percentLabel(0.667), percentLabel(null)]).toEqual(['67%', '—']);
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
      decisionJson({ status: 'answered', answer: { choice: 1, other: null, note: 'Keep it', by: { name: 'Kim' }, at: '2026-10-21T09:00:00Z' } }),
    );
    expect(chose.answer).toMatchObject({ choice: 1, other: null, note: 'Keep it', by: 'Kim' });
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

  it('reads who drives an item from their session, and none when nobody does', () => {
    const driven = decodeItemSummary(
      summaryJson({
        key: 'AC-1',
        driven: { by: 'Kim', since: '2026-12-01T09:00:00Z', until: '2026-12-01T13:00:00Z' },
      }),
    ).driven;
    expect(driven?.by).toBe('Kim');
    expect(driven?.until.toISOString()).toBe('2026-12-01T13:00:00.000Z');
    expect(decodeItemSummary(summaryJson({ key: 'AC-1', driven: null })).driven).toBeNull();
    const older = summaryJson({ key: 'AC-1' });
    delete older['driven'];
    expect(decodeItemSummary(older).driven).toBeNull();
  });

  it('finds the recommended option of each open decision, and groups the org list by item', () => {
    const none = [
      { label: 'Skyla', effect: null, recommended: false },
      { label: 'Internal', effect: null, recommended: false },
    ];
    const second = [
      { label: 'Invoices', effect: null, recommended: false },
      { label: 'Reports', effect: 'To the reports queue', recommended: true },
    ];
    const list = [
      decodeOrgDecision(orgDecisionJson({ id: 'd-1' })),
      decodeOrgDecision(orgDecisionJson({ id: 'd-2', item: 'AC-4', options: second })),
      decodeOrgDecision(orgDecisionJson({ id: 'd-3', options: none })),
      decodeOrgDecision(orgDecisionJson({ id: 'd-4', status: 'answered' })),
      decodeOrgDecision(orgDecisionJson({ id: 'd-5', status: 'dropped' })),
      decodeOrgDecision(orgDecisionJson({ id: 'd-6', station: 'sort', settles_at: '2026-10-23T08:00:00Z' })),
    ];
    // Open ones with a recommended option only, in their order, a settling one included.
    expect(recommendedAnswers(list).map((a) => [a.decision.id, a.choice, a.option.label, a.option.effect])).toEqual([
      ['d-1', 0, 'Take ADR-0040', 'The next free number'],
      ['d-2', 1, 'Reports', 'To the reports queue'],
      ['d-6', 0, 'Take ADR-0040', 'The next free number'],
    ]);
    expect(recommendedAnswers([])).toEqual([]);
    // Items in the order they first appear, each with its decisions in theirs.
    expect(decisionsByItem(list).map((g) => [g.item.key, g.decisions.map((d) => d.id)])).toEqual([
      ['AC-1', ['d-1', 'd-3', 'd-4', 'd-5', 'd-6']],
      ['AC-4', ['d-2']],
    ]);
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
          decisionJson({ id: 'answered', status: 'answered', answer: { choice: 0, by: { name: 'Kim' }, at: '2026-10-21T09:00:00Z' } }),
          decisionJson({ id: 'spec', station: 'spec' }),
        ],
      }),
    );
    expect(decisionsBeforeApproving(item, 'plan').map((d) => d.id)).toEqual(['open']);
    expect(decisionsBeforeApproving(item, 'spec').map((d) => d.id)).toEqual(['spec']);
  });
});

describe('waits a station declares', () => {
  it('reads who made a wait, why, and the item a part inherits it from', () => {
    const waits = decodeItemSummary(
      summaryJson({
        key: 'AC-56.1',
        blocked: true,
        blocked_by: [
          { key: 'AC-40', title: 'Hotel list', state: 'build', until: 'merged', reached: false, via: 'AC-56',
            set_by: { kind: 'agent', station: 'plan' }, reason: 'It extends the hotel list endpoint.' },
          { key: 'AC-41', title: '', state: 'test', until: 'verified', reached: false, set_by: { kind: 'staff', name: 'Kim' } },
          { key: 'AC-56.2', title: '', state: 'build', until: 'stack', reached: false },
        ],
      }),
    ).blockedBy;
    expect(waits.map(waitSetByLabel)).toEqual(['Set by the plan station', 'Set by Kim', null]);
    expect(waits.map((w) => [w.reason, w.via])).toEqual([
      ['It extends the hotel list endpoint.', 'AC-56'],
      [null, null],
      [null, null],
    ]);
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

  it('reads a pairing, its request only while asked, and refuses a status it does not know', () => {
    const waiting = decodePairing({ id: 'p', status: 'waiting', expires_at: '2026-12-25T08:10:00Z', request: null });
    expect(waiting).toEqual({ id: 'p', status: 'waiting', expiresAt: new Date('2026-12-25T08:10:00Z'), request: null });
    const asked = decodePairing({
      id: 'p',
      status: 'asked',
      expires_at: '2026-12-25T08:10:00Z',
      request: {
        user_code: 'BCDF-GHJK',
        name: 'Pixel 9',
        ip: null,
        user_agent: null,
        created_at: '2026-12-25T08:01:00Z',
        expires_at: '2026-12-25T08:11:00Z',
      },
    });
    expect(asked.request?.name).toBe('Pixel 9');
    expect(() => decodePairing({ id: 'p', status: 'lost', expires_at: '2026-12-25T08:10:00Z' })).toThrow(FormatError);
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

describe('withoutFinished', () => {
  const now = new Date('2026-11-09T12:00:00Z');
  const item = (key: string, state: string, closedAt: string | null, kind = 'task') =>
    decodeItemSummary({ ...summaryJson({ key, state, kind }), closed_at: closedAt });

  it('leaves out finished epics but the chosen one, and items closed before the window or at no known time', () => {
    const list = [
      item('AC-1', 'done', null, 'epic'),
      item('AC-2', 'wont_do', null, 'epic'),
      item('AC-3', 'open', null, 'epic'),
      item('AC-4', 'close', '2026-10-26T12:00:00Z'),
      item('AC-5', 'close', '2026-10-26T11:59:59Z'),
      item('AC-6', 'close', null),
      item('AC-7', 'build', null),
    ];
    const { list: kept, hidden } = withoutFinished(list, { kind: 'one', key: 'AC-2' }, 14, now);
    expect(kept.map((i) => i.key)).toEqual(['AC-2', 'AC-3', 'AC-4', 'AC-7']);
    // One epic chosen: only its own members count.
    expect(hidden).toEqual({ epics: 0, closed: 0, before: new Date('2026-10-26T12:00:00Z') });
    expect(withoutFinished(list, { kind: 'all' }, 14, now).hidden).toEqual({
      epics: 2,
      closed: 2,
      before: new Date('2026-10-26T12:00:00Z'),
    });
    expect(withoutFinished(list, { kind: 'all' }, 30, now).list.map((i) => i.key)).toEqual(['AC-3', 'AC-4', 'AC-5', 'AC-7']);
  });
});

describe('the feature map', () => {
  it('reads a whole map: entries with their fields, proposals and screenshot, the counts and the survey', () => {
    const m = decodeFeatureMap(featureMapJson());
    expect(m).toMatchObject({ project: 'main', projectName: 'Main', version: 7, counts: { seen: 2, stale: 1, proposals: 1 } });
    expect(m.entries.map((e) => e.slug)).toEqual(['invoice-list', 'invoice-new', 'sign-in']);
    const [list, form, signIn] = m.entries;
    expect(list).toMatchObject({
      title: 'Invoices',
      area: 'Accounting',
      url: '/accounting/invoices',
      menu: ['Accounting', 'Invoices'],
      fields: ['Number', 'Customer', 'Total'],
      shortcuts: [{ keys: 'Ctrl+K', does: 'searches' }],
      api: [{ method: 'GET', path: '/api/invoices' }],
      status: 'seen',
      screenshot: { name: 'invoice-list.png', mediaType: 'image/png', bytes: 20_480 },
      seen: { item: 'EX-12', survey: null },
      version: 4,
    });
    expect(list!.seen!.at).toBeInstanceOf(Date);
    expect(form).toMatchObject({
      status: 'stale',
      statusReason: 'The New invoice button is gone from the list.',
      screenshot: null,
      staffFields: ['title'],
      proposals: [{ field: 'title', value: 'Create invoice', item: null, survey: 'sv-1' }],
      editedBy: 'Kim',
    });
    expect(signIn).toMatchObject({ area: null, menu: [] });
    expect(m.survey).toMatchObject({
      scheduleText: 'At 06:00, only on Monday.',
      browser: true,
      last: { id: 'sv-1', status: 'done', seen: 3, added: 1, costUsdMicros: 420_000, report: null },
    });
    // The settings stay as the board sent them, so a form can send back what it does not show.
    expect(m.survey.settings).toEqual(surveySettingsJson());
  });

  it('reads a survey with its report, and a change', () => {
    expect(decodeSurveyRun(surveyRunJson({ report: '## Screens' })).report).toBe('## Screens');
    expect(decodeMapChange(mapChangeJson())).toMatchObject({ id: 'ch-1', entry: 'invoice-new', kind: 'proposed', fields: { title: 'Create invoice' }, survey: 'sv-1' });
  });

  it('reads screens inside screens, their actions, the flows and the backlog', () => {
    const m = decodeFeatureMap(flowMapJson());
    expect(m.counts).toEqual({ seen: 2, stale: 1, proposals: 1, flows: 1, staleFlows: 1, backlog: 2 });
    const [list, form] = m.entries;
    expect(list).toMatchObject({ kind: 'page', parent: null, step: null });
    expect(form).toMatchObject({ kind: 'form', parent: 'invoice-list', step: 'click New invoice' });
    expect(list!.actions[0]).toMatchObject({ label: 'New invoice', kind: 'button', to: 'invoice-new', changesData: false, status: 'seen', seen: { item: 'EX-12' } });
    expect(form!.actions[1]).toMatchObject({
      label: 'Save and post',
      changesData: true,
      condition: 'Customer is disabled until a Branch is chosen',
      status: 'stale',
      statusReason: 'The form has no Save and post any more.',
    });
    expect(m.flows[0]).toMatchObject({ slug: 'create-an-invoice', status: 'stale', walked: { item: 'EX-12' }, staffFields: [] });
    expect(m.flows[0]!.steps.map((s) => [s.entry, s.entryTitle, s.action, s.note, s.to, s.changesData, s.stale != null])).toEqual([
      ['invoice-list', 'Invoices', 'New invoice', null, 'invoice-new', false, false],
      ['invoice-new', 'New invoice', null, 'Choose a Branch', null, false, false],
      ['invoice-new', 'New invoice', 'Save and post', null, null, true, true],
    ]);
    expect(m.backlog).toEqual([
      { label: 'Suppliers', where: 'Purchases menu', reason: 'ran out of turns' },
      { label: 'Allocations', where: 'a tab of an invoice', reason: null },
    ]);
    expect(m.backlogAt).toBeInstanceOf(Date);
    // An older board says none of it: a page with no flow and no backlog.
    const old = featureMapJson();
    for (const key of ['flows', 'backlog', 'backlog_at']) delete old[key];
    old['counts'] = { seen: 2, stale: 1, proposals: 1 };
    const before = decodeFeatureMap(old);
    expect([before.flows, before.backlog, before.counts.flows, before.counts.backlog]).toEqual([[], [], 0, 0]);
    expect(decodeSurveyRun(surveyRunJson({ not_opened: 4 })).notOpened).toBe(4);
    expect(decodeMapChange(mapChangeJson({ entry: null, flow: 'create-an-invoice' }))).toMatchObject({ entry: null, flow: 'create-an-invoice' });
  });

  it('writes an action and a step on one line and reads them back', () => {
    const actions = [
      { label: 'Export', kind: 'button', to: null, state: null, changes_data: false, condition: null },
      { label: '+ Travel Invoice', kind: 'button', to: 'invoices-new', state: null, changes_data: false, condition: null },
      { label: 'Ticket', kind: 'tile', to: 'invoices-new-ticket', state: null, changes_data: false, condition: 'Customer is disabled until a Branch is chosen' },
      { label: 'Save as Draft', kind: 'button', to: 'invoice', state: 'saved as a draft', changes_data: true, condition: null },
      { label: 'Filter', kind: 'link', to: null, state: 'the filter panel is open', changes_data: false, condition: null },
    ];
    expect(actions.map(actionLine)).toEqual([
      'Export',
      '+ Travel Invoice → invoices-new',
      'Ticket [tile] → invoices-new-ticket | Customer is disabled until a Branch is chosen',
      'Save as Draft ! → invoice: saved as a draft',
      'Filter [link] → : the filter panel is open',
    ]);
    expect(actions.map(actionLine).map(readActionLine)).toEqual(actions);
    expect(readActionLine('Save as Draft ! -> invoice')).toMatchObject({ label: 'Save as Draft', changes_data: true, to: 'invoice' });
    expect(readActionLine('Save!')).toMatchObject({ label: 'Save!', changes_data: false });
    expect(readActionLine('   ')).toBeNull();
    const steps = [{ entry: 'invoices', action: '+ Travel Invoice' }, { entry: 'invoices-new', note: 'Choose a Branch' }, { entry: 'invoice', action: 'Refund', note: 'Only once posted' }];
    expect(steps.map(stepLine)).toEqual(['invoices: + Travel Invoice', 'invoices-new: | Choose a Branch', 'invoice: Refund | Only once posted']);
    expect(steps.map(stepLine).map(readStepLine)).toEqual(steps);
    expect(readStepLine('no screen')).toBeNull();
    expect(readStepLine('invoices:')).toBeNull();
  });

  it('refuses an entry without its required fields', () => {
    const j = featureMapJson();
    delete (j['entries'] as Record<string, unknown>[])[0]!['slug'];
    expect(() => decodeFeatureMap(j)).toThrow(FormatError);
  });

  it('edits only the fields that changed; a new entry sends the fields it has', () => {
    const entry = decodeFeatureMap(featureMapJson()).entries[0]!;
    const values = { ...entryValues(entry), title: 'Invoice list', fields: [...entry.fields, 'Due date'] };
    expect(entryEdit(entry, values)).toEqual({ title: 'Invoice list', fields: ['Number', 'Customer', 'Total', 'Due date'] });
    expect(entryEdit(entry, entryValues(entry))).toEqual({});
    expect(entryEdit(entry, { ...entryValues(entry), area: '' })).toEqual({ area: '' });
    expect(entryEdit(null, { ...entryValues(entry), notes: '', menu: [], shortcuts: [] })).toEqual({
      title: 'Invoices',
      area: 'Accounting',
      url: '/accounting/invoices',
      summary: 'Every invoice of the active company, newest first.',
      fields: ['Number', 'Customer', 'Total'],
      actions: [
        { label: 'New invoice', kind: 'button', to: 'invoice-new', state: null, changes_data: false, condition: null },
        { label: 'Export', kind: 'link', to: null, state: null, changes_data: false, condition: null },
      ],
      api: [{ method: 'GET', path: '/api/invoices' }],
    });
    expect(isEntrySlug('invoice-list')).toBe(true);
    expect(isEntrySlug('-list')).toBe(false);
    expect(isEntrySlug('Invoices')).toBe(false);
  });
});

describe('a board that heals itself', () => {
  it('reads whether a runner is online and why it cannot work, with what fixes it', () => {
    const ok = decodeRunner(runnerJson());
    expect([ok.online, ok.health]).toEqual([true, null]);
    // An older board says neither.
    const old = runnerJson();
    delete old['online'];
    delete old['health'];
    expect([decodeRunner(old).online, decodeRunner(old).health]).toEqual([false, null]);
    const sick = decodeRunner(runnerJson('run-2', 'ec2', false, { online: false, health: runnerHealthJson() }));
    expect(sick.online).toBe(false);
    expect(sick.health).toEqual({
      cause: 'agent_sign_in',
      detail: 'Invalid API key · Please run /login',
      since: new Date('2026-10-17T08:30:00Z'),
      checkedAt: new Date('2026-10-17T08:58:00Z'),
      nextCheckAt: new Date('2026-10-17T09:30:00Z'),
      fix: "Sign Claude Code in again on runner ec2: `claude auth login` as the runner's user; it checks itself again at 09:30 UTC and resumes by itself.",
    });
    const bare = decodeRunner(runnerJson('run-3', 'pi', false, { health: { cause: 'disk_full', fix: 'Free disk space.' } }));
    expect(bare.health).toEqual({ cause: 'disk_full', detail: null, since: null, checkedAt: null, nextCheckAt: null, fix: 'Free disk space.' });
    expect(() => decodeRunner(runnerJson('run-4', 'x', false, { health: { fix: 'no cause' } }))).toThrow(FormatError);
  });

  it('says each cause in words, an unknown one as itself', () => {
    expect(
      ['agent_sign_in', 'disk_full', 'repository_access', 'model_provider', 'time_budget', 'dollar_budget', 'cosmic_ray'].map(
        causeLabel,
      ),
    ).toEqual([
      'Claude Code could not sign in',
      "the runner's disk is full",
      'the runner could not reach the repository',
      'the model provider was overloaded or unreachable',
      'the run reached its time budget',
      'the run reached its dollar budget',
      'cosmic ray',
    ]);
  });

  it('reads what needs staff beyond any item: runners in trouble and stranded jobs', () => {
    const a = decodeAttention({
      runners: [runnerJson('run-2', 'ec2', false, { health: runnerHealthJson() })],
      waiting: [strandedJson('AC-195', 'triage', 'unhealthy', ['ec2']), strandedJson('AC-17.3', 'build', 'no_runner')],
    });
    expect(a.runners.map((r) => [r.name, r.health?.cause])).toEqual([['ec2', 'agent_sign_in']]);
    expect(a.waiting[0]).toEqual({
      item: { key: 'AC-195', title: 'AC-195 title' },
      station: 'triage',
      queuedAt: new Date('2026-10-17T08:00:00Z'),
      labels: ['triage'],
      why: 'unhealthy',
      runners: ['ec2'],
    });
    expect(a.waiting[1]).toMatchObject({ item: { key: 'AC-17.3' }, station: 'build', why: 'no_runner', runners: [] });
    expect(attentionEmpty(a)).toBe(false);
    expect(attentionEmpty(decodeAttention({ runners: [], waiting: [] }))).toBe(true);
    expect(attentionEmpty(decodeAttention({}))).toBe(true);
    expect(() => decodeAttention({ waiting: [{ station: 'build', queued_at: '2026-10-17T08:00:00Z' }] })).toThrow(FormatError);
  });

  it('says why stranded jobs wait, for one job or several', () => {
    expect(['unhealthy', 'paused', 'offline', 'no_runner'].map((w) => strandedLabel(w, 1))).toEqual([
      'its runners cannot work',
      'its runners are paused',
      'no runner with its labels is online',
      'no runner carries its labels',
    ]);
    expect(['unhealthy', 'paused', 'offline', 'no_runner'].map((w) => strandedLabel(w, 3))).toEqual([
      'their runners cannot work',
      'their runners are paused',
      'no runner with their labels is online',
      'no runner carries their labels',
    ]);
  });

  it("reads when the board settles a sort's decision, and that it did", () => {
    const open = decodeDecision(decisionJson({ station: 'sort', settles_at: '2026-10-23T08:00:00Z' }));
    expect(open.settlesAt).toEqual(new Date('2026-10-23T08:00:00Z'));
    expect([settlesItself(open), awaitsStaff(open)]).toEqual([true, false]);
    const asked = decodeDecision(decisionJson());
    expect(asked.settlesAt).toBeNull();
    expect([settlesItself(asked), awaitsStaff(asked)]).toEqual([false, true]);
    const settled = decodeDecision(
      decisionJson({
        station: 'sort',
        status: 'answered',
        settles_at: null,
        answer: { choice: 0, other: null, note: null, by: { name: null }, at: '2026-10-23T08:01:00Z', settled: true },
      }),
    );
    expect(settled.answer).toMatchObject({ choice: 0, by: null, settled: true });
    expect([settlesItself(settled), awaitsStaff(settled)]).toEqual([false, false]);
    // A person's answer, and one from an older board, are not settled.
    expect(
      decodeDecision(
        decisionJson({ status: 'answered', answer: { choice: 1, other: null, note: null, by: { name: 'Kim' }, at: '2026-10-21T09:00:00Z' } }),
      ).answer?.settled,
    ).toBe(false);
  });

  it('reads the CI jobs that failed again on a merge, and says them on the card', () => {
    const j = summaryJson({ key: 'AC-7', state: 'review', waiting: { kind: 'merge', ci_failed: ['test (ubuntu)', 'lint'] } });
    const w = decodeItemSummary(j).waiting!;
    expect(w).toEqual({ kind: 'merge', station: null, verdict: null, on: 'staff', ciFailed: ['test (ubuntu)', 'lint'] });
    expect(waitingLabel(w, true)).toBe('Waits for you to merge · CI failed again: test (ubuntu), lint');
    expect(waitingLabel(w, false)).toBe('Waiting for staff to merge · CI failed again: test (ubuntu), lint');
    // None failed: nothing is said, and an empty list is no list.
    const none = decodeItemSummary(summaryJson({ key: 'AC-8', state: 'review', waiting: { kind: 'merge', ci_failed: [] } })).waiting!;
    expect(none.ciFailed).toBeUndefined();
    expect(waitingLabel(none, true)).toBe('Waits for you to merge');
  });

  it("reads the board's merge and says it on the card", () => {
    const board = decodeItemSummary(
      summaryJson({
        key: 'AC-9',
        state: 'review',
        waiting: { kind: 'merge', board: { merges: true, because: 'GitHub says it can be merged' } },
      }),
    ).waiting!;
    expect(board.board).toEqual({ merges: true, because: 'GitHub says it can be merged', contractFiles: null });
    expect(waitingLabel(board, false)).toBe('The board merges this when GitHub says it can be merged');
    const staff = decodeItemSummary(
      summaryJson({
        key: 'AC-10',
        state: 'review',
        waiting: { kind: 'merge', board: { merges: false, because: 'touches 2 contract files', contract_files: 2 } },
      }),
    ).waiting!;
    expect(waitingLabel(staff, true)).toBe('Waits for you to merge');
    expect(boardMergeLabel(staff)).toBe('Waits for you: touches 2 contract files');
    expect(
      boardMergeLabel({ ...staff, board: { merges: false, because: 'a decision is open: answer it', contractFiles: null } }),
    ).toBe('Waits for you: a decision is open: answer it');
  });

  it("reads an error artifact's cause, none for other runs", () => {
    expect(decodeArtifact(specV3ArtifactJson()).cause).toBeNull();
    expect(decodeArtifact({ ...specV3ArtifactJson(), verdict: 'error', cause: 'time_budget' }).cause).toBe('time_budget');
  });
});
