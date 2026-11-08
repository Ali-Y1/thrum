// ---- Life cycle names -------------------------------------------------------

/** The board's columns, in order. */
export const lifecycleStates = ['plan', 'spec', 'build', 'review', 'test', 'ship', 'close'] as const;

export const itemKinds = ['bug', 'feature', 'task'] as const;

/** The kinds staff may file: an epic groups a project's items under one goal. */
export const staffItemKinds = [...itemKinds, 'epic'] as const;

/** Claude Code's effort levels, lowest first. */
export const effortLevels = ['low', 'medium', 'high', 'xhigh', 'max'] as const;

/** The models offered for a station; a full model name works too. */
export const modelChoices = ['opus', 'sonnet', 'haiku', 'fable'] as const;

export const roles = ['reporter', 'tester', 'staff'] as const;

/** The station kinds, in life-cycle order. */
export const stationKinds = [
  'triage',
  'plan',
  'spec',
  'build',
  'check',
  'review',
  'verify',
  'release',
  'close',
] as const;

/** `in_progress` → `In progress`. */
export function humanize(name: string): string {
  if (!name) return name;
  const spaced = name.replaceAll('_', ' ');
  return spaced[0].toUpperCase() + spaced.slice(1);
}

const stateLabels: Record<string, string> = {
  plan: 'Plan',
  spec: 'Spec',
  build: 'Build',
  review: 'Review',
  test: 'Test',
  ship: 'Ship',
  close: 'Close',
  // The states in earlier versions still label the timeline's history.
  submitted: 'Submitted',
  needs_info: 'Needs info',
  validated: 'Validated',
  accepted: 'Accepted',
  specified: 'Specified',
  in_progress: 'In progress',
  in_review: 'In review',
  on_stage: 'On stage',
  verified: 'Verified',
  failed: 'Failed',
  released: 'Released',
  closed: 'Closed',
};

/** A column's name. */
export const stateLabel = (state: string): string => stateLabels[state] ?? humanize(state);

/** How a closed item ended: `done` or `wont_do`. */
export const outcomeLabel = (outcome: string): string =>
  outcome === 'done' ? 'Done' : outcome === 'wont_do' ? "Won't do" : humanize(outcome);

export const stationLabel = (station: string): string => humanize(station);

export const verdictLabel = (verdict: string): string =>
  verdict === 'needs_human' ? 'needs human' : verdict.replaceAll('_', ' ');
