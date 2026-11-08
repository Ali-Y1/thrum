// How the board finds related items by meaning for this org: whether it embeds,
// the model and similarity floor, how many items hold a current vector, and why the calls fail
// when they do. Below, the tuning: a run judges candidates with a model, scores every
// setting and proposes the best; staff accept or reject it. Staff only; the embedding settings
// themselves live on the board's host.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Info, Check, Sparkles, X } from 'lucide-react';
import { tuningF1, type RelatedTuning, type TuningScore } from '../../api/models';
import { formatTime, formatUsd } from '../../shared/lib/format';
import { QueryView, Readable, Panel, Tag,
  Fold,
} from '../../shared/ui/common';
import { useBusy, useSession, useToast } from '../../shared/providers';

export function SearchTab({ orgKey }: { orgKey: string }) {
  const session = useSession();
  const status = useQuery({
    queryKey: ['embeddings', orgKey],
    queryFn: () => session.request((api) => api.getEmbeddings(orgKey)),
  });
  return (
    <QueryView query={status}>
      {(s) => (
        <Readable>
          <Panel
            title="Related items by meaning"
            testId="search.status"
            trailing={
              <Tag tone={!s.on ? 'muted' : s.failing ? 'error' : 'primary'} testId="search.state">
                {!s.on ? 'Off' : s.failing ? 'Failing' : 'On'}
              </Tag>
            }
          >
            {s.on ? (
              <p data-testid="search.summary">
                {s.embedded} of {s.items} items embedded with {s.model}. Items count as related from a
                similarity of {s.minSimilarity.toFixed(2)}.
              </p>
            ) : (
              <p className="muted" data-testid="search.summary">
                The board finds related items by words only. Set THRUM_EMBEDDINGS_URL and
                THRUM_EMBEDDINGS_MODEL on the board&apos;s host to find them by meaning.
              </p>
            )}
            {s.failing && (
              <p data-testid="search.failing">
                Failing since {formatTime(s.failing.since)}: {s.failing.cause}
                {s.pausedUntil && <> · next try after {formatTime(s.pausedUntil)}</>}
              </p>
            )}
          </Panel>
          <RelatedTuningSection orgKey={orgKey} />
        </Readable>
      )}
    </QueryView>
  );
}

const two = (n: number | null) => (n == null ? '–' : n.toFixed(2));
const identifiers = (first: boolean) => (first ? 'shared identifiers first' : 'shared identifiers not first');

const STATUS_TEXT: Record<RelatedTuning['status'], string> = {
  running: 'running',
  proposed: 'proposed',
  no_better: 'no better setting',
  failed: 'failed',
  accepted: 'accepted',
  rejected: 'rejected',
  stale: 'stale',
};

function RelatedTuningSection({ orgKey }: { orgKey: string }) {
  const session = useSession();
  const queries = useQueryClient();
  const toast = useToast();
  const { busy, run } = useBusy();
  const key = ['related-tuning', orgKey];
  const view = useQuery({
    queryKey: key,
    queryFn: () => session.request((api) => api.getRelatedTuning(orgKey)),
    // Follow a run while it goes; nothing to poll otherwise.
    refetchInterval: (q) => (q.state.data?.tunings.some((t) => t.status === 'running') ? 2000 : false),
  });
  const refresh = async () => {
    await queries.invalidateQueries({ queryKey: key });
    await queries.invalidateQueries({ queryKey: ['embeddings', orgKey] });
  };
  const start = () =>
    run(async () => {
      await session.request((api) => api.startRelatedTuning(orgKey));
      toast('Tuning started; its progress shows here.');
      await refresh();
    });
  const decide = (t: RelatedTuning, status: 'accepted' | 'rejected') =>
    run(async () => {
      await session.request((api) => api.decideRelatedTuning(orgKey, t.id, status));
      await refresh();
    });
  return (
    <QueryView query={view}>
      {(v) => {
        const running = v.tunings.find((t) => t.status === 'running');
        const open = v.tunings.find((t) => t.status === 'proposed');
        const past = v.tunings.filter((t) => t !== running && t !== open);
        return (
          <Panel
            title="Tuning"
            testId="search.tuning"
            trailing={
              <button
                className="btn tonal compact"
                disabled={busy || !v.embeddings || running != null}
                title={v.embeddings ? undefined : 'Tuning needs embeddings: set them on the board\'s host first.'}
                onClick={() => void start()}
                data-testid="search.tune"
              >
                <Sparkles size={18} aria-hidden /> Tune now
              </button>
            }
          >
            <Fold label="How tuning works" icon={Info} plain>
              <p className="muted small">
                Related items tune themselves. Every week, once enough items changed, a runner that takes board tasks
                judges which candidates of recent items are related, and the board scores every floor on those judgements. A
                better setting waits for you here; nothing changes until you accept it.
              </p>
            </Fold>
            <p data-testid="search.setting">
              Now: floor {v.setting.minSimilarity.toFixed(2)}, {identifiers(v.setting.identifiersFirst)}
              {v.setting.tuned ? ' (tuned)' : " (the board's default)"}.
            </p>
            {running && <Running t={running} />}
            {open && <Proposal t={open} busy={busy} onDecide={decide} />}
            {past.length > 0 && (
              <ul className="plain" data-testid="search.tunings">
                {past.map((t) => (
                  <li key={t.id} className="muted">
                    {formatTime(t.startedAt)} · {STATUS_TEXT[t.status]}
                    {t.minSimilarity != null && ` · floor ${t.minSimilarity.toFixed(2)}`}
                    {t.decidedBy ? ` by ${t.decidedBy}` : ''}
                    {t.cause ? `: ${t.cause}` : ''}
                    {t.costUsdMicros > 0 && ` · ${formatUsd(t.costUsdMicros)}`}
                  </li>
                ))}
              </ul>
            )}
          </Panel>
        );
      }}
    </QueryView>
  );
}

function Running({ t }: { t: RelatedTuning }) {
  const text =
    t.toJudge === 0
      ? 'Picking the items to judge…'
      : t.judge === 'queued'
        ? 'Waiting for a runner to judge the items…'
        : t.judged < t.toJudge
          ? `Judging items on a runner: ${t.judged} of ${t.toJudge}`
          : 'Scoring every setting…';
  return (
    <div className="stack tight" data-testid="search.running">
      <progress className="tuning-progress" max={Math.max(t.toJudge, 1)} value={t.judged} aria-label="Tuning progress" />
      <p className="small">
        {text} · started {formatTime(t.startedAt)}
        {t.costUsdMicros > 0 && ` · ${formatUsd(t.costUsdMicros)} so far`}
      </p>
    </div>
  );
}

function Scores({ base, best }: { base: TuningScore | null; best: TuningScore | null }) {
  return (
    <p className="small" data-testid="search.proposal.scores">
      Balance of right and found {two(tuningF1(base))} → {two(tuningF1(best))} (right among those given{' '}
      {two(base?.rightAmongGiven ?? null)} → {two(best?.rightAmongGiven ?? null)}, found {two(base?.foundShare ?? null)} →{' '}
      {two(best?.foundShare ?? null)})
    </p>
  );
}

function Proposal({
  t,
  busy,
  onDecide,
}: {
  t: RelatedTuning;
  busy: boolean;
  onDecide: (t: RelatedTuning, status: 'accepted' | 'rejected') => unknown;
}) {
  return (
    <div className="card padded stack tight" data-testid="search.proposal">
      <p>
        <strong>
          Floor {two(t.minSimilarity)} (now {t.baseMinSimilarity.toFixed(2)}),{' '}
          {identifiers(t.identifiersFirst ?? t.baseIdentifiers)}
          {t.identifiersFirst !== t.baseIdentifiers ? ' (changed)' : ''}
        </strong>
      </p>
      <Scores base={t.base} best={t.best} />
      <p className="small muted">
        Proposed {formatTime(t.finishedAt ?? t.startedAt)} after judging {t.judged} items · {formatUsd(t.costUsdMicros)}
      </p>
      <div className="wrap">
        <button
          className="btn filled"
          disabled={busy}
          onClick={() => void onDecide(t, 'accepted')}
          data-testid="search.proposal.accept"
        >
          <Check size={18} aria-hidden /> Accept
        </button>
        <button
          className="btn outlined"
          disabled={busy}
          onClick={() => void onDecide(t, 'rejected')}
          data-testid="search.proposal.reject"
        >
          <X size={18} aria-hidden /> Reject
        </button>
      </div>
    </div>
  );
}
