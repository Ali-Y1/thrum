// Review finding outcomes, staff only: the item page's list of what each review
// found and what became of it once its pull request ended, with staff's "wrong" override.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { ExternalLink, SearchCheck, Undo2, X } from 'lucide-react';
import { reviewFindingPlace, type ReviewFinding, type ReviewOutcome } from '../../api/models';
import { formatTime, pullRequestLabel } from '../../shared/lib/format';
import { Panel, Tag, type Tone } from '../../shared/ui/common';
import { FormDialog } from '../../shared/ui/dialogs';
import { useBusy, useDialog, useSession, useToast } from '../../shared/providers';

export const reviewFindingsKey = (itemKey: string) => ['review-findings', itemKey];

const outcomeTone: Record<ReviewOutcome, Tone> = {
  open: 'outline',
  fixed: 'verdict-pass',
  ignored: 'tertiary',
  dropped: 'muted',
  unknown: 'muted',
  wrong: 'error',
};

const severityTone = (severity: string): Tone =>
  severity === 'blocking' || severity === 'major' ? 'error' : severity === 'minor' ? 'tertiary' : 'muted';

const basisLabels: Record<string, string> = {
  window_changed: 'the lines around it changed',
  window_kept: 'the lines around it stayed',
  file_changed: 'the file changed',
  file_kept: 'the file stayed the same',
  file_gone: 'the file is gone',
  unreadable: 'the file could not be read',
  no_pull_request: 'no pull request found',
};

/** One review per group, in the board's order (newest first). */
function byReview(findings: ReviewFinding[]): ReviewFinding[][] {
  const groups = new Map<string, ReviewFinding[]>();
  for (const f of findings) groups.set(f.artifactId, [...(groups.get(f.artifactId) ?? []), f]);
  return [...groups.values()];
}

export function ItemReviewFindings({ itemKey }: { itemKey: string }) {
  const session = useSession();
  const findings = useQuery({
    queryKey: reviewFindingsKey(itemKey),
    queryFn: () => session.request((api) => api.reviewFindings(itemKey)),
    enabled: session.isStaff,
    retry: false,
  });
  const list = findings.data;
  if (!session.isStaff || !list || list.length === 0) return null;
  return (
    <Panel title="Review findings" icon={SearchCheck} count={list.length} testId="item.reviewFindings">
      <div className="stack">
        {byReview(list).map((group) => {
          const first = group[0];
          return (
            <div key={first.artifactId} className="stack tight" data-testid={`reviewFindings.round.${first.round}`}>
              <h4 className="map-subhead">
                Review {first.round}
                {first.item !== itemKey ? ` of ${first.item}` : ''}, {formatTime(first.reviewedAt)}
                {first.pullUrl && (
                  <>
                    {' · '}
                    <a href={first.pullUrl} target="_blank" rel="noreferrer" className="small">
                      {pullRequestLabel(first.pullUrl)} <ExternalLink size={12} aria-hidden />
                    </a>
                    {first.pullEnd ? ` ${first.pullEnd}` : ''}
                  </>
                )}
              </h4>
              <ul className="plain review-findings">
                {group.map((f) => (
                  <ReviewFindingRow key={f.id} finding={f} itemKey={itemKey} />
                ))}
              </ul>
            </div>
          );
        })}
      </div>
    </Panel>
  );
}

function ReviewFindingRow({ finding: f, itemKey }: { finding: ReviewFinding; itemKey: string }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const toast = useToast();
  const { busy, run } = useBusy();
  const decide = (call: () => Promise<ReviewFinding>, said: string) =>
    run(async () => {
      await call();
      await queries.invalidateQueries({ queryKey: reviewFindingsKey(itemKey) });
      toast(said);
    });
  const markWrong = async () => {
    const values = await dialog<Record<string, string>>((close) => (
      <FormDialog
        title="Mark the finding wrong"
        submitLabel="Mark wrong"
        fields={[
          {
            name: 'reason',
            label: 'Reason (optional)',
            validator: (v) => (v.length > 1000 ? 'At most 1,000 characters.' : null),
          },
        ]}
        close={close}
      />
    ));
    if (!values) return;
    await decide(() => session.request((api) => api.markReviewFindingWrong(f.id, values['reason'])), 'Marked wrong.');
  };
  const restore = () => decide(() => session.request((api) => api.restoreReviewFinding(f.id)), 'Restored.');
  const id = `reviewFindings.${f.id}`;
  return (
    <li className="review-finding" data-testid={id}>
      <div className="wrap tight">
        <Tag tone={severityTone(f.severity)} filled={f.severity === 'blocking'}>
          {f.severity}
        </Tag>
        <span className="mono small">{reviewFindingPlace(f)}</span>
        <span className="spacer" />
        <Tag tone={outcomeTone[f.outcome]} testId={`${id}.outcome`}>
          {f.outcome}
        </Tag>
      </div>
      <p className="small">
        {f.problem}
        {f.fix.trim() && <span className="muted"> Fix: {f.fix}</span>}
      </p>
      {f.basis && (
        <span className="small muted" data-testid={`${id}.basis`}>
          {f.outcome === 'wrong' && f.computed ? `The board said ${f.computed}: ` : ''}
          {basisLabels[f.basis] ?? f.basis}
        </span>
      )}
      {f.outcome === 'wrong' && (
        <span className="small" data-testid={`${id}.wrong`}>
          wrong — by {f.wrongBy ?? 'staff'}
          {f.wrongAt ? `, ${formatTime(f.wrongAt)}` : ''}
          {f.wrongReason ? `: ${f.wrongReason}` : ''}
        </span>
      )}
      <div className="wrap">
        {f.outcome === 'wrong' ? (
          <button className="btn text compact" disabled={busy} onClick={() => void restore()} data-testid={`${id}.restore`}>
            <Undo2 size={16} aria-hidden /> Restore
          </button>
        ) : (
          <button className="btn text compact" disabled={busy} onClick={() => void markWrong()} data-testid={`${id}.markWrong`}>
            <X size={16} aria-hidden /> Mark wrong
          </button>
        )}
      </div>
    </li>
  );
}
