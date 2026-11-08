// Decisions, staff only: what stations ask, with the choices they offer.
// The org's list (`#/decisions`) and an item's section share one card, which
// answers inline.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Ban,
  CircleCheck,
  ChevronRight,
  Hand,
  MessageCircleQuestionMark,
  RefreshCw,
  Star,
  UserCheck,
} from 'lucide-react';
import { useId, useState } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';
import {
  answerText,
  decisionStatuses,
  isOpenDecision,
  stationLabel,
  type Decision,
  type DecisionReply,
  type Item,
  type OrgDecision,
} from '../../api/models';
import { orgOf } from '../../shared/session';
import { formatAge, formatTime } from '../../shared/lib/format';
import { AccountMenu } from '../account/account';
import { Chip, EmptyState, IconButton, PageTitle, QueryView, Readable, Tag, TopBar } from '../../shared/ui/common';
import { Field } from '../../shared/ui/dialogs';
import { useBusy, useSession, useToast } from '../../shared/providers';
import { useOrgChanges } from '../../shared/ui/watch';

/** The query key of an org's decisions of one status; the nav badge reads `open`. */
export const decisionsKey = (orgKey: string, status = 'open') => ['decisions', orgKey, status];

/** The org's open decisions, for the nav badge; nothing for anyone but staff. */
export function useOpenDecisions(orgKey: string) {
  const session = useSession();
  return useQuery({
    queryKey: decisionsKey(orgKey),
    queryFn: () => session.request((api) => api.listDecisions(orgKey, 'open')),
    enabled: session.isStaff && session.isSignedIn,
  });
}

/**
 * Answers a decision; the item it returns replaces the one cached, and the org's
 * decisions and cards are read again. Says so when the answer reran the station.
 */
export function useAnswerDecision() {
  const session = useSession();
  const queries = useQueryClient();
  const toast = useToast();
  return async (itemKey: string, d: Decision, reply: DecisionReply): Promise<Item> => {
    const item = await session.request((api) => api.answerDecision(itemKey, d.id, reply));
    queries.setQueryData(['item', itemKey], item);
    const orgKey = orgOf(itemKey);
    void queries.invalidateQueries({ queryKey: ['decisions', orgKey] });
    void queries.invalidateQueries({ queryKey: ['items', orgKey] });
    const rerun = d.blocking && item.jobs.some((j) => j.station === d.station);
    toast(rerun ? `Answered. The ${stationLabel(d.station).toLowerCase()} runs again with your answer.` : 'Answered.');
    return item;
  };
}

const statusLabels: Record<string, string> = { open: 'Open', answered: 'Answered', dropped: 'Dropped' };

export function DecisionsScreen() {
  const session = useSession();
  const navigate = useNavigate();
  const queries = useQueryClient();
  const [params, setParams] = useSearchParams();
  const org = session.org!;
  const asked = params.get('status');
  const status = asked != null && (decisionStatuses as readonly string[]).includes(asked) ? asked : 'open';
  const ready = useOrgChanges(session, org.key, () => {
    void queries.invalidateQueries({ queryKey: ['decisions', org.key] });
  });
  const decisions = useQuery({
    queryKey: decisionsKey(org.key, status),
    queryFn: () => session.request((api) => api.listDecisions(org.key, status)),
    enabled: ready,
  });
  const { busy, run } = useBusy();
  const answer = useAnswerDecision();
  const setStatus = (s: string) => {
    const next = new URLSearchParams(params);
    if (s === 'open') next.delete('status');
    else next.set('status', s);
    setParams(next, { replace: true });
  };
  const open = (key: string) => navigate(`/items/${encodeURIComponent(key)}`);
  return (
    <div className="page">
      <TopBar
        title={<PageTitle title="Decisions" />}
        busy={busy}
        actions={
          <>
            <IconButton icon={RefreshCw} label="Refresh" onClick={() => void decisions.refetch()} />
            <AccountMenu />
          </>
        }
      />
      <div className="filters" data-testid="decisions.filters">
        {decisionStatuses.map((s) => (
          <Chip key={s} selected={status === s} onClick={() => setStatus(s)} testId={`decisions.status.${s}`}>
            {statusLabels[s]}
          </Chip>
        ))}
      </div>
      <div className="page-body">
        <Readable>
          <QueryView query={decisions}>
            {(list) =>
              list.length === 0 ? (
                <EmptyState
                  testId="decisions.empty"
                  icon={MessageCircleQuestionMark}
                  title={status === 'open' ? 'No open decisions' : `No ${status} decisions`}
                  text={
                    status === 'open'
                      ? 'When a station needs your choice, it asks here with its options.'
                      : undefined
                  }
                />
              ) : (
                <div className="stack" data-testid="decisions.list">
                  {list.map((d) => (
                    <DecisionCard
                      key={d.id}
                      decision={d}
                      item={d.item}
                      busy={busy}
                      onOpenItem={() => open(d.item.key)}
                      onAnswer={(reply) => run(() => answer(d.item.key, d, reply))}
                    />
                  ))}
                </div>
              )
            }
          </QueryView>
        </Readable>
      </div>
    </div>
  );
}

/**
 * An item's decisions: the open ones to answer, then the answered and dropped ones
 * in a collapsed history.
 */
export function ItemDecisions({
  decisions,
  busy,
  onAnswer,
}: {
  decisions: Decision[];
  busy: boolean;
  onAnswer: (d: Decision, reply: DecisionReply) => Promise<boolean>;
}) {
  const open = decisions.filter(isOpenDecision);
  const past = decisions.filter((d) => !isOpenDecision(d));
  return (
    <div className="stack">
      {open.map((d) => (
        <DecisionCard key={d.id} decision={d} busy={busy} onAnswer={(reply) => onAnswer(d, reply)} />
      ))}
      {past.length > 0 && (
        <details className="decision-history" data-testid="decisions.history">
          <summary>
            {past.length} earlier decision{past.length === 1 ? '' : 's'}
          </summary>
          <div className="stack tight">
            {past.map((d) => (
              <DecisionCard key={d.id} decision={d} busy={busy} />
            ))}
          </div>
        </details>
      )}
    </div>
  );
}

/** "Blocking" or "Answer before approving". */
function KindTag({ decision: d }: { decision: Decision }) {
  const station = stationLabel(d.station).toLowerCase();
  return d.blocking ? (
    <Tag tone="error" icon={Hand} title={`The ${station} waits for the answer`}>
      Blocking
    </Tag>
  ) : (
    <Tag tone="primary" icon={UserCheck} title={`Approving the ${station} waits for the answer`}>
      Answer before approving
    </Tag>
  );
}

/** One decision: what it asks and why, then the form (open) or the answer (history). */
export function DecisionCard({
  decision: d,
  item,
  busy,
  onAnswer,
  onOpenItem,
}: {
  decision: Decision;
  /** On the org's list: the item that asks it. */
  item?: OrgDecision['item'];
  busy: boolean;
  onAnswer?: (reply: DecisionReply) => Promise<boolean>;
  onOpenItem?: () => void;
}) {
  const open = isOpenDecision(d);
  return (
    <div className="card padded decision" data-testid={`decision.${d.id}`}>
      {item && (
        <button className="decision-item" onClick={onOpenItem} data-testid={`decision.${d.id}.item`}>
          <span className="mono small strong">{item.key}</span>
          <span className="ellipsis">{item.title}</span>
          <ChevronRight size={18} aria-hidden />
        </button>
      )}
      <div className="wrap tight">
        <Tag>{stationLabel(d.station)}</Tag>
        {open ? <KindTag decision={d} /> : d.status === 'dropped' ? (
          <Tag icon={Ban} tone="outline">
            Dropped
          </Tag>
        ) : (
          <Tag icon={CircleCheck} tone="verdict-pass">
            Answered
          </Tag>
        )}
        <span className="small muted" title={formatTime(d.askedAt)}>
          asked {formatAge(d.askedAt)}
        </span>
      </div>
      <h4 className="decision-question">{d.question}</h4>
      {d.why && <p className="small muted decision-why">{d.why}</p>}
      {open && onAnswer ? (
        <DecisionForm decision={d} busy={busy} onAnswer={onAnswer} />
      ) : (
        <AnswerView decision={d} />
      )}
    </div>
  );
}

function AnswerView({ decision: d }: { decision: Decision }) {
  const a = d.answer;
  if (d.status === 'dropped' && a == null) {
    return <p className="small muted">The station ran again before it was answered.</p>;
  }
  if (a == null) return null;
  return (
    <div className="decision-answer">
      <div>
        Answer: <strong>{answerText(d)}</strong>
        {a.choice == null && <span className="small muted"> (their own)</span>}
      </div>
      <div className="small muted">
        {[a.by ? `by ${a.by}` : null, formatTime(a.at)].filter(Boolean).join(' · ')}
      </div>
      {a.note && <div className="small">Note: {a.note}</div>}
    </div>
  );
}

/** The choices as radios (the recommended one chosen to start with), Other, a note and "Apply to future items". */
function DecisionForm({
  decision: d,
  busy,
  onAnswer,
}: {
  decision: Decision;
  busy: boolean;
  onAnswer: (reply: DecisionReply) => Promise<boolean>;
}) {
  const recommended = d.options.findIndex((o) => o.recommended);
  const [choice, setChoice] = useState<number | 'other' | null>(recommended >= 0 ? recommended : null);
  const [other, setOther] = useState('');
  const [note, setNote] = useState('');
  const [lesson, setLesson] = useState(false);
  const name = useId();
  const ready = choice === 'other' ? other.trim() !== '' : choice != null;
  const submit = () => {
    if (!ready) return;
    const reply: DecisionReply =
      choice === 'other' ? { other: other.trim(), note, lesson } : { choice: choice!, note, lesson };
    void onAnswer(reply);
  };
  return (
    <form
      className="decision-form"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <fieldset className="decision-options">
        <legend className="field-label">Choose</legend>
        {d.options.map((o, n) => (
          <label key={n} className={`decision-option${choice === n ? ' selected' : ''}`}>
            <input
              type="radio"
              name={name}
              checked={choice === n}
              onChange={() => setChoice(n)}
              data-testid={`decision.${d.id}.option.${n}`}
            />
            <span className="decision-option-text">
              <span className="wrap tight">
                <span>{o.label}</span>
                {o.recommended && (
                  <Tag tone="primary" icon={Star} testId={`decision.${d.id}.recommended`}>
                    Recommended
                  </Tag>
                )}
              </span>
              {o.effect && <span className="small muted">{o.effect}</span>}
            </span>
          </label>
        ))}
        {d.other && (
          <div className={`decision-option${choice === 'other' ? ' selected' : ''}`}>
            <input
              type="radio"
              name={name}
              checked={choice === 'other'}
              onChange={() => setChoice('other')}
              aria-label="Other"
            />
            <span className="decision-option-text field">
              <span>Other</span>
              <input
                type="text"
                value={other}
                placeholder="Your own answer"
                aria-label="Other answer"
                onFocus={() => setChoice('other')}
                onChange={(e) => {
                  setOther(e.target.value);
                  setChoice('other');
                }}
                data-testid={`decision.${d.id}.other`}
              />
            </span>
          </div>
        )}
      </fieldset>
      <Field
        label="Note (optional)"
        value={note}
        onChange={setNote}
        multiline
        rows={2}
        hint="Anything the station should know with your answer"
        testId={`decision.${d.id}.note`}
      />
      <label className="decision-lesson">
        <input
          type="checkbox"
          checked={lesson}
          onChange={(e) => setLesson(e.target.checked)}
          data-testid={`decision.${d.id}.lesson`}
        />
        <span>
          Apply to future items
          <span className="small muted">
            {' '}
            · proposes a lesson for the {stationLabel(d.station).toLowerCase()}, followed once accepted
          </span>
        </span>
      </label>
      <div className="wrap">
        <button type="submit" className="btn filled" disabled={busy || !ready} data-testid={`decision.${d.id}.answer`}>
          Answer
        </button>
        {!ready && choice === 'other' && <span className="small muted">Write your answer, or pick an option.</span>}
      </div>
    </form>
  );
}
