// The org's sort file: what Jev is asked about each item, as a form. Staff only.
// The board sorts an item when it is filed and before plan, spec, build and review; an org
// without a file is never sorted. Staff's corrections tune it: a proposal shows the
// changed lines, the replay's scores and regressions, and staff accept, edit or reject it.
// Upload JSON fills a form from a file, Download JSON saves what it holds; a field the form
// does not show is saved as it came.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Info, Check, KeyRound, Pencil, Save, Sparkles, Trash, X } from 'lucide-react';
import { useRef, useState } from 'react';
import { lineDiff, type Json, type SortProposal, type SortScore, type SortSettings } from '../../api/models';
import { formatTime, formatUsd } from '../../shared/lib/format';
import { QueryView, Readable, Panel, Tag,
  Fold,
} from '../../shared/ui/common';
import { ConfirmDialog, Field, SelectField } from '../../shared/ui/dialogs';
import {
  CardList,
  DecimalField,
  FormGrid,
  FormSection,
  JsonFileBar,
  NumberField,
  RowList,
  Toggle,
  jsonAt,
  jsonWith,
  sameJson,
  useJsonDraft,
} from '../../shared/ui/forms';
import { useBusy, useDialog, useSession, useToast } from '../../shared/providers';

const pretty = (file: Json | null) => (file == null ? '' : JSON.stringify(file, null, 2));

const text = (v: unknown) => (typeof v === 'string' ? v : '');
const num = (v: unknown) => (typeof v === 'number' ? v : null);
const objects = (v: unknown): Json[] =>
  Array.isArray(v) ? v.map((x) => (x != null && typeof x === 'object' && !Array.isArray(x) ? (x as Json) : {})) : [];

const priorities = [
  ['urgent', 'Urgent'],
  ['high', 'High'],
  ['normal', 'Normal'],
  ['low', 'Low'],
] as const;
/** The stations whose model and effort the sort chooses. */
const thinkingStations = [
  ['plan', 'Plan'],
  ['spec', 'Spec'],
  ['build', 'Build'],
  ['review', 'Review'],
] as const;
/** A station's efforts (thrum-lifecycle's `Effort`). */
const stationEfforts = ['low', 'medium', 'high', 'xhigh', 'max'];

export function SortTab({ orgKey }: { orgKey: string }) {
  const session = useSession();
  const sort = useQuery({
    queryKey: ['sort', orgKey],
    queryFn: () => session.request((api) => api.getSort(orgKey)),
  });
  // A saved version starts the editor afresh.
  return <QueryView query={sort}>{(s) => <SortEditor key={s.version ?? 0} orgKey={orgKey} s={s} />}</QueryView>;
}

function SortEditor({ orgKey, s }: { orgKey: string; s: SortSettings }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const { busy, run } = useBusy();
  const key = ['sort', orgKey];
  const form = useJsonDraft(s.file ?? {});
  const [problem, setProblem] = useState<string | null>(null);
  const changed = !sameJson(form.draft, s.file ?? {});

  const show = (next: SortSettings) => queries.setQueryData(key, next);

  const save = async () => {
    setProblem(null);
    // A 422 lists every problem of the file in the dialog useBusy opens.
    await run(async () => show(await session.request((api) => api.putSort(orgKey, form.draft))));
  };

  const remove = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title="Remove the sort file?"
        body="The board stops sorting this organization's items. The labels, priorities and thinking it set stay."
        action="Remove"
        close={close}
      />
    ));
    if (!ok) return;
    await run(async () => show(await session.request((api) => api.putSort(orgKey, null))));
  };

  return (
    <Readable>
      <Fold label="About the sort" icon={Info} plain>
        <p className="muted small">
          Jev, a decision model on OpenRouter, sorts each item when it is filed and before its plan, spec, build and
          review: the type and module labels it is sure of, the priority once triage has passed, and the model and effort
          of the reasoning stations. An unsure label becomes a decision. What staff set by hand is never changed. The
          item's text goes to OpenRouter and TypeSafe; an organization whose items must not leave the board has no sort
          file.
        </p>
        <p className="muted small" data-testid="sort.timeouts">
          A plan, spec, build or review waits for its item's sort as long as the sort waits for Jev, and 10 seconds more.
        </p>
      </Fold>
      <div className="wrap">
        {s.version == null || s.file == null ? (
          <Tag>No sort file: items are not sorted</Tag>
        ) : (
          <Tag>
            Version {s.version}
            {s.createdBy ? ` by ${s.createdBy}` : ''}
            {s.createdAt ? ` · ${formatTime(s.createdAt)}` : ''}
          </Tag>
        )}
        <span data-testid="sort.key">
          <Tag icon={KeyRound}>
            {s.key ? 'The board holds THRUM_OPENROUTER_KEY' : 'No THRUM_OPENROUTER_KEY: every sort ends in an error'}
          </Tag>
        </span>
      </div>
      <Proposals orgKey={orgKey} s={s} />
      <div className="wrap">
        <JsonFileBar
          value={form.draft}
          fileName={`sort-${orgKey.toLowerCase()}.json`}
          onLoad={(json) => {
            setProblem(null);
            form.replace(json);
          }}
          onError={setProblem}
          testId="sort.json"
        />
      </div>
      {problem && (
        <p className="error-text" role="alert">
          {problem}
        </p>
      )}
      <SortFileForm key={form.generation} form={form} testId="sort.form" />
      <div className="form-actions">
        <span className="muted small">
          {s.file == null
            ? 'Items are sorted once this file is saved.'
            : changed
              ? 'Saving keeps the old version.'
              : 'No changes.'}
        </span>
        <div className="wrap">
          {s.file != null && (
            <button className="btn outlined" disabled={busy} onClick={() => void remove()} data-testid="sort.remove">
              <Trash size={18} aria-hidden /> Remove
            </button>
          )}
          <button className="btn filled" disabled={busy || !changed} onClick={() => void save()} data-testid="sort.save">
            <Save size={18} aria-hidden /> Save as a new version
          </button>
        </div>
      </div>
    </Readable>
  );
}

type Draft = ReturnType<typeof useJsonDraft>;

const blankPriority = (): Json => ({
  instructions: '',
  criteria: Object.fromEntries(priorities.map(([p]) => [p, ''])),
});
const blankThinking = (): Json => ({
  instructions: '',
  complexity: [
    { level: 'simple', criteria: '' },
    { level: 'involved', criteria: '' },
  ],
});

/**
 * Every field of a sort file: the main editor's and a proposal's when edited. Keyed by the
 * draft's generation: an upload starts it afresh.
 */
function SortFileForm({ form, testId }: { form: Draft; testId: string }) {
  const d = form.draft;
  const at = (...path: string[]) => jsonAt(d, path);
  const setText = (path: string[], v: string) => form.set(path, v.trim() === '' ? undefined : v);
  const setNum = (path: string[], v: number | null) => form.set(path, v ?? undefined);
  // A question switched off and on again comes back as it was.
  const stash = useRef<{ priority?: unknown; thinking?: unknown }>({});
  const priority = at('priority');
  const thinking = at('thinking');

  return (
    <>
      <FormSection title="Jev" description="The decision model that sorts each item, and how sure it must be.">
        <FormGrid>
          <Field
            label="Model"
            value={text(at('model'))}
            onChange={(v) => setText(['model'], v)}
            hint="typesafe/jev-1.13"
            helper="Pinning a version keeps the thresholds stable. Empty: typesafe/jev-1.13."
            testId={`${testId}.model`}
          />
          <DecimalField
            label="Threshold"
            value={num(at('threshold'))}
            onChange={(v) => setNum(['threshold'], v)}
            min={0}
            max={1}
            hint="0.85"
            helper="At or above this confidence a label is set; below it, staff decide. Empty: 0.85."
            testId={`${testId}.threshold`}
          />
          <NumberField
            label="Timeout (seconds)"
            value={num(at('timeout_seconds'))}
            onChange={(v) => setNum(['timeout_seconds'], v)}
            min={1}
            max={60}
            helper="How long a sort waits for Jev, from 1 to 60. Empty: 20."
            testId={`${testId}.timeout`}
          />
        </FormGrid>
      </FormSection>

      <FormSection
        title="Label groups"
        description="Each group is one question; an item gets at most one label of each group."
      >
        <CardList<Json>
          items={objects(at('labels'))}
          onChange={(v) => form.set(['labels'], v)}
          make={() => ({ name: '', instructions: '', options: [] })}
          addLabel="Add a label group"
          empty="No label group."
          testId={`${testId}.labels`}
          render={(g, set, i) => (
            <>
              <FormGrid>
                <Field
                  label="Name"
                  value={text(g['name'])}
                  onChange={(v) => set({ ...g, name: v })}
                  helper="Lower case words joined by hyphens, such as type or module."
                  mono
                  testId={`${testId}.labels.${i}.name`}
                />
                <DecimalField
                  label="Threshold of this group"
                  value={num(g['threshold'])}
                  onChange={(v) => set(jsonWith(g, ['threshold'], v ?? undefined))}
                  min={0}
                  max={1}
                  helper="Empty: the file's threshold."
                  testId={`${testId}.labels.${i}.threshold`}
                />
              </FormGrid>
              <Field
                label="Question"
                value={text(g['instructions'])}
                onChange={(v) => set({ ...g, instructions: v })}
                multiline
                rows={2}
                helper="What Jev is asked to choose a label of this group."
                testId={`${testId}.labels.${i}.instructions`}
              />
              <RowList<Json>
                label="Labels"
                items={objects(g['options'])}
                onChange={(v) => set({ ...g, options: v })}
                make={() => ({ label: '', criteria: '' })}
                addLabel="Add a label"
                helper="From 2 to 24 labels, lower case. The label none sets no label."
                testId={`${testId}.labels.${i}.options`}
                render={(o, setOption, j) => (
                  <>
                    <Field
                      label="Label"
                      value={text(o['label'])}
                      onChange={(v) => setOption({ ...o, label: v })}
                      mono
                      testId={`${testId}.labels.${i}.options.${j}.label`}
                    />
                    <Field
                      label="When it applies"
                      value={text(o['criteria'])}
                      onChange={(v) => setOption({ ...o, criteria: v })}
                      testId={`${testId}.labels.${i}.options.${j}.criteria`}
                    />
                  </>
                )}
              />
            </>
          )}
        />
        <FormGrid>
          <NumberField
            label="Settle after (hours)"
            value={num(at('settle_after_hours'))}
            onChange={(v) => setNum(['settle_after_hours'], v)}
            min={0}
            max={720}
            helper="Settle unanswered label decisions after this many hours, from 0 to 720: the board takes the recommended label. 0: never. Empty: 48."
            testId={`${testId}.settleAfter`}
          />
        </FormGrid>
      </FormSection>

      <FormSection title="Priority" description="Whether Jev sets an item's priority once triage has passed.">
        <Toggle
          label="Ask the priority"
          checked={priority != null}
          onChange={(on) => {
            if (!on) stash.current.priority = priority;
            form.set(['priority'], on ? (stash.current.priority ?? blankPriority()) : undefined);
          }}
          testId={`${testId}.priority`}
        />
        {priority != null && (
          <>
            <Field
              label="Question"
              value={text(at('priority', 'instructions'))}
              onChange={(v) => form.set(['priority', 'instructions'], v)}
              multiline
              rows={2}
              helper="What Jev is asked to choose the priority."
              testId={`${testId}.priority.instructions`}
            />
            <FormGrid>
              {priorities.map(([p, label]) => (
                <Field
                  key={p}
                  label={`${label}: when it applies`}
                  value={text(at('priority', 'criteria', p))}
                  onChange={(v) => form.set(['priority', 'criteria', p], v)}
                  multiline
                  rows={2}
                  testId={`${testId}.priority.${p}`}
                />
              ))}
            </FormGrid>
          </>
        )}
      </FormSection>

      <FormSection
        title="Thinking"
        description="Whether Jev scores how hard an item is, and what plan, spec, build and review run with at each level."
      >
        <Toggle
          label="Ask the complexity"
          checked={thinking != null}
          onChange={(on) => {
            if (!on) stash.current.thinking = thinking;
            form.set(['thinking'], on ? (stash.current.thinking ?? blankThinking()) : undefined);
          }}
          testId={`${testId}.thinking`}
        />
        {thinking != null && (
          <>
            <Field
              label="Question"
              value={text(at('thinking', 'instructions'))}
              onChange={(v) => form.set(['thinking', 'instructions'], v)}
              multiline
              rows={2}
              helper="What Jev is asked to score the complexity."
              testId={`${testId}.thinking.instructions`}
            />
            <h4 className="form-subhead">Levels, simplest first</h4>
            <CardList<Json>
              items={objects(at('thinking', 'complexity'))}
              onChange={(v) => form.set(['thinking', 'complexity'], v)}
              make={() => ({ level: '', criteria: '' })}
              addLabel="Add a level"
              empty="No level: add at least two."
              testId={`${testId}.thinking.levels`}
              render={(l, set, i) => (
                <>
                  <Field
                    label="Level"
                    value={text(l['level'])}
                    onChange={(v) => set({ ...l, level: v })}
                    mono
                    testId={`${testId}.thinking.levels.${i}.level`}
                  />
                  <Field
                    label="When it applies"
                    value={text(l['criteria'])}
                    onChange={(v) => set({ ...l, criteria: v })}
                    multiline
                    rows={2}
                    testId={`${testId}.thinking.levels.${i}.criteria`}
                  />
                  <FormGrid columns={2}>
                    {thinkingStations.map(([st, label]) => {
                      const effort = text(jsonAt(l, ['stations', st, 'effort']));
                      return (
                        <FormGrid key={st}>
                          <Field
                            label={`${label}: model`}
                            value={text(jsonAt(l, ['stations', st, 'model']))}
                            onChange={(v) => set(jsonWith(l, ['stations', st, 'model'], v.trim() === '' ? undefined : v))}
                            hint="sonnet"
                            mono
                            testId={`${testId}.thinking.levels.${i}.${st}.model`}
                          />
                          <SelectField
                            label={`${label}: effort`}
                            value={effort}
                            onChange={(v) => set(jsonWith(l, ['stations', st, 'effort'], v === '' ? undefined : v))}
                            options={[
                              { value: '', label: 'The station’s own' },
                              ...(effort && !stationEfforts.includes(effort) ? [effort] : []).concat(stationEfforts).map((e) => ({ value: e, label: e })),
                            ]}
                            testId={`${testId}.thinking.levels.${i}.${st}.effort`}
                          />
                        </FormGrid>
                      );
                    })}
                  </FormGrid>
                  <p className="muted small">
                    A model is haiku, sonnet, opus or a full name. Empty: the station's own; a station's step is the
                    ceiling either way.
                  </p>
                </>
              )}
            />
          </>
        )}
      </FormSection>

      <FormSection title="Tuning" description="Staff's corrections tune the file: a text model drafts a better one for you to accept.">
        <Toggle
          label="Tune this file"
          checked={at('tuning') !== false}
          onChange={(on) => form.set(['tuning'], on ? undefined : false)}
          helper="Off: the board keeps the examples but never drafts a new file."
          testId={`${testId}.tuning`}
        />
        <FormGrid>
          <Field
            label="Drafting model"
            value={text(at('tuner_model'))}
            onChange={(v) => setText(['tuner_model'], v)}
            hint="anthropic/claude-sonnet-5.5"
            helper="The text model a tuning run drafts with. Empty: anthropic/claude-sonnet-5.5."
            testId={`${testId}.tunerModel`}
          />
          <NumberField
            label="Drafting timeout (seconds)"
            value={num(at('tuner_timeout_seconds'))}
            onChange={(v) => setNum(['tuner_timeout_seconds'], v)}
            min={10}
            max={600}
            helper="How long a tuning run waits for its draft, from 10 to 600. Empty: 180."
            testId={`${testId}.tunerTimeout`}
          />
        </FormGrid>
      </FormSection>
    </>
  );
}

const share = (n: number, of: number) => (of === 0 ? '–' : `${n}/${of} · ${Math.round((n * 100) / of)}%`);

/** The org's proposals of a tuned file: open ones in full, decided ones as one line each. */
function Proposals({ orgKey, s }: { orgKey: string; s: SortSettings }) {
  const session = useSession();
  const queries = useQueryClient();
  const toast = useToast();
  const { busy, run } = useBusy();
  const key = ['sort-proposals', orgKey];
  const proposals = useQuery({
    queryKey: key,
    queryFn: () => session.request((api) => api.listSortProposals(orgKey)),
    enabled: s.file != null,
  });
  if (s.file == null) return null;
  const tuningOff = s.file['tuning'] === false;
  const tune = () =>
    run(async () => {
      await session.request((api) => api.tuneSort(orgKey));
      toast('A tuning run started; a proposal appears here when its draft scores higher.');
    });
  return (
    <Panel
      title="Proposals"
      testId="sort.proposals"
      trailing={
        <button
          className="btn outlined compact"
          disabled={busy || tuningOff}
          onClick={() => void tune()}
          data-testid="sort.tune"
          title={tuningOff ? 'The sort file says "tuning": false' : undefined}
        >
          <Sparkles size={18} aria-hidden /> Tune now
        </button>
      }
    >
      <Fold label="How proposals are made" icon={Info} plain>
        <p className="muted small">
          Every correction staff make to the sort, every answered sort decision, and every mark still standing when an
          item is done is kept as an example. Once ten new corrections gather (at most once a day), or when you tune
          now, a text model drafts a better file (wording and thresholds only), and the board replays the examples
          through Jev with both files. Only a draft that agrees more, and breaks no more confirmed answers than the
          corrections it fixes, is proposed here. Nothing changes until you accept it.
        </p>
      </Fold>
      <QueryView query={proposals}>
        {(list) => {
          const open = list.filter((p) => p.status === 'proposed');
          const closed = list.filter((p) => p.status !== 'proposed');
          return (
            <>
              {open.length === 0 && <p className="muted">No proposal waits for you.</p>}
              {open.map((p) => (
                <OpenProposal
                  key={p.id}
                  orgKey={orgKey}
                  p={p}
                  done={async () => {
                    await queries.invalidateQueries({ queryKey: key });
                    await queries.invalidateQueries({ queryKey: ['sort', orgKey] });
                  }}
                />
              ))}
              {closed.length > 0 && (
                <ul className="plain small" data-testid="sort.proposals.closed">
                  {closed.map((p) => (
                    <li key={p.id} className="muted">
                      {formatTime(p.createdAt)} · from version {p.baseVersion} · {p.status}
                      {p.edited ? ' (edited)' : ''}
                      {p.acceptedVersion != null ? ` as version ${p.acceptedVersion}` : ''}
                      {p.decidedBy ? ` by ${p.decidedBy}` : ''}
                      {p.note ? ` — ${p.note}` : ''}
                    </li>
                  ))}
                </ul>
              )}
            </>
          );
        }}
      </QueryView>
    </Panel>
  );
}

function ScoreCells({ s, of }: { s: SortScore; of: number }) {
  return (
    <>
      <td>{share(s.agree, of)}</td>
      <td>{share(s.autoSet, of)}</td>
      <td>{share(s.autoSetAgree, s.autoSet)}</td>
    </>
  );
}

function OpenProposal({ orgKey, p, done }: { orgKey: string; p: SortProposal; done: () => Promise<void> }) {
  const session = useSession();
  const dialog = useDialog();
  const { busy, run } = useBusy();
  const [editing, setEditing] = useState(false);
  const form = useJsonDraft(p.draft);
  const [note, setNote] = useState('');
  const [problem, setProblem] = useState<string | null>(null);
  const diff = lineDiff(pretty(p.base), pretty(p.draft));

  const accept = async () => {
    // Only an edited draft is sent; the board otherwise saves the draft as proposed.
    const file: Json | null = editing && !sameJson(form.draft, p.draft) ? form.draft : null;
    setProblem(null);
    await run(async () => {
      await session.request((api) => api.decideSortProposal(orgKey, p.id, true, { note, file }));
      await done();
    });
  };

  const reject = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title="Reject the proposal?"
        body="The sort file stays as it is. The examples stay, and a later tuning run drafts again."
        action="Reject"
        close={close}
      />
    ));
    if (!ok) return;
    await run(async () => {
      await session.request((api) => api.decideSortProposal(orgKey, p.id, false, { note }));
      await done();
    });
  };

  return (
    <div className="proposal" data-testid={`sort.proposal.${p.id}`}>
      <div className="wrap">
        <Tag tone="primary">Needs you</Tag>
        <Tag>
          From version {p.baseVersion} · {formatTime(p.createdAt)}
        </Tag>
        <Tag>
          {p.examples} examples replayed · {formatUsd(p.costUsdMicros)}
        </Tag>
      </div>
      <div className="table-scroll">
        <table className="numbers sort-scores" data-testid="sort.scores">
          <thead>
            <tr>
              <th>Question</th>
              <th>Examples</th>
              <th>Agree now</th>
              <th>Auto-set now</th>
              <th>Right when auto-set</th>
              <th>Agree draft</th>
              <th>Auto-set draft</th>
              <th>Right when auto-set</th>
            </tr>
          </thead>
          <tbody>
            {p.scores.map((r) => (
              <tr key={r.question} className={r.question === 'all' ? 'total' : undefined}>
                <td>{r.question === 'all' ? 'All questions' : r.question}</td>
                <td>{r.examples}</td>
                <ScoreCells s={r.current} of={r.examples} />
                <ScoreCells s={r.draft} of={r.examples} />
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {p.regressions.length > 0 && (
        <>
          <h4>Regressions: right now, wrong with the draft</h4>
          <ul className="plain small" data-testid="sort.regressions">
            {p.regressions.map((r) => (
              <li key={`${r.item}-${r.question}`}>
                {r.item} · {r.question} ({r.source}): {r.truth} → {r.draft ?? 'no answer'}
              </li>
            ))}
          </ul>
        </>
      )}
      {p.reasons.length > 0 && (
        <>
          <h4>Why</h4>
          <ul className="small" data-testid="sort.reasons">
            {p.reasons.map((r, i) => (
              <li key={i}>
                <strong>{r.change}</strong>: {r.reason}
              </li>
            ))}
          </ul>
        </>
      )}
      <h4>Changes</h4>
      <pre className="mono diff" data-testid="sort.diff">
        {diff
          .filter((l, i) => l.kind !== 'same' || diff.slice(Math.max(0, i - 2), i + 3).some((n) => n.kind !== 'same'))
          .map((l, i) => (
            <span key={i} className={`diff-${l.kind}`}>
              {l.kind === 'added' ? '+ ' : l.kind === 'removed' ? '- ' : '  '}
              {l.text}
              {'\n'}
            </span>
          ))}
      </pre>
      {editing && (
        <div className="stack" data-testid="sort.proposal.form">
          <div className="wrap">
            <JsonFileBar
              value={form.draft}
              fileName={`sort-draft-${p.id}.json`}
              onLoad={(json) => {
                setProblem(null);
                form.replace(json);
              }}
              onError={setProblem}
              testId="sort.proposal.json"
            />
          </div>
          <SortFileForm key={form.generation} form={form} testId="sort.proposal.form" />
        </div>
      )}
      {problem && (
        <p className="error-text" role="alert">
          {problem}
        </p>
      )}
      <input
        className="note-input"
        value={note}
        onChange={(e) => setNote(e.target.value)}
        placeholder="Note (optional)"
        aria-label="Note"
        data-testid="sort.proposal.note"
      />
      <div className="wrap">
        <button className="btn filled" disabled={busy} onClick={() => void accept()} data-testid="sort.proposal.accept">
          <Check size={18} aria-hidden /> {editing ? 'Accept as edited' : 'Accept'}
        </button>
        {!editing && (
          <button className="btn outlined" disabled={busy} onClick={() => setEditing(true)} data-testid="sort.proposal.edit">
            <Pencil size={18} aria-hidden /> Edit
          </button>
        )}
        <button className="btn outlined" disabled={busy} onClick={() => void reject()} data-testid="sort.proposal.reject">
          <X size={18} aria-hidden /> Reject
        </button>
      </div>
    </div>
  );
}

/** The count of proposals waiting for staff, beside the Sort tab. */
export function SortNeedsYou({ orgKey }: { orgKey: string }) {
  const session = useSession();
  const sort = useQuery({
    queryKey: ['sort', orgKey],
    queryFn: () => session.request((api) => api.getSort(orgKey)),
  });
  const n = sort.data?.openProposals ?? 0;
  return n > 0 ? (
    <span className="badge" title={`${n} proposal${n === 1 ? '' : 's'} of a tuned sort file wait for you`}>
      {n}
    </span>
  ) : null;
}
