// Decisions, staff only: what stations ask, with the choices they offer.
// The org's list (`#/decisions`) and an item's section share one card, which
// answers inline. The sort's label decisions the board settles by
// itself are listed apart from the ones staff must answer, each saying when.
// The ones staff must answer stand under their item on the org's list, and an item's
// recommended options can be taken together, after the list of them is confirmed.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ArrowRight,
  Ban,
  CheckCheck,
  CircleCheck,
  ChevronRight,
  Clock,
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
  awaitsStaff,
  decisionsByItem,
  decisionStatuses,
  isOpenDecision,
  recommendedAnswers,
  settlesItself,
  stationLabel,
  type Decision,
  type DecisionReply,
  type Item,
  type OrgDecision,
  type RecommendedAnswer,
} from '../../api/models';
import { orgOf } from '../../shared/session';
import { formatAge, formatTime } from '../../shared/lib/format';
import { AccountMenu } from '../account/account';
import { Chip, EmptyState, IconButton, PageTitle, QueryView, Readable, Section, Tag, TopBar } from '../../shared/ui/common';
import { DialogShell, Field } from '../../shared/ui/dialogs';
import { useBusy, useDialog, useSession, useToast } from '../../shared/providers';
import { useOrgChanges } from '../../shared/ui/watch';

/** The query key of an org's decisions of one status; the nav badge reads `open`. */
export const decisionsKey = (orgKey: string, status = 'open') => ['decisions', orgKey, status];

/**
 * The org's open decisions, for the nav badge; nothing for anyone but staff. The badge counts
 * those staff must answer (`awaitsStaff`), not the ones the board settles.
 */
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

const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`;

/**
 * Takes the recommended option of every open decision among an item's [decisions] that has
 * one. It first shows the list, each question → its option with the option's effect, and
 * answers nothing unless the person confirms; then it sends the ordinary answer, one per
 * decision, as that person. [run] is the page's busy runner: it shows a refusal, and the
 * answers given before it stand. Resolves true when everything asked for was answered.
 */
export function useTakeRecommended(run: (call: () => Promise<unknown>) => Promise<boolean>) {
  const session = useSession();
  const queries = useQueryClient();
  const toast = useToast();
  const dialog = useDialog();
  return async (itemKey: string, decisions: Decision[]): Promise<boolean> => {
    const answers = recommendedAnswers(decisions);
    if (answers.length === 0) return false;
    const left = decisions.filter(isOpenDecision).length - answers.length;
    const ok = await dialog<boolean>((close) => (
      <TakeRecommendedDialog itemKey={itemKey} answers={answers} left={left} close={close} />
    ));
    if (!ok) return false;
    return run(async () => {
      let item: Item | null = null;
      let taken = 0;
      const reruns = new Set<string>();
      try {
        for (const a of answers) {
          // An earlier answer may have run the station again, which drops its open decisions.
          if (item && !item.decisions.some((d) => d.id === a.decision.id && isOpenDecision(d))) continue;
          item = await session.request((api) => api.answerDecision(itemKey, a.decision.id, { choice: a.choice }));
          taken++;
          if (a.decision.blocking && item.jobs.some((j) => j.station === a.decision.station)) reruns.add(a.decision.station);
        }
      } finally {
        // Whatever was answered stands, a refusal half way included: show it.
        if (item) queries.setQueryData(['item', itemKey], item);
        const orgKey = orgOf(itemKey);
        void queries.invalidateQueries({ queryKey: ['decisions', orgKey] });
        void queries.invalidateQueries({ queryKey: ['items', orgKey] });
      }
      const gone = answers.length - taken;
      toast(
        [
          `Answered ${plural(taken, 'decision')} with the recommended option.`,
          gone > 0 ? `${plural(gone, 'decision')} ${gone === 1 ? 'was' : 'were'} no longer open.` : null,
          ...[...reruns].map((s) => `The ${stationLabel(s).toLowerCase()} runs again with your answers.`),
        ]
          .filter(Boolean)
          .join(' '),
      );
    });
  };
}

/** What "Take the recommended" would answer: each question → its option and the option's effect. Closes with true on a yes. */
export function TakeRecommendedDialog({
  itemKey,
  answers,
  left,
  close,
}: {
  itemKey: string;
  answers: RecommendedAnswer[];
  /** The item's open decisions with no recommended option: they stay open. */
  left: number;
  close: (value?: boolean) => void;
}) {
  const n = answers.length;
  return (
    <DialogShell
      title={`Take the recommended option of ${plural(n, 'decision')}?`}
      width={560}
      onSubmit={() => close(true)}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close(false)}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="takeRecommended.confirm">
            Take {n === 1 ? 'it' : `all ${n}`}
          </button>
        </>
      }
    >
      <p className="muted small">
        {itemKey}: each is answered as you, as if you had chosen it on its card. Nothing is answered until you confirm.
      </p>
      <ol className="take-list" data-testid="takeRecommended.list">
        {answers.map((a) => (
          <li key={a.decision.id} data-testid={`takeRecommended.${a.decision.id}`}>
            <span>{a.decision.question}</span>
            <span className="take-option">
              <ArrowRight size={15} aria-hidden />
              <strong>{a.option.label}</strong>
            </span>
            {a.option.effect && <span className="small muted">{a.option.effect}</span>}
          </li>
        ))}
      </ol>
      {left > 0 && (
        <p className="small" data-testid="takeRecommended.left">
          {plural(left, 'decision')} with no recommended option {left === 1 ? 'stays' : 'stay'} open for you to choose.
        </p>
      )}
    </DialogShell>
  );
}

/** "Take the recommended (N)": nothing when no open decision among [decisions] has a recommended option. */
export function TakeRecommendedButton({
  decisions,
  busy,
  onTake,
  testId,
}: {
  decisions: Decision[];
  busy: boolean;
  onTake: () => void;
  testId: string;
}) {
  const n = recommendedAnswers(decisions).length;
  if (n === 0) return null;
  return (
    <button
      type="button"
      className="btn tonal compact"
      disabled={busy}
      onClick={onTake}
      title="Shows the list first; nothing is answered until you confirm"
      data-testid={testId}
    >
      <CheckCheck size={16} aria-hidden /> Take the recommended ({n})
    </button>
  );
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
  const take = useTakeRecommended(run);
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
            {(list) => {
              if (list.length === 0) {
                return (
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
                );
              }
              const card = (d: OrgDecision) => (
                <DecisionCard
                  key={d.id}
                  decision={d}
                  item={d.item}
                  busy={busy}
                  onOpenItem={() => open(d.item.key)}
                  onAnswer={(reply) => run(() => answer(d.item.key, d, reply))}
                />
              );
              // Open: the ones staff must answer first, then those the board settles.
              const yours = list.filter((d) => !settlesItself(d));
              const settling = list.filter(settlesItself);
              // History reads by when it was answered, each card naming its item.
              if (status !== 'open') {
                return (
                  <div className="stack" data-testid="decisions.list">
                    {yours.map(card)}
                  </div>
                );
              }
              return (
                <div className="stack">
                  <div className="stack" data-testid="decisions.list">
                    {yours.length === 0 ? (
                      <p className="muted small" data-testid="decisions.none">
                        No decision waits for your answer.
                      </p>
                    ) : (
                      // What waits for staff stands under its item, whose recommended options can be taken together.
                      decisionsByItem(yours).map((group) => (
                        <section
                          key={group.item.key}
                          className="decision-group"
                          data-testid={`decisions.group.${group.item.key}`}
                        >
                          <div className="decision-group-head">
                            <button
                              className="decision-item"
                              onClick={() => open(group.item.key)}
                              data-testid={`decisions.group.${group.item.key}.item`}
                            >
                              <span className="mono small strong">{group.item.key}</span>
                              <span className="ellipsis">{group.item.title}</span>
                              <ChevronRight size={18} aria-hidden />
                            </button>
                            <TakeRecommendedButton
                              decisions={group.decisions}
                              busy={busy}
                              onTake={() => void take(group.item.key, group.decisions)}
                              testId={`decisions.group.${group.item.key}.takeRecommended`}
                            />
                          </div>
                          {group.decisions.map((d) => (
                            <DecisionCard
                              key={d.id}
                              decision={d}
                              busy={busy}
                              onAnswer={(reply) => run(() => answer(d.item.key, d, reply))}
                            />
                          ))}
                        </section>
                      ))
                    )}
                  </div>
                  {settling.length > 0 && (
                    <Section title="The board settles these unless you answer" testId="decisions.settling">
                      <p className="muted small">
                        The sort was unsure of these labels. If nobody answers in time, the board takes the
                        recommended option.
                      </p>
                      <div className="stack">{settling.map(card)}</div>
                    </Section>
                  )}
                </div>
              );
            }}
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
  onTakeRecommended,
}: {
  decisions: Decision[];
  busy: boolean;
  onAnswer: (d: Decision, reply: DecisionReply) => Promise<boolean>;
  /** Takes the recommended option of every open decision that has one, after asking. */
  onTakeRecommended?: (decisions: Decision[]) => void;
}) {
  // Those staff must answer first, then those the board settles.
  const open = [...decisions.filter(awaitsStaff), ...decisions.filter(settlesItself)];
  const past = decisions.filter((d) => !isOpenDecision(d));
  return (
    <div className="stack">
      {onTakeRecommended && recommendedAnswers(open).length > 0 && (
        <div className="wrap">
          <TakeRecommendedButton
            decisions={open}
            busy={busy}
            onTake={() => onTakeRecommended(open)}
            testId="item.decisions.takeRecommended"
          />
        </div>
      )}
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

/** "Blocking", "Answer before approving", or one the board settles by itself. */
function KindTag({ decision: d }: { decision: Decision }) {
  const station = stationLabel(d.station).toLowerCase();
  if (d.settlesAt != null) {
    return (
      <Tag tone="secondary" icon={Clock} title="Unless you answer first">
        Settles by itself
      </Tag>
    );
  }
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
      {open && d.settlesAt != null && (
        <p className="small decision-why" data-testid={`decision.${d.id}.settles`}>
          The board takes the recommended option at {formatTime(d.settlesAt)} unless you answer.
        </p>
      )}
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
        {[a.settled ? 'Settled by the board' : a.by ? `by ${a.by}` : null, formatTime(a.at)].filter(Boolean).join(' · ')}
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
