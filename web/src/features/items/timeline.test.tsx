import { describe, expect, it } from 'vitest';
import { decodeEntry } from '../../api/models';
import { entryJson } from '../../test/fixtures';
import { describeEntry } from './timeline';

const say = (kind: string, data: Record<string, unknown>, actor = 'staff', name: string | null = 'Ali', names = {}) => {
  const d = describeEntry(decodeEntry(entryJson(1, kind, data, actor, name)), names);
  return [d.text, d.note ?? null];
};

describe('describeEntry', () => {
  it('says moves with their approvals, reasons, outcomes and what they follow', () => {
    expect(say('moved', { from: 'plan', to: 'spec', approved: { plan: 'a-1' } })).toEqual([
      'Ali moved it from Plan to Spec',
      'Approved the plan',
    ]);
    expect(say('moved', { from: 'test', to: 'build', reason: 'Still overflows' }, 'tester', 'Tom')).toEqual([
      'Tom moved it from Test to Build',
      'Reason: Still overflows',
    ]);
    expect(say('moved', { from: 'ship', to: 'close', outcome: 'done', follows: 'SB-3' }, 'system', null)).toEqual([
      'thrum moved it from Ship to Close',
      'Closed as done · It follows SB-3',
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
  });

  it('names projects it knows, and slugs it does not', () => {
    expect(say('project', { from: 'main', to: 'gym' }, 'staff', 'Ali', { main: 'Main' })[0]).toBe(
      'Ali moved it from Main to gym',
    );
  });

  it('says a move between spaces, internal named so', () => {
    expect(say('space', { from: null, to: 'Acme', reason: 'Acme reported it by mail' })).toEqual([
      'Ali moved it from internal to Acme',
      'Reason: Acme reported it by mail',
    ]);
    expect(say('space', { from: 'Acme', to: null })).toEqual(['Ali moved it from Acme to internal', null]);
  });

  it('says splits, waits and stacks', () => {
    expect(
      say('split', {
        parts: [
          { key: 'SB-1.1', repository: 'api' },
          { key: 'SB-1.2', repository: 'web' },
        ],
      }, 'agent', null),
    ).toEqual(['An agent split it into 2 parts', 'SB-1.1 api · SB-1.2 web']);
    expect(say('blocked', { by: 'SB-1.1', until: 'stack' })[0]).toBe(
      'Ali made its build wait for SB-1.1 until its build passes (a stack)',
    );
    expect(say('unblocked', { by: 'SB-1.1', reason: 'api#5 is merged' })).toEqual([
      'Ali dropped its wait for SB-1.1',
      'Reason: api#5 is merged',
    ]);
    expect(say('retarget_failed', { url: 'u', by: 'SB-1.1', error: '422 Validation Failed' }, 'system', null)[1]).toBe(
      'GitHub said: 422 Validation Failed · Retarget it by hand.',
    );
  });

  it('says the thinking chain: an artifact asked, staff set or cleared', () => {
    expect(say('thinking', { station: 'build', model: 'sonnet', effort: 'medium', by: 'artifact', from: 'spec' }, 'agent', 'spec')[0]).toBe(
      'The spec asked the build for model sonnet and effort medium',
    );
    expect(say('thinking', { station: 'plan', model: 'opus', effort: null, by: 'staff' })[0]).toBe(
      'Ali chose model opus for the plan',
    );
    expect(say('thinking', { station: 'plan', model: null, effort: null, by: 'staff' })).toEqual([
      'Ali cleared their choice for the plan',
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
      'Ali added mod-payments as labels',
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
    expect(say('decision_answered', { key: 'k', question: 'Q?', answer: 'Yes', by: null })[0]).toBe('Ali answered “Q?”');
  });

  it('says a follow-up was filed', () => {
    expect(say('follow_up', { origin: 'SB-12', follow_up: 'SB-40', released_version: 'v1.5.0' })).toEqual([
      'Ali reported a problem with SB-12 after v1.5.0: SB-40',
      null,
    ]);
    expect(say('follow_up', { origin: 'SB-12', follow_up: 'SB-40', released_version: null })[0]).toBe(
      'Ali reported a problem with SB-12 since it shipped: SB-40',
    );
  });

  it('says what a duplicate ruling did', () => {
    expect(say('duplicate', { item: 'SB-9', original: 'SB-4', by: 'triage' }, 'system', null)).toEqual([
      'SB-9 was closed as a duplicate of SB-4',
      'Ruled by the triage',
    ]);
    expect(say('duplicate', { item: 'SB-9', original: 'SB-4', by: 'staff' })).toEqual([
      'SB-9 was closed as a duplicate of SB-4',
      'Ruled by Ali',
    ]);
    expect(say('duplicate_suspected', { item: 'SB-9', original: 'SB-4' }, 'agent', 'triage')).toEqual([
      'The triage suspects SB-9 duplicates SB-4',
      'Staff decide.',
    ]);
    expect(
      say('follow_up', { origin: 'SB-4', follow_up: 'SB-9', released_version: 'v1.5.0', possible_regression: true }, 'agent', 'triage'),
    ).toEqual(['SB-9 may be a regression of SB-4', 'Reported after v1.5.0']);
    expect(say('moved', { from: 'plan', to: 'close', outcome: 'wont_do', duplicate_of: 'SB-4' }, 'system', null)).toEqual([
      'thrum moved it from Plan to Close',
      "Closed as won't do · A duplicate of SB-4",
    ]);
  });

  it('says what happened to an epic', () => {
    expect(say('epic_added', { epic: 'SB-25', member: 'SB-4' })).toEqual(['Ali added SB-4 to the epic SB-25', null]);
    expect(say('epic_removed', { epic: 'SB-25', member: 'SB-4', reason: 'Out of scope' })).toEqual([
      'Ali took SB-4 out of the epic SB-25',
      'Reason: Out of scope',
    ]);
    expect(say('epic_closed', { reason: 'Acme went elsewhere' })).toEqual([
      "Ali closed the epic as won't do",
      'Reason: Acme went elsewhere',
    ]);
    expect(say('epic_reopened', {})).toEqual(['Ali reopened the epic', null]);
    expect(say('epic_reopened', { reason: 'Acme is back' })).toEqual(['Ali reopened the epic', 'Reason: Acme is back']);
    expect(say('epic_reopened', { because: 'member_reopened' }, 'system', null)).toEqual([
      'The epic reopened because a member reopened',
      null,
    ]);
    expect(say('epic_reopened', { because: 'member_added' }, 'staff', 'Ali')).toEqual([
      'The epic reopened because a member was added',
      null,
    ]);
  });

  it('says a kind it does not know by its name', () => {
    expect(say('something_new', {})[0]).toBe('Something new');
  });
});
