import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { decodeEntry } from '../../api/models';
import { entryJson } from '../../test/fixtures';
import { budgetText, describeEntry, TimelineView } from './timeline';

afterEach(() => cleanup());

const say = (kind: string, data: Record<string, unknown>, actor = 'staff', name: string | null = 'Kim', names = {}) => {
  const d = describeEntry(decodeEntry(entryJson(1, kind, data, actor, name)), names);
  return [d.text, d.note ?? null];
};

describe('describeEntry', () => {
  it('says moves with their approvals, reasons, outcomes and what they follow', () => {
    expect(say('moved', { from: 'plan', to: 'spec', approved: { plan: 'a-1' } })).toEqual([
      'Kim moved it from Plan to Spec',
      'Approved the plan',
    ]);
    expect(say('moved', { from: 'test', to: 'build', reason: 'Still overflows' }, 'tester', 'Tom')).toEqual([
      'Tom moved it from Test to Build',
      'Reason: Still overflows',
    ]);
    expect(say('moved', { from: 'ship', to: 'close', outcome: 'done', follows: 'AC-3' }, 'system', null)).toEqual([
      'thrum moved it from Ship to Close',
      'Closed as done · It follows AC-3',
    ]);
    // History from an earlier version keeps its old state names.
    expect(say('moved', { from: 'in_progress', to: 'in_review' }, 'forge', null)[0]).toBe(
      'GitHub moved it from In progress to In review',
    );
  });

  it('says what a cap, an artifact and the forge did', () => {
    expect(say('cap_reached', { station: 'review', spent_usd_micros: 50000000, cap_usd_micros: 50000000 }, 'system', null)).toEqual([
      'Monthly cap reached: the review station did not run',
      'Spent $50.00 of $50.00 this month',
    ]);
    expect(say('artifact', { station: 'triage', verdict: 'needs_human' }, 'agent', 'triage')[0]).toBe(
      'Triage station: needs human',
    );
    expect(say('forge', { event: 'pull_request.merged', url: 'u', ignored: null, via: 'sync' }, 'forge', null)).toEqual([
      'GitHub: pull request merged',
      'Seen by the history sync',
    ]);
    expect(say('restarted', { column: 'review', because: 'new_commits', cancelled: ['review'] }, 'forge', null)).toEqual([
      'New commits on its pull request: the Review stations run again from the first',
      'Cancelled the review. It waits for the merge again once they pass.',
    ]);
    expect(say('restarted', { column: 'review', because: 'new_commits', cancelled: [] }, 'forge', null)[1]).toBe(
      'It waits for the merge again once they pass.',
    );
  });

  it('says who drives an item from their session, and answers given there', () => {
    expect(say('drive_started', { until: '2026-12-01T13:00:00Z' })).toEqual([
      'Kim drives it from their session',
      'No runner takes its jobs while the drive holds.',
    ]);
    expect(say('drive_released', { by: 'Kim' }, 'staff', 'Sam')[0]).toBe('Sam handed it back to the runners');
    expect(say('drive_lapsed', { by: 'Kim' }, 'system', null)[0]).toBe("Kim's drive lapsed");
    expect(
      say('decision_answered', { question: 'Q?', answer: 'Plan and spec', by: { name: 'Kim' }, in_session: true })[1],
    ).toBe('Answer: Plan and spec · In their session');
  });

  it('names projects it knows, and slugs it does not', () => {
    expect(say('project', { from: 'main', to: 'gym' }, 'staff', 'Kim', { main: 'Main' })[0]).toBe(
      'Kim moved it from Main to gym',
    );
  });

  it('says a move between spaces, internal named so', () => {
    expect(say('space', { from: null, to: 'Acme', reason: 'Acme reported it by mail' })).toEqual([
      'Kim moved it from internal to Acme',
      'Reason: Acme reported it by mail',
    ]);
    expect(say('space', { from: 'Acme', to: null })).toEqual(['Kim moved it from Acme to internal', null]);
  });

  it('says splits, waits and stacks', () => {
    expect(
      say('split', {
        parts: [
          { key: 'AC-1.1', repository: 'api' },
          { key: 'AC-1.2', repository: 'web' },
        ],
      }, 'agent', null),
    ).toEqual(['An agent split it into 2 parts', 'AC-1.1 api · AC-1.2 web']);
    expect(say('blocked', { by: 'AC-1.1', until: 'stack' })[0]).toBe(
      'Kim made its build wait for AC-1.1 until its build passes (a stack)',
    );
    expect(say('unblocked', { by: 'AC-1.1', reason: 'api#5 is merged' })).toEqual([
      'Kim dropped its wait for AC-1.1',
      'Reason: api#5 is merged',
    ]);
    // A plan or spec declares a wait: its station and its reason are said.
    expect(
      say('blocked', { by: 'AC-40', until: 'merged', station: 'plan', artifact_id: 'a-1', reason: 'It extends the hotel list endpoint.' }, 'agent', null),
    ).toEqual(['The plan station made its build wait for AC-40 until merged', 'Reason: It extends the hotel list endpoint.']);
    expect(say('unblocked', { by: 'AC-40', station: 'spec', reason: 'the spec no longer names it' }, 'agent', null)).toEqual([
      'The spec station dropped its wait for AC-40',
      'Reason: the spec no longer names it',
    ]);
    expect(say('wait_refused', { by: 'AC-99', until: 'merged', station: 'plan', why: 'no item AC-99 in this org' }, 'system', null)).toEqual([
      'The plan station said its build waits for AC-99; the board could not make it wait',
      'no item AC-99 in this org',
    ]);
    expect(say('retarget_failed', { url: 'u', by: 'AC-1.1', error: '422 Validation Failed' }, 'system', null)[1]).toBe(
      'GitHub said: 422 Validation Failed · Retarget it by hand.',
    );
  });

  it('says what the board did to spare staff a touch', () => {
    expect(say('moved', { from: 'plan', to: 'spec', plan: 'a-1', approve_plans: false }, 'system', null)).toEqual([
      'thrum moved it from Plan to Spec',
      'The plan passed; staff approve the spec only',
    ]);
    expect(say('marked_ready', { url: 'u' }, 'system', null)).toEqual([
      'The board marked its pull request ready for review',
      null,
    ]);
    expect(say('decisions_dropped', { reason: 'the item closed', decisions: [{}, {}] }, 'system', null)).toEqual([
      '2 open decisions were dropped',
      'Reason: the item closed',
    ]);
    expect(say('decisions_dropped', { reason: 'the item left test', decisions: [{}] }, 'system', null)[0]).toBe(
      'An open decision was dropped',
    );
    expect(say('merged_by_board', { url: 'u', head_sha: 'abc', why: 'it touches no contract file' }, 'system', null)).toEqual([
      'The board merged its pull request',
      'it touches no contract file',
    ]);
    expect(say('merge_refused', { url: 'u', head_sha: 'abc', reason: 'it is a draft' }, 'system', null)).toEqual([
      'The board could not merge its pull request; it waits for you',
      'Reason: it is a draft',
    ]);
    expect(say('already_ready', { urls: ['u'] }, 'system', null)).toEqual([
      'The build passed and its pull requests were ready for review already',
      'The board moved it to Review, as GitHub’s ready event would.',
    ]);
    expect(say('mark_ready_skipped', { url: 'u', reason: 'no GitHub token' }, 'system', null)).toEqual([
      'The board could not mark its pull request ready for review',
      'Reason: no GitHub token',
    ]);
    expect(say('mark_ready_failed', { url: 'u', error: 'Resource not accessible' }, 'system', null)[1]).toBe(
      'GitHub said: Resource not accessible · Mark it ready by hand.',
    );
    expect(say('forge', { event: 'pull_request.ready_for_review', url: 'u', ignored: null, via: 'board' }, 'forge', null)).toEqual([
      'GitHub: pull request ready for review',
      'The board marked it ready',
    ]);
  });

  it('says what work built elsewhere brought to Review', () => {
    const url = 'https://github.com/o/api/pull/12';
    expect(say('moved', { from: 'plan', to: 'review', reason: 'api#12', pull_requests: [url], drafts: [url] })).toEqual([
      'Kim moved it from Plan to Review',
      'Reason: api#12 · Its pull request is a draft: the check waits until ready for review',
    ]);
    expect(say('filed', { state: 'review', part_of: 'AC-1', number: 2, pull_request: url })).toEqual([
      'Kim filed this item in Review',
      `Built elsewhere: ${url}`,
    ]);
    expect(say('filed', { state: 'plan' })).toEqual(['Kim filed this item in Plan', null]);
  });

  it('says the thinking chain: an artifact asked, staff set or cleared', () => {
    expect(say('thinking', { station: 'build', model: 'sonnet', effort: 'medium', by: 'artifact', from: 'spec' }, 'agent', 'spec')[0]).toBe(
      'The spec asked the build for model sonnet and effort medium',
    );
    expect(say('thinking', { station: 'plan', model: 'opus', effort: null, by: 'staff' })[0]).toBe(
      'Kim chose model opus for the plan',
    );
    expect(say('thinking', { station: 'plan', model: null, effort: null, by: 'staff' })).toEqual([
      'Kim cleared their choice for the plan',
      "An earlier station's ask, else the workflow step, applies again.",
    ]);
  });

  it('says what the sort ran and set, and how sure it was', () => {
    expect(say('artifact', { station: 'sort', verdict: 'pass', summary: 'Sorted: type error.' }, 'system', null)).toEqual([
      'The sort: pass',
      'Sorted: type error.',
    ]);
    expect(
      say('labels', { added: ['error'], removed: [], by: 'sort', group: 'type', confidence: 0.95 }, 'system', null),
    ).toEqual(['The sort added error as labels', '95% sure']);
    expect(say('labels', { added: ['mod-payments'], removed: [], group: 'module' })).toEqual([
      'Kim added mod-payments as labels',
      "Answered the sort's module question",
    ]);
    expect(say('priority', { from: 'normal', to: 'high', by: 'sort', confidence: 0.9 }, 'system', null)).toEqual([
      'The sort set the priority from normal to high',
      '90% sure',
    ]);
    expect(
      say(
        'thinking',
        { station: 'plan', model: 'opus', effort: 'high', by: 'sort', complexity: 'involved', confidence: 0.8 },
        'system',
        null,
      ),
    ).toEqual(['The sort chose model opus and effort high for the plan', 'Complexity: involved · 80% sure']);
  });

  it('says what a station asked and what staff answered', () => {
    expect(say('decision_asked', { key: 'adr-number', question: 'Which ADR number?', blocking: true }, 'agent', 'build')).toEqual([
      'A station asked: “Which ADR number?”',
      'The station waits for the answer.',
    ]);
    expect(
      say('decision_asked', { key: 'scope', question: 'Keep the export?', blocking: false, station: 'plan' }, 'agent', 'plan'),
    ).toEqual(['The plan asked: “Keep the export?”', 'It is answered before approving.']);
    expect(
      say('decision_answered', { key: 'adr-number', question: 'Which ADR number?', answer: 'Take ADR-0040', by: { name: 'Sara' } }),
    ).toEqual(['Sara answered “Which ADR number?”', 'Answer: Take ADR-0040']);
    expect(say('decision_answered', { key: 'k', question: 'Q?', answer: 'Yes', by: 'Omar' })[0]).toBe('Omar answered “Q?”');
    expect(say('decision_answered', { key: 'k', question: 'Q?', answer: 'Yes', by: null })[0]).toBe('Kim answered “Q?”');
  });

  it('says a follow-up was filed', () => {
    expect(say('follow_up', { origin: 'AC-12', follow_up: 'AC-40', released_version: 'v1.5.0' })).toEqual([
      'Kim reported a problem with AC-12 after v1.5.0: AC-40',
      null,
    ]);
    expect(say('follow_up', { origin: 'AC-12', follow_up: 'AC-40', released_version: null })[0]).toBe(
      'Kim reported a problem with AC-12 since it shipped: AC-40',
    );
  });

  it('says what a duplicate ruling did', () => {
    expect(say('duplicate', { item: 'AC-9', original: 'AC-4', by: 'triage' }, 'system', null)).toEqual([
      'AC-9 was closed as a duplicate of AC-4',
      'Ruled by the triage',
    ]);
    expect(say('duplicate', { item: 'AC-9', original: 'AC-4', by: 'staff' })).toEqual([
      'AC-9 was closed as a duplicate of AC-4',
      'Ruled by Kim',
    ]);
    expect(say('duplicate_suspected', { item: 'AC-9', original: 'AC-4' }, 'agent', 'triage')).toEqual([
      'The triage suspects AC-9 duplicates AC-4',
      'Staff decide.',
    ]);
    expect(
      say('follow_up', { origin: 'AC-4', follow_up: 'AC-9', released_version: 'v1.5.0', possible_regression: true }, 'agent', 'triage'),
    ).toEqual(['AC-9 may be a regression of AC-4', 'Reported after v1.5.0']);
    expect(say('moved', { from: 'plan', to: 'close', outcome: 'wont_do', duplicate_of: 'AC-4' }, 'system', null)).toEqual([
      'thrum moved it from Plan to Close',
      "Closed as won't do · A duplicate of AC-4",
    ]);
  });

  it('says what happened to an epic', () => {
    expect(say('epic_added', { epic: 'AC-25', member: 'AC-4' })).toEqual(['Kim added AC-4 to the epic AC-25', null]);
    expect(say('epic_removed', { epic: 'AC-25', member: 'AC-4', reason: 'Out of scope' })).toEqual([
      'Kim took AC-4 out of the epic AC-25',
      'Reason: Out of scope',
    ]);
    expect(say('epic_closed', { reason: 'Acme went elsewhere' })).toEqual([
      "Kim closed the epic as won't do",
      'Reason: Acme went elsewhere',
    ]);
    expect(say('epic_reopened', {})).toEqual(['Kim reopened the epic', null]);
    expect(say('epic_reopened', { reason: 'Acme is back' })).toEqual(['Kim reopened the epic', 'Reason: Acme is back']);
    expect(say('epic_reopened', { because: 'member_reopened' }, 'system', null)).toEqual([
      'The epic reopened because a member reopened',
      null,
    ]);
    expect(say('epic_reopened', { because: 'member_added' }, 'staff', 'Kim')).toEqual([
      'The epic reopened because a member was added',
      null,
    ]);
  });

  it("says how the board ran a station again for its runner's trouble, and when it stopped", () => {
    expect(
      say('requeued', { station: 'build', cause: 'agent_sign_in', job_id: 'j-2', artifact_id: 'a-1', attempt: 1, of: 3 }, 'system', null),
    ).toEqual(['Its runner could not work: the board queued the build again (attempt 1 of 3)', 'Claude Code could not sign in']);
    expect(say('requeue_stopped', { station: 'review', cause: 'disk_full', artifact_id: 'a-4', times: 3 }, 'system', null)).toEqual([
      'The board stopped queuing the review again after 3 times: it waits for staff',
      "The runner's disk is full",
    ]);
  });

  it('says a budget the board or staff raised, in time or in dollars', () => {
    const raised = { station: 'build', artifact_id: 'a-1', job_id: 'j-2' };
    expect(say('budget_raised', { ...raised, cause: 'time_budget', from: 1800, to: 2700, by: 'board' }, 'system', null)).toEqual([
      'The build stopped at its time budget: the board runs it again with 45 min, from where it stopped',
      'Its budget was 30 min',
    ]);
    expect(say('budget_raised', { ...raised, cause: 'dollar_budget', from: 3_000_000, to: 4_500_000, by: 'staff' })).toEqual([
      "Kim raised the build's dollar budget to $4.50: it runs again from where it stopped",
      'Its budget was $3.00',
    ]);
    expect([budgetText('time_budget', 3600), budgetText('time_budget', 5400), budgetText('time_budget', 90)]).toEqual([
      '1 h',
      '1 h 30 min',
      '1 min 30 s',
    ]);
    expect([budgetText('dollar_budget', 12_345_000), budgetText('dollar_budget', null)]).toEqual(['$12.345', '?']);
  });

  it('says a CI rerun, a refused one and a second failure, linking the run', () => {
    const run = { url: 'https://github.com/o/r/pull/5', workflow: 'CI', run_url: 'https://github.com/o/r/actions/runs/9' };
    expect(say('ci_rerun', { ...run, head_sha: 'abc' }, 'system', null)).toEqual([
      'CI failed on its pull request: the board reran its failed jobs once',
      null,
    ]);
    expect(say('ci_rerun_failed', { ...run, error: 'Run is still in progress' }, 'system', null)).toEqual([
      'CI failed on its pull request; GitHub refused the board a rerun',
      'GitHub said: Run is still in progress',
    ]);
    expect(
      say('ci_failed', { ...run, jobs: ['test (ubuntu)', 'lint'], head_sha: 'abc', attempt: 2 }, 'system', null),
    ).toEqual(['CI failed again after the rerun', 'Failed: test (ubuntu), lint']);
    render(
      <TimelineView
        entries={[decodeEntry(entryJson(7, 'ci_failed', { ...run, jobs: ['lint'], head_sha: 'abc', attempt: 2 }))]}
        onOpenArtifact={() => {}}
      />,
    );
    expect(screen.getByRole('link')).toHaveAttribute('href', 'https://github.com/o/r/actions/runs/9');
  });

  it("says a sort's decision the board settled, and the label it set", () => {
    expect(
      say('decision_answered', { key: 'type', question: 'Which type?', answer: 'error', by: { name: null }, settled: true }, 'system', null),
    ).toEqual(['The board settled “Which type?”', 'Answer: error · Nobody answered in time: it took the recommended option']);
    expect(say('labels', { added: ['error'], removed: [], by: 'settled', group: 'type' }, 'system', null)).toEqual([
      'The board added error as labels',
      "Nobody answered the sort's type question in time",
    ]);
  });

  it('says a kind it does not know by its name', () => {
    expect(say('something_new', {})[0]).toBe('Something new');
  });
});
