// Staff, above the board: what the board needs from them that belongs to no item.
// One line per runner that reported it cannot work, with what fixes it, and one line for the
// queued jobs that no online, healthy, unpaused runner with their labels may take. Nothing
// when there is neither.

import { useQuery } from '@tanstack/react-query';
import { Hand } from 'lucide-react';
import { Fragment, type ReactNode } from 'react';
import { Link } from 'react-router-dom';
import {
  attentionEmpty,
  causeLabel,
  stationLabel,
  strandedLabel,
  type Attention,
  type Runner,
  type StrandedJob,
} from '../../api/models';
import { formatAge, formatTime } from '../../shared/lib/format';
import { useSession } from '../../shared/providers';

/** The query key of an org's attention; the board reads it again with its cards. */
export const attentionKey = (orgKey: string) => ['attention', orgKey];

/** Staff only: never asked for anyone else (403). [ready]: once the board's change count is read. */
export function useAttention(orgKey: string, ready: boolean) {
  const session = useSession();
  return useQuery({
    queryKey: attentionKey(orgKey),
    queryFn: () => session.request((api) => api.getAttention(orgKey)),
    enabled: session.isStaff && ready,
  });
}

/** How many stranded jobs a line names; the rest are counted. */
const shownJobs = 8;

/** The notice, or nothing while the board needs nothing. */
export function AttentionNotice({ attention }: { attention: Attention | undefined }) {
  if (attention == null || attentionEmpty(attention)) return null;
  return (
    <div className="callout warning attention" role="status" data-testid="attention">
      <Hand size={18} aria-hidden />
      <span className="callout-text">
        <span className="strong">Needs you</span>
        {attention.runners.map((r) => (
          <RunnerLine key={r.id} runner={r} />
        ))}
        {attention.waiting.length > 0 && <StrandedLine jobs={attention.waiting} />}
      </span>
    </div>
  );
}

function RunnerLine({ runner: r }: { runner: Runner }) {
  const h = r.health;
  if (h == null) return null;
  return (
    <span className="attention-line" title={h.detail ?? undefined} data-testid={`attention.runner.${r.id}`}>
      <span>
        Runner <span className="strong">{r.name}</span> cannot work: {causeLabel(h.cause)}
        {h.since && (
          <span className="muted" title={formatTime(h.since)}>
            {' '}
            · since {formatAge(h.since)}
          </span>
        )}
      </span>
      {h.fix && (
        <span className="small">
          <FixText text={h.fix} />
        </span>
      )}
    </span>
  );
}

function StrandedLine({ jobs }: { jobs: StrandedJob[] }) {
  const shown = jobs.slice(0, shownJobs);
  const more = jobs.length - shown.length;
  // Grouped by why, in the order the board lists them (oldest first).
  const groups = new Map<string, StrandedJob[]>();
  for (const j of shown) groups.set(j.why, [...(groups.get(j.why) ?? []), j]);
  const n = jobs.length;
  return (
    <span className="attention-line" data-testid="attention.waiting">
      <span>
        {n} job{n === 1 ? ' waits' : 's wait'} with no runner that may take {n === 1 ? 'it' : 'them'}:{' '}
        {[...groups.entries()].map(([why, list], g) => (
          <Fragment key={why}>
            {g > 0 && '; '}
            {list.map((j, i) => (
              <Fragment key={`${j.item.key}.${j.station}.${i}`}>
                {i > 0 && ', '}
                <Link
                  to={`/items/${encodeURIComponent(j.item.key)}`}
                  className="mono"
                  title={strandedTitle(j)}
                  data-testid={`attention.job.${j.item.key}`}
                >
                  {j.item.key}
                </Link>{' '}
                {stationLabel(j.station).toLowerCase()}
              </Fragment>
            ))}{' '}
            <span className="muted">({strandedLabel(why, list.length)})</span>
          </Fragment>
        ))}
        {more > 0 && `; and ${more} more`}
      </span>
    </span>
  );
}

/** A job's item, labels, runners and age, for its link's tooltip. */
function strandedTitle(j: StrandedJob): string {
  return [
    j.item.title,
    j.labels.length > 0 ? `labels ${j.labels.join(', ')}` : null,
    j.runners.length > 0 ? `runners ${j.runners.join(', ')}` : null,
    `queued ${formatAge(j.queuedAt)}`,
  ]
    .filter(Boolean)
    .join(' · ');
}

/** What fixes a runner, its `backticked` parts as code: it names commands. */
export function FixText({ text }: { text: string }): ReactNode {
  const parts = text.split('`');
  return parts.map((p, i) =>
    i % 2 === 1 && i < parts.length - 1 ? (
      <code key={i} className="mono fix-code">
        {p}
      </code>
    ) : (
      <Fragment key={i}>{i % 2 === 1 ? `\`${p}` : p}</Fragment>
    ),
  );
}
