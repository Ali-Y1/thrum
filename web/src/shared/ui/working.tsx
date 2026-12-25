import { Clock } from 'lucide-react';
import type { ReactNode } from 'react';
import { isRunning, stationLabel, type OpenJob } from '../../api/models';
import { Spinner } from './common';

/** What a station does, in a word or two for a row: `building`, `review queued`. */
export function workingShort(job: OpenJob): string {
  if (!isRunning(job)) return `${stationLabel(job.station).toLowerCase()} queued`;
  return (
    {
      triage: 'triaging',
      plan: 'planning',
      spec: 'specifying',
      build: 'building',
      check: 'checking',
      review: 'reviewing',
      verify: 'verifying',
      release: 'releasing',
      close: 'closing',
    }[job.station] ?? 'working'
  );
}

/**
 * What a station does while it runs, for the card. A queued job of an item driven from a
 * person's session waits for that session, not for a runner.
 */
export function workingText(job: OpenJob, drivenBy: string | null = null): string {
  if (!isRunning(job)) {
    return `${stationLabel(job.station)} · waiting for ${drivenBy == null ? 'a runner' : `${drivenBy}'s session`}`;
  }
  const doing =
    {
      triage: 'talking with the reporter',
      plan: 'writing the plan',
      spec: 'writing the spec',
      build: 'building',
      check: 'checking',
      review: 'reviewing',
      verify: 'verifying on stage',
      release: 'writing the release note',
      close: 'writing the reason',
    }[job.station] ?? 'working';
  const where = job.by == null ? '' : job.claimed ? ` · ${job.by}'s Claude Code` : ` · ${job.by}`;
  return `${stationLabel(job.station)} · ${doing}${where}`;
}

/** A spinner (or a clock while it waits) and what the station is doing. */
export function WorkingLine({
  job,
  drivenBy = null,
  testId,
}: {
  job: OpenJob;
  /** The person whose session drives the item, if one does. */
  drivenBy?: string | null;
  testId?: string;
}) {
  const running = isRunning(job);
  return (
    <div className={`working-line${running ? ' running' : ''}`} data-testid={testId}>
      {running ? <Spinner size={12} /> : <Clock size={14} aria-hidden />}
      <span className="ellipsis">{workingText(job, drivenBy)}</span>
    </div>
  );
}

/**
 * A soft light around a card whose item has a station running: it pulses while the
 * station works, and is a steady thin outline while it waits for a runner.
 */
export function WorkingLight({ job, children }: { job: OpenJob | null; children: ReactNode }) {
  if (!job) return <>{children}</>;
  return <div className={isRunning(job) ? 'working-light running' : 'working-light queued'}>{children}</div>;
}
