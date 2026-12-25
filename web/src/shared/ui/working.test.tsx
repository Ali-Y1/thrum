import { describe, expect, it } from 'vitest';
import type { OpenJob } from '../../api/models';
import { workingText } from './working';

const job = (over: Partial<OpenJob>): OpenJob => ({
  station: 'plan',
  status: 'queued',
  createdAt: new Date('2026-12-01T09:00:00Z'),
  by: null,
  claimed: false,
  ...over,
});

describe('workingText', () => {
  it('says a queued job waits for a runner, or for the session that drives the item', () => {
    expect(workingText(job({}))).toBe('Plan · waiting for a runner');
    expect(workingText(job({}), 'Kim')).toBe("Plan · waiting for Kim's session");
  });

  it('says who runs a leased job, whatever drives the item', () => {
    const leased = job({ status: 'leased', by: 'Kim', claimed: true });
    expect(workingText(leased, 'Kim')).toBe("Plan · writing the plan · Kim's Claude Code");
  });
});
