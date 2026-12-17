// Dialogs several screens open. Each takes the `close` its opener gives it
// (useDialog) and closes with its answer, or with nothing when dismissed.

import { Building, Check, Flag, Folder } from 'lucide-react';
import { useId, useState, type FormEvent, type ReactNode } from 'react';
import {
  effortLevels,
  humanize,
  modelChoices,
  stationLabel,
  untilChoices,
  type Project,
  type Space,
} from '../../api/models';
import { Segmented } from './common';

type Close<T> = (value?: T) => void;

/** A dialog's title, body and actions; Enter in a field submits. */
export function DialogShell({
  title,
  children,
  actions,
  onSubmit,
  width = 420,
}: {
  title: ReactNode;
  children?: ReactNode;
  actions: ReactNode;
  onSubmit?: () => void;
  width?: number;
}) {
  const submit = (e: FormEvent) => {
    e.preventDefault();
    onSubmit?.();
  };
  return (
    <form onSubmit={submit} style={{ width: `min(${width}px, calc(100vw - 32px))` }}>
      <h2>{title}</h2>
      {children && <div className="dialog-body">{children}</div>}
      <div className="dialog-actions">{actions}</div>
    </form>
  );
}

/** A labelled text field with its error under it. */
export function Field({
  label,
  value,
  onChange,
  error,
  helper,
  hint,
  type = 'text',
  multiline = false,
  rows = 3,
  autoFocus = false,
  testId,
  autoComplete,
  mono = false,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  error?: string | null;
  helper?: string;
  hint?: string;
  type?: string;
  multiline?: boolean;
  rows?: number;
  autoFocus?: boolean;
  testId?: string;
  autoComplete?: string;
  mono?: boolean;
}) {
  const id = useId();
  const described = error || helper ? `${id}-note` : undefined;
  return (
    <div className={`field${error ? ' invalid' : ''}`}>
      <label htmlFor={id}>{label}</label>
      {multiline ? (
        <textarea
          id={id}
          value={value}
          rows={rows}
          placeholder={hint}
          autoFocus={autoFocus}
          onChange={(e) => onChange(e.target.value)}
          aria-invalid={!!error}
          aria-describedby={described}
          data-testid={testId}
          className={mono ? 'mono' : undefined}
        />
      ) : (
        <input
          id={id}
          type={type}
          value={value}
          placeholder={hint}
          autoFocus={autoFocus}
          onChange={(e) => onChange(e.target.value)}
          aria-invalid={!!error}
          aria-describedby={described}
          data-testid={testId}
          autoComplete={autoComplete}
        />
      )}
      {(error || helper) && (
        <div id={described} className={error ? 'field-error' : 'field-helper'}>
          {error || helper}
        </div>
      )}
    </div>
  );
}

/** A labelled select; [value] '' stands for null. */
export function SelectField({
  label,
  value,
  onChange,
  options,
  error,
  testId,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  options: { value: string; label: string }[];
  error?: string | null;
  testId?: string;
}) {
  const id = useId();
  return (
    <div className={`field${error ? ' invalid' : ''}`}>
      <label htmlFor={id}>{label}</label>
      <select id={id} value={value} onChange={(e) => onChange(e.target.value)} data-testid={testId}>
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ))}
      </select>
      {error && <div className="field-error">{error}</div>}
    </div>
  );
}

/** Asks for a reason; refuses an empty one. Closes with the trimmed reason. */
export function ReasonDialog({
  title,
  hint,
  action,
  close,
  fieldTestId = 'reason.field',
}: {
  title: string;
  hint: string;
  action: string;
  close: Close<string>;
  fieldTestId?: string;
}) {
  const [reason, setReason] = useState('');
  const [error, setError] = useState<string | null>(null);
  const submit = () => {
    const text = reason.trim();
    if (!text) {
      setError('A reason is required.');
      return;
    }
    close(text);
  };
  return (
    <DialogShell
      title={title}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="reason.submit">
            {action}
          </button>
        </>
      }
    >
      <Field
        label="Reason"
        value={reason}
        onChange={setReason}
        hint={hint}
        error={error}
        multiline
        rows={3}
        autoFocus
        testId={fieldTestId}
      />
    </DialogShell>
  );
}

/** Asks first; closes with true. */
export function ConfirmDialog({
  title,
  body,
  action,
  close,
  testId,
}: {
  title: string;
  body: ReactNode;
  action: string;
  close: Close<boolean>;
  testId?: string;
}) {
  return (
    <DialogShell
      title={title}
      onSubmit={() => close(true)}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close(false)}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid={testId}>
            {action}
          </button>
        </>
      }
    >
      <p>{body}</p>
    </DialogShell>
  );
}

export interface FormFieldSpec {
  name: string;
  label: string;
  required?: boolean;
  initial?: string;
  /** Checks a non-empty value; the sentence it returns shows under the field. */
  validator?: (value: string) => string | null;
}

/** A small text form; closes with the non-empty values by field name. */
export function FormDialog({
  title,
  fields,
  submitLabel = 'Add',
  close,
}: {
  title: string;
  fields: FormFieldSpec[];
  submitLabel?: string;
  close: Close<Record<string, string>>;
}) {
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(fields.map((f) => [f.name, f.initial ?? ''])),
  );
  const [errors, setErrors] = useState<Record<string, string | null>>({});
  const submit = () => {
    const found: Record<string, string | null> = {};
    for (const f of fields) {
      const v = values[f.name].trim();
      found[f.name] = !v ? (f.required ? `${f.label} is required.` : null) : (f.validator?.(v) ?? null);
    }
    setErrors(found);
    if (Object.values(found).some((e) => e)) return;
    close(Object.fromEntries(Object.entries(values).flatMap(([k, v]) => (v.trim() ? [[k, v.trim()]] : []))));
  };
  return (
    <DialogShell
      title={title}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="form.submit">
            {submitLabel}
          </button>
        </>
      }
    >
      {fields.map((f, i) => (
        <Field
          key={f.name}
          label={f.label}
          value={values[f.name]}
          onChange={(v) => setValues((s) => ({ ...s, [f.name]: v }))}
          error={errors[f.name]}
          autoFocus={i === 0}
          testId={`form.${f.name}`}
        />
      ))}
    </DialogShell>
  );
}

/**
 * Picks the model and effort of one station; closes with `[model, effort]`, null
 * meaning [defaultLabel] (the runner's default for a workflow step).
 */
export function ThinkingDialog({
  step,
  title,
  defaultLabel = "The runner's default",
  note,
  close,
}: {
  step: { station: string; model: string | null; effort: string | null };
  title?: string;
  defaultLabel?: string;
  note?: string;
  close: Close<[string | null, string | null]>;
}) {
  const [model, setModel] = useState(step.model ?? '');
  const [effort, setEffort] = useState(step.effort ?? '');
  const models = [...new Set<string>([...modelChoices, ...(step.model ? [step.model] : [])])];
  return (
    <DialogShell
      title={title ?? `${stationLabel(step.station)}: model and effort`}
      onSubmit={() => close([model || null, effort || null])}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Cancel
          </button>
          <button type="submit" className="btn filled" data-testid="thinking.save">
            Save
          </button>
        </>
      }
    >
      <SelectField
        label="Model"
        value={model}
        onChange={setModel}
        testId="thinking.model"
        options={[{ value: '', label: defaultLabel }, ...models.map((m) => ({ value: m, label: m }))]}
      />
      <SelectField
        label="Effort"
        value={effort}
        onChange={setEffort}
        testId="thinking.effort"
        options={[{ value: '', label: defaultLabel }, ...effortLevels.map((e) => ({ value: e, label: e }))]}
      />
      {note && <p className="small">{note}</p>}
    </DialogShell>
  );
}

/** A list to choose one of; closes with the chosen value. */
export function PickDialog<T>({
  title,
  note,
  options,
  close,
  back = false,
}: {
  title: string;
  note?: string;
  options: { value: T; label: ReactNode; detail?: string; checked?: boolean; icon?: ReactNode; testId?: string }[];
  close: Close<{ value: T }>;
  back?: boolean;
}) {
  return (
    <div style={{ width: 'min(420px, calc(100vw - 32px))' }}>
      <h2>{title}</h2>
      {note && <p className="muted small dialog-note">{note}</p>}
      <div className="pick-list">
        {options.map((o, i) => (
          <button
            key={i}
            type="button"
            className="pick-option"
            onClick={() => close({ value: o.value })}
            data-testid={o.testId}
          >
            {o.icon}
            <span className="pick-label">
              <span>{o.label}</span>
              {o.detail && <span className="muted small">{o.detail}</span>}
            </span>
            {o.checked && <Check size={18} aria-label="chosen" />}
          </button>
        ))}
      </div>
      {back && (
        <div className="dialog-actions">
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
        </div>
      )}
    </div>
  );
}

/** Asks which of [projects] to move something to. */
export function projectPicker(title: string, projects: Project[], note?: string) {
  return (close: Close<{ value: Project }>) => (
    <PickDialog
      title={title}
      note={note}
      back
      close={close}
      options={projects.map((p) => ({
        value: p,
        label: p.name,
        detail: p.slug,
        icon: <Folder size={20} aria-hidden />,
        testId: `moveTo.${p.slug}`,
      }))}
    />
  );
}

/** Asks how soon an item is worked on; the current priority is checked. */
export function priorityPicker(title: string, current: string | null) {
  const detail: Record<string, string> = {
    urgent: 'Runners take its jobs before any other',
    high: 'Before normal work',
    normal: 'The default',
    low: 'When nothing else waits',
  };
  return (close: Close<{ value: string }>) => (
    <PickDialog
      title={title}
      note="The board lists it in this order in its column, and runners take its jobs in this order."
      back
      close={close}
      options={(['urgent', 'high', 'normal', 'low'] as const).map((p) => ({
        value: p as string,
        label: p.charAt(0).toUpperCase() + p.slice(1),
        detail: detail[p],
        checked: current === p,
        icon: <Flag size={20} aria-hidden />,
        testId: `priorityTo.${p}`,
      }))}
    />
  );
}

/**
 * Edits an item's labels as one line of words; closes with the labels to add and
 * to remove. The board checks each label and says which it refuses.
 */
export function LabelsDialog({ title, current, close }: { title: string; current: string[]; close: Close<[string[], string[]]> }) {
  const [text, setText] = useState(current.join(' '));
  const submit = () => {
    const next = [...new Set(text.split(/[\s,]+/).map((l) => l.trim().toLowerCase()).filter(Boolean))];
    close([next.filter((l) => !current.includes(l)), current.filter((l) => !next.includes(l))]);
  };
  return (
    <DialogShell
      title={title}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="labels.submit">
            Save labels
          </button>
        </>
      }
    >
      <Field
        label="Labels"
        value={text}
        onChange={setText}
        hint="Words separated by spaces: money client-blocked gdpr"
        autoFocus
        testId="labels.field"
      />
    </DialogShell>
  );
}

/** Asks which space to move something to, or none (internal); the current one is checked. */
export function spacePicker(title: string, spaces: Space[], current: string | null, note?: string) {
  return (close: Close<{ value: string | null }>) => (
    <PickDialog
      title={title}
      note={note}
      back
      close={close}
      options={[
        {
          value: null as string | null,
          label: 'Internal',
          detail: 'Staff only',
          checked: current == null,
          icon: <Building size={20} aria-hidden />,
          testId: 'spaceTo.internal',
        },
        ...spaces.map((s) => ({
          value: s.id as string | null,
          label: s.name,
          detail: 'Its reporters and testers see it',
          checked: current === s.id,
          icon: <Building size={20} aria-hidden />,
          testId: `spaceTo.${s.id}`,
        })),
      ]}
    />
  );
}

/** Which item to wait for, and how far it must get: `[key, until]`. */
export function BlockDialog({ stack = false, close }: { stack?: boolean; close: Close<[string, string]> }) {
  const [key, setKey] = useState('');
  const [until, setUntil] = useState('merged');
  const [error, setError] = useState<string | null>(null);
  const choices = untilChoices.filter((u) => u !== 'stack' || stack);
  const submit = () => {
    const k = key.trim().toUpperCase();
    if (!/^[A-Z][A-Z0-9]{1,9}-[1-9][0-9]*(\.[1-9][0-9]*)?$/.test(k)) {
      setError('An item key, like AC-12 or AC-12.1');
      return;
    }
    close([k, until]);
  };
  return (
    <DialogShell
      title="Wait for an item"
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="block.submit">
            Wait
          </button>
        </>
      }
    >
      <Field label="Item" value={key} onChange={setKey} hint="AC-12" error={error} autoFocus testId="block.key" />
      <p className="small">Its build starts once that item is</p>
      <Segmented
        testId="block.until"
        value={until}
        onChange={setUntil}
        options={choices.map((u) => ({ value: u, label: humanize(u) }))}
      />
      {stack && (
        <p className="small" data-testid="block.stackNote">
          {until === 'stack'
            ? "Stack: a part of the same item; its build starts once that part's build passed, on that part's branch."
            : 'Stack is for a part of the same item that this one builds on.'}
        </p>
      )}
    </DialogShell>
  );
}
