// Settings → Chat: the org's chat file as a form, staff only, as the sort file's
// editor. It holds every knob of the board chat: who gets it, the models and their prices,
// Jev's tiers, the actions each role may propose, and the limits. Upload JSON fills the form
// from a file, Download JSON saves what it holds; a field the form does not show is saved as
// it came. An org without a file has no chat, and the menu entry is hidden. A member's own
// chat limits open from Settings → Members.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Info, KeyRound, Save, Trash } from 'lucide-react';
import { useState } from 'react';
import {
  chatActionKinds,
  microsToUsdText,
  usdToMicros,
  type ChatFile,
  type ChatSettings,
  type Json,
  type MemberChatLimits,
} from '../../api/models';
import { formatTime, formatUsd } from '../../shared/lib/format';
import { chatsKey } from './chat';
import { QueryView, Readable, Tag, Fold } from '../../shared/ui/common';
import { ConfirmDialog, DialogShell, Field, SelectField } from '../../shared/ui/dialogs';
import {
  CardList,
  DecimalField,
  FormGrid,
  FormSection,
  JsonFileBar,
  MultiChips,
  NumberField,
  RowList,
  StringList,
  Toggle,
  UsdField,
  jsonAt,
  sameJson,
  useJsonDraft,
} from '../../shared/ui/forms';
import { useBusy, useDialog, useSession } from '../../shared/providers';

export const chatSettingsKey = (orgKey: string) => ['chat-settings', orgKey];

/** Claude Code's `--effort` values a chat tier may name (the board's `chat::EFFORTS`). */
const chatEfforts = ['low', 'medium', 'high', 'max'] as const;
const roles = ['staff', 'reporter', 'tester'] as const;
type ChatRole = (typeof roles)[number];
const roleLabels: Record<ChatRole, string> = { staff: 'Staff', reporter: 'Reporters', tester: 'Testers' };
/** The actions only staff may take by hand, so only staff's chat may propose. */
const staffOnly = ['move', 'priority', 'labels'];
const actionLabels: Record<string, string> = {
  file_item: 'File an item',
  say: 'Write in an item',
  move: 'Move an item',
  priority: 'Set the priority',
  labels: 'Change labels',
  follow_up: 'File a follow-up',
};
const defaultActions: Record<ChatRole, string[]> = {
  staff: [...chatActionKinds],
  reporter: ['file_item', 'say', 'follow_up'],
  tester: ['file_item', 'say', 'follow_up'],
};
const defaultTools = ['mcp__thrum__search_items', 'mcp__thrum__read_item', 'Bash(thrumctl:*)'];

/** What the form starts from when the org has no file: one model, one tier, the defaults. */
const starter: Json = {
  models: { 'claude-sonnet-5-5': { input_per_mtok: '3.00', output_per_mtok: '15.00' } },
  max_price_per_mtok: { input: '3.00', output: '15.00' },
  default: { model: 'claude-sonnet-5-5', effort: 'medium' },
  tiers: [
    {
      complexity: 'simple',
      criteria: 'A greeting, or one fact about one named item.',
      model: 'claude-sonnet-5-5',
      effort: 'medium',
    },
  ],
};

const text = (v: unknown) => (typeof v === 'string' ? v : '');
const num = (v: unknown) => (typeof v === 'number' ? v : null);
const strings = (v: unknown, fallback: string[]) =>
  Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : fallback;
/** A decimal of US dollars as the board reads it: `3`, `3.00`, `0.25`. */
const isDecimal = (t: string) => /^(\d+(\.\d*)?|\.\d+)$/.test(t.trim());

interface Tier {
  complexity: string;
  criteria: string;
  model: string;
  effort: string;
}

export function ChatTab({ orgKey }: { orgKey: string }) {
  const session = useSession();
  const chat = useQuery({
    queryKey: chatSettingsKey(orgKey),
    // null when the org has none: the board answers 404.
    queryFn: () => session.request((api) => api.getChatSettings(orgKey)),
  });
  // A saved version starts the editor afresh.
  return <QueryView query={chat}>{(c) => <ChatEditor key={c?.version ?? 0} orgKey={orgKey} c={c} />}</QueryView>;
}

function ChatEditor({ orgKey, c }: { orgKey: string; c: ChatSettings | null }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const { busy, run } = useBusy();
  const form = useJsonDraft(c?.file ?? starter);
  const [problem, setProblem] = useState<string | null>(null);
  // No file yet: the starter is a new file, so it may be saved as it stands.
  const changed = c == null || !sameJson(form.draft, c.file);

  const show = async (next: ChatSettings | null) => {
    queries.setQueryData(chatSettingsKey(orgKey), next);
    // The menu entry follows the file.
    await queries.invalidateQueries({ queryKey: chatsKey(orgKey) });
  };

  const save = async () => {
    setProblem(null);
    // A 422 lists every problem of the file in the dialog useBusy opens.
    await run(async () => show(await session.request((api) => api.putChatSettings(orgKey, form.draft as ChatFile))));
  };

  const remove = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title="Remove the chat file?"
        body="The organization has no chat any more: the menu entry goes for everyone. People's chats are kept until the file is back."
        action="Remove"
        close={close}
        testId="chat-file.remove.confirm"
      />
    ));
    if (!ok) return;
    await run(async () => show(await session.request((api) => api.putChatSettings(orgKey, null))));
  };

  return (
    <Readable>
      <Fold label="About the chat" icon={Info} plain>
        <p className="muted small">
          The chat is each member's own assistant, in its own menu entry. It reads the board as its owner (a reporter's
          sees their space's items only), answers about an item's state, and proposes what to file or change; nothing is
          written until its owner confirms. Each turn runs on a runner. Jev picks the turn's model and effort from the
          file's tiers, and only models priced within the file's maximum are allowed. The message and what the assistant
          reads go to the runner's model provider, and the message to OpenRouter and TypeSafe for Jev; an organization
          whose data must not leave the board has no chat file.
        </p>
      </Fold>
      <div className="wrap">
        {c == null ? (
          <Tag>No chat file: the organization has no chat</Tag>
        ) : (
          <Tag>
            Version {c.version}
            {c.createdBy ? ` by ${c.createdBy}` : ''}
            {c.createdAt ? ` · ${formatTime(c.createdAt)}` : ''}
          </Tag>
        )}
        {c != null && (
          <span data-testid="chat-file.key">
            <Tag icon={KeyRound}>
              {c.key ? 'Jev key set' : 'Jev key not set: every turn runs on the file\'s default model'}
            </Tag>
          </span>
        )}
      </div>
      <div className="wrap">
        <JsonFileBar
          value={form.draft}
          fileName={`chat-${orgKey.toLowerCase()}.json`}
          onLoad={(json) => {
            setProblem(null);
            form.replace(json);
          }}
          onError={setProblem}
          testId="chat-file.json"
        />
      </div>
      {problem && (
        <p className="error-text" role="alert">
          {problem}
        </p>
      )}
      <ChatFileForm key={form.generation} form={form} />
      <div className="form-actions">
        <span className="muted small">
          {c == null
            ? 'The organization has a chat once this file is saved.'
            : changed
              ? 'Saving keeps the old version.'
              : 'No changes.'}
        </span>
        <div className="wrap">
          {c != null && (
            <button className="btn outlined" disabled={busy} onClick={() => void remove()} data-testid="chat-file.remove">
              <Trash size={18} aria-hidden /> Remove
            </button>
          )}
          <button className="btn filled" disabled={busy || !changed} onClick={() => void save()} data-testid="chat-file.save">
            <Save size={18} aria-hidden /> {c == null ? 'Create the chat file' : 'Save as a new version'}
          </button>
        </div>
      </div>
    </Readable>
  );
}

type Draft = ReturnType<typeof useJsonDraft>;

/** The model a choice names, from the file's models; one the file lacks is shown as such. */
function modelOptions(models: string[], current: string) {
  const options = models.map((m) => ({ value: m, label: m }));
  if (!models.includes(current)) options.unshift({ value: current, label: current ? `${current} (not in the models)` : 'Choose a model' });
  return options;
}

function effortOptions(current: string) {
  const options: { value: string; label: string }[] = chatEfforts.map((e) => ({ value: e, label: e }));
  if (!(chatEfforts as readonly string[]).includes(current)) options.unshift({ value: current, label: current || 'Choose an effort' });
  return options;
}

/** Every field of the chat file. Keyed by the draft's generation: an upload starts it afresh. */
function ChatFileForm({ form }: { form: Draft }) {
  const d = form.draft;
  const at = (...path: string[]) => jsonAt(d, path);
  /** An optional text: empty removes the field, so the board's default applies. */
  const setText = (path: string[], v: string) => form.set(path, v.trim() === '' ? undefined : v);
  const setNum = (path: string[], v: number | null) => form.set(path, v ?? undefined);

  const modelsObj = (at('models') ?? {}) as Record<string, { input_per_mtok?: string; output_per_mtok?: string }>;
  const modelNames = Object.keys(modelsObj);
  const tiers = (Array.isArray(at('tiers')) ? at('tiers') : []) as Tier[];
  const actionsRaw = at('actions');
  const actions = (actionsRaw != null && typeof actionsRaw === 'object' ? actionsRaw : defaultActions) as Record<string, unknown>;
  const everyWord = at('search', 'every_word');

  return (
    <>
      <FormSection title="Who chats" description="The members who have a chat, and what the assistant is told about the organization.">
        <MultiChips
          label="Roles with a chat"
          options={roles.map((r) => ({ value: r, label: roleLabels[r] }))}
          values={strings(at('roles'), [...roles]) as ChatRole[]}
          onChange={(v) => form.set(['roles'], v)}
          helper="A role left out has no chat menu entry."
          testId="chat-file.roles"
        />
        <Field
          label="Instructions for the assistant"
          value={text(at('instructions'))}
          onChange={(v) => setText(['instructions'], v)}
          multiline
          rows={5}
          helper="The organization's own words: what it does, how to answer. At most 20 000 characters."
          testId="chat-file.instructions"
        />
      </FormSection>

      <FormSection title="Models and prices" description="Every model a turn may run on, priced in US dollars per million tokens.">
        <ModelPrices
          models={modelsObj}
          onChange={(models, renamed) =>
            form.update((draft) => {
              let next: Json = { ...draft, models };
              if (renamed) {
                const [from, to] = renamed;
                const def = jsonAt(next, ['default']) as Json | undefined;
                if (def && def['model'] === from) next = { ...next, default: { ...def, model: to } };
                const ts = jsonAt(next, ['tiers']);
                if (Array.isArray(ts)) next = { ...next, tiers: ts.map((t: Json) => (t['model'] === from ? { ...t, model: to } : t)) };
              }
              return next;
            })
          }
        />
        <FormGrid>
          <PriceField
            label="Highest input price"
            value={text(at('max_price_per_mtok', 'input'))}
            onChange={(v) => form.set(['max_price_per_mtok', 'input'], v)}
            helper="No model may cost more per million input tokens."
            testId="chat-file.max.input"
          />
          <PriceField
            label="Highest output price"
            value={text(at('max_price_per_mtok', 'output'))}
            onChange={(v) => form.set(['max_price_per_mtok', 'output'], v)}
            helper="No model may cost more per million output tokens."
            testId="chat-file.max.output"
          />
        </FormGrid>
      </FormSection>

      <FormSection
        title="Choosing the model"
        description="Jev scores each message on the tiers below; the tier sets the turn's model and effort."
      >
        <FormGrid>
          <SelectField
            label="Default model"
            value={text(at('default', 'model'))}
            onChange={(v) => form.set(['default', 'model'], v)}
            options={modelOptions(modelNames, text(at('default', 'model')))}
            testId="chat-file.default.model"
          />
          <SelectField
            label="Default effort"
            value={text(at('default', 'effort'))}
            onChange={(v) => form.set(['default', 'effort'], v)}
            options={effortOptions(text(at('default', 'effort')))}
            testId="chat-file.default.effort"
          />
        </FormGrid>
        <p className="muted small">The default is used when Jev has no key, fails or does not answer in time.</p>
        <FormGrid>
          <Field
            label="Jev model"
            value={text(at('jev', 'model'))}
            onChange={(v) => setText(['jev', 'model'], v)}
            hint="typesafe/jev-1.13"
            helper="The decision model on OpenRouter. Empty: typesafe/jev-1.13."
            testId="chat-file.jev.model"
          />
          <NumberField
            label="Jev timeout (seconds)"
            value={num(at('jev', 'timeout_seconds'))}
            onChange={(v) => setNum(['jev', 'timeout_seconds'], v)}
            min={1}
            max={60}
            helper="From 1 to 60. Empty: 20."
            testId="chat-file.jev.timeout"
          />
        </FormGrid>
        <Field
          label="What Jev is asked"
          value={text(at('jev', 'instructions'))}
          onChange={(v) => setText(['jev', 'instructions'], v)}
          multiline
          rows={3}
          helper="Empty: the board's own question, how much reasoning the message needs."
          testId="chat-file.jev.instructions"
        />
        <h4 className="form-subhead">Tiers, simplest first</h4>
        <CardList<Tier>
          items={tiers}
          onChange={(v) => form.set(['tiers'], v)}
          make={() => ({ complexity: '', criteria: '', model: modelNames[0] ?? '', effort: 'medium' })}
          addLabel="Add a tier"
          empty="No tier: add at least one."
          testId="chat-file.tiers"
          render={(t, set, i) => (
            <>
              <FormGrid columns={3}>
                <Field
                  label="Complexity"
                  value={text(t.complexity)}
                  onChange={(v) => set({ ...t, complexity: v })}
                  helper="Lower case words joined by hyphens, such as simple."
                  mono
                  testId={`chat-file.tiers.${i}.complexity`}
                />
                <SelectField
                  label="Model"
                  value={text(t.model)}
                  onChange={(v) => set({ ...t, model: v })}
                  options={modelOptions(modelNames, text(t.model))}
                  testId={`chat-file.tiers.${i}.model`}
                />
                <SelectField
                  label="Effort"
                  value={text(t.effort)}
                  onChange={(v) => set({ ...t, effort: v })}
                  options={effortOptions(text(t.effort))}
                  testId={`chat-file.tiers.${i}.effort`}
                />
              </FormGrid>
              <Field
                label="When this tier applies"
                value={text(t.criteria)}
                onChange={(v) => set({ ...t, criteria: v })}
                multiline
                rows={2}
                helper="Jev reads this to choose the tier."
                testId={`chat-file.tiers.${i}.criteria`}
              />
            </>
          )}
        />
      </FormSection>

      <FormSection
        title="What the chat may propose"
        description="The changes each role's assistant may propose. Nothing is written until the member confirms."
      >
        {roles.map((r) => (
          <MultiChips
            key={r}
            label={roleLabels[r]}
            options={chatActionKinds
              .filter((k) => r === 'staff' || !staffOnly.includes(k))
              .map((k) => ({ value: k, label: actionLabels[k] ?? k }))}
            values={strings(actions[r], [])}
            onChange={(v) => {
              // A role left out of the map proposes nothing, so every role is written.
              const all = Object.fromEntries(roles.map((x) => [x, strings(actions[x], [])]));
              form.set(['actions'], { ...actions, ...all, [r]: v });
            }}
            testId={`chat-file.actions.${r}`}
          />
        ))}
        <p className="muted small">Moving, priority and labels are staff's only: a reporter or tester could not do them by hand.</p>
      </FormSection>

      <FormSection title="Limits" description="What a turn, a chat and a member's day may cost. A member's own limits beat the last three.">
        <FormGrid>
          <UsdField
            label="Cost per turn"
            micros={num(at('limits', 'max_usd_micros_per_turn'))}
            onChange={(v) => setNum(['limits', 'max_usd_micros_per_turn'], v)}
            helper="0: no ceiling of its own. Empty: 0."
            testId="chat-file.limits.turnUsd"
          />
          <NumberField
            label="Steps per turn"
            value={num(at('limits', 'max_steps_per_turn'))}
            onChange={(v) => setNum(['limits', 'max_steps_per_turn'], v)}
            min={1}
            max={100}
            helper="The assistant's tool calls in one answer, from 1 to 100. Empty: 20."
            testId="chat-file.limits.steps"
          />
          <NumberField
            label="Messages per chat"
            value={num(at('limits', 'max_messages_per_chat'))}
            onChange={(v) => setNum(['limits', 'max_messages_per_chat'], v)}
            min={0}
            max={10000}
            helper="What a member may send in one chat; 0: no limit. Empty: 30."
            testId="chat-file.limits.messages"
          />
          <UsdField
            label="Cost per chat"
            micros={num(at('limits', 'max_usd_micros_per_chat'))}
            onChange={(v) => setNum(['limits', 'max_usd_micros_per_chat'], v)}
            helper="0: no limit. Empty: $2.00."
            testId="chat-file.limits.chatUsd"
          />
          <UsdField
            label="Cost per member per day"
            micros={num(at('limits', 'daily_usd_micros_per_user'))}
            onChange={(v) => setNum(['limits', 'daily_usd_micros_per_user'], v)}
            helper="0: no limit. Empty: $2.00."
            testId="chat-file.limits.dailyUsd"
          />
          <Field
            label="Time zone of the day"
            value={text(at('limits', 'timezone'))}
            onChange={(v) => setText(['limits', 'timezone'], v)}
            hint="UTC"
            helper="The day starts at 00:00 here, such as Asia/Beirut. Empty: UTC."
            testId="chat-file.limits.timezone"
          />
        </FormGrid>
      </FormSection>

      <FormSection title="Search" description="How the assistant finds items for a question.">
        <DecimalField
          label="Lowest similarity"
          value={num(at('search', 'min_similarity'))}
          onChange={(v) => setNum(['search', 'min_similarity'], v)}
          min={0}
          max={1}
          hint="0.40"
          helper="How close in meaning an item must be to a question, above 0 and at most 1. Empty: 0.40."
          testId="chat-file.search.similarity"
        />
        <Toggle
          label="Also find items holding every word"
          checked={everyWord !== false}
          onChange={(v) => form.set(['search', 'every_word'], v)}
          helper="Adds the items with every word of the question after the matches by meaning."
          testId="chat-file.search.everyWord"
        />
      </FormSection>

      <FormSection title="Runners and timing" description="Which runners take turns, what the assistant may run, and how long things wait.">
        <StringList
          label="Runner labels"
          values={strings(at('runner_labels'), [])}
          onChange={(v) => form.set(['runner_labels'], v)}
          placeholder="Type a label and press Enter"
          helper="A runner needs every label to take chat turns. None: any chat runner."
          mono
          testId="chat-file.runnerLabels"
        />
        <StringList
          label="Allowed tools"
          values={strings(at('tools'), defaultTools)}
          onChange={(v) => form.set(['tools'], v)}
          placeholder="Type a tool and press Enter"
          helper="Claude Code's allowed tools for a turn."
          mono
          testId="chat-file.tools"
        />
        <FormGrid>
          <NumberField
            label="Messages the assistant reads back"
            value={num(at('history_messages'))}
            onChange={(v) => setNum(['history_messages'], v)}
            min={1}
            max={200}
            helper="From 1 to 200. Empty: 40."
            testId="chat-file.history"
          />
          <NumberField
            label="Idle session (seconds)"
            value={num(at('idle_seconds'))}
            onChange={(v) => setNum(['idle_seconds'], v)}
            min={60}
            max={86400}
            helper="From 60 to 86 400. Empty: 600."
            testId="chat-file.idle"
          />
          <NumberField
            label="Wait for a runner (seconds)"
            value={num(at('queue_seconds'))}
            onChange={(v) => setNum(['queue_seconds'], v)}
            min={10}
            max={3600}
            helper="A turn no runner took by then ends. From 10 to 3 600. Empty: 120."
            testId="chat-file.queue"
          />
          <NumberField
            label="Proposal open for (seconds)"
            value={num(at('proposal_seconds'))}
            onChange={(v) => setNum(['proposal_seconds'], v)}
            min={60}
            max={604800}
            helper="An undecided proposal expires then. From 60 to 604 800. Empty: 86 400."
            testId="chat-file.proposal"
          />
        </FormGrid>
      </FormSection>
    </>
  );
}

/** A decimal of US dollars kept as the text typed (the file holds prices as strings). */
function PriceField({
  label,
  value,
  onChange,
  helper,
  testId,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  helper?: string;
  testId?: string;
}) {
  return (
    <Field
      label={label}
      value={value}
      onChange={onChange}
      error={value.trim() !== '' && !isDecimal(value) ? 'US dollars, such as 3.00.' : null}
      helper={helper}
      hint="3.00"
      testId={testId}
    />
  );
}

type ModelRow = [name: string, input: string, output: string];

/**
 * The models and their prices as rows. Rows keep their order and a blank or repeated name
 * while typed; the file gets the named ones. Renaming a model renames it in the default and
 * the tiers too.
 */
function ModelPrices({
  models,
  onChange,
}: {
  models: Record<string, { input_per_mtok?: string; output_per_mtok?: string }>;
  onChange: (models: Record<string, unknown>, renamed?: [from: string, to: string]) => void;
}) {
  const [rows, setRows] = useState<ModelRow[]>(() =>
    Object.entries(models).map(([n, p]) => [n, text(p?.input_per_mtok), text(p?.output_per_mtok)]),
  );
  const set = (next: ModelRow[], renamed?: [string, string]) => {
    setRows(next);
    onChange(
      Object.fromEntries(
        next
          .filter(([n]) => n.trim() !== '')
          .map(([n, input, output]) => [n, { ...(models[n] ?? {}), input_per_mtok: input, output_per_mtok: output }]),
      ),
      renamed,
    );
  };
  const names = rows.map(([n]) => n);
  return (
    <RowList<ModelRow>
      label="Models"
      items={rows}
      onChange={(next) => set(next)}
      make={() => ['', '', '']}
      addLabel="Add a model"
      empty="No model: add at least one."
      helper="From 1 to 12 models, such as claude-sonnet-5-5."
      testId="chat-file.models"
      render={([name, input, output], setRow, i) => (
        <>
          <Field
            label="Model"
            value={name}
            onChange={(v) => {
              const next = rows.map((r, j): ModelRow => (j === i ? [v, r[1], r[2]] : r));
              set(next, name.trim() && v.trim() && name !== v ? [name, v] : undefined);
            }}
            error={name.trim() !== '' && names.filter((n) => n === name).length > 1 ? 'Listed twice.' : null}
            mono
            testId={`chat-file.models.${i}.name`}
          />
          <PriceField
            label="Input price"
            value={input}
            onChange={(v) => setRow([name, v, output])}
            testId={`chat-file.models.${i}.input`}
          />
          <PriceField
            label="Output price"
            value={output}
            onChange={(v) => setRow([name, input, v])}
            testId={`chat-file.models.${i}.output`}
          />
        </>
      )}
    />
  );
}

// ---- A member's chat limits ------------------------------------------------

/** What staff save for a member: null is the org's default, 0 no limit. */
export interface MemberChatLimitsInput {
  maxMessagesPerChat: number | null;
  maxUsdMicrosPerChat: number | null;
  dailyUsdMicros: number | null;
}

/** `30 messages · $2.00 a chat · $5.00 a day`: the limits that apply, 0 as "no limit". */
export function memberLimitsSummary(e: MemberChatLimits['effective']): string {
  return [
    e.maxMessagesPerChat > 0 ? `${e.maxMessagesPerChat} messages a chat` : 'Messages: no limit',
    e.maxUsdMicrosPerChat > 0 ? `${formatUsd(e.maxUsdMicrosPerChat)} a chat` : 'Chat cost: no limit',
    e.dailyUsdMicros > 0 ? `${formatUsd(e.dailyUsdMicros)} a day` : 'Daily cost: no limit',
  ].join(' · ');
}

const countText = (v: number | null) => (v == null ? '' : String(v));
const usdText = (v: number | null) => (v == null ? '' : microsToUsdText(v));

/**
 * Staff edit one member's chat limits: what applies now, and three fields. Empty is the org's
 * default (the chat file's), 0 is no limit; dollars are typed and kept as micro-dollars.
 */
export function MemberChatLimitsDialog({
  name,
  limits,
  close,
}: {
  name: string;
  limits: MemberChatLimits;
  close: (value?: MemberChatLimitsInput) => void;
}) {
  const [messages, setMessages] = useState(countText(limits.maxMessagesPerChat));
  const [chatUsd, setChatUsd] = useState(usdText(limits.maxUsdMicrosPerChat));
  const [dailyUsd, setDailyUsd] = useState(usdText(limits.dailyUsdMicros));
  const [errors, setErrors] = useState<{ messages?: string | null; chatUsd?: string | null; dailyUsd?: string | null }>({});
  const submit = () => {
    const count = messages.trim() === '' ? null : /^\d+$/.test(messages.trim()) ? Number(messages.trim()) : NaN;
    const money = (text: string) => (text.trim() === '' ? null : (usdToMicros(text) ?? NaN));
    const value = { maxMessagesPerChat: count, maxUsdMicrosPerChat: money(chatUsd), dailyUsdMicros: money(dailyUsd) };
    const found = {
      messages:
        value.maxMessagesPerChat != null && (Number.isNaN(value.maxMessagesPerChat) || value.maxMessagesPerChat > 10_000)
          ? 'A whole number from 0 to 10 000.'
          : null,
      chatUsd: Number.isNaN(value.maxUsdMicrosPerChat) ? 'An amount in US dollars, such as 2.50.' : null,
      dailyUsd: Number.isNaN(value.dailyUsdMicros) ? 'An amount in US dollars, such as 5.' : null,
    };
    setErrors(found);
    if (found.messages || found.chatUsd || found.dailyUsd) return;
    close(value);
  };
  const helper = 'Empty: the org\'s default · 0: no limit';
  return (
    <DialogShell
      title={`Chat limits of ${name}`}
      width={460}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="limits.save">
            Save
          </button>
        </>
      }
    >
      <p className="small" data-testid="limits.effective">
        Now: {memberLimitsSummary(limits.effective)}
      </p>
      {limits.updatedBy && (
        <p className="small muted" data-testid="limits.updated">
          Last set by {limits.updatedBy}
          {limits.updatedAt ? ` on ${formatTime(limits.updatedAt)}` : ''}
        </p>
      )}
      <Field
        label="Messages per chat"
        value={messages}
        onChange={setMessages}
        error={errors.messages}
        helper={helper}
        autoFocus
        testId="limits.messages"
      />
      <Field
        label="Cost per chat (US dollars)"
        value={chatUsd}
        onChange={setChatUsd}
        error={errors.chatUsd}
        helper={helper}
        testId="limits.chatUsd"
      />
      <Field
        label="Cost per day (US dollars)"
        value={dailyUsd}
        onChange={setDailyUsd}
        error={errors.dailyUsd}
        helper={helper}
        testId="limits.dailyUsd"
      />
    </DialogShell>
  );
}
