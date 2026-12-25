// The form kit: every setting the board keeps as a JSON body (a routine, a
// connection, the chat file, the sort file) is edited as a form. Upload JSON fills the form
// from a file, Download JSON saves what it holds; nobody edits raw JSON in a text box.

import { Download, Plus, Upload, X } from 'lucide-react';
import { useId, useRef, useState, type ReactNode } from 'react';
import { microsToUsdText, usdToMicros, type Json } from '../../api/models';

/** A titled group of fields, with a line on what it is for. */
export function FormSection({
  title,
  description,
  actions,
  children,
  testId,
}: {
  title: string;
  description?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  testId?: string;
}) {
  return (
    <section className="form-section" data-testid={testId}>
      <div className="form-section-head">
        <div>
          <h3>{title}</h3>
          {description && <p className="muted small">{description}</p>}
        </div>
        {actions && <div className="wrap">{actions}</div>}
      </div>
      <div className="form-section-body">{children}</div>
    </section>
  );
}

/** Fields side by side on a wide screen, one under another on a narrow one. */
export const FormGrid = ({ children, columns = 2 }: { children: ReactNode; columns?: 2 | 3 }) => (
  <div className={`form-grid cols-${columns}`}>{children}</div>
);

/** A whole number; empty is null. */
export function NumberField({
  label,
  value,
  onChange,
  min,
  max,
  helper,
  error,
  testId,
}: {
  label: string;
  value: number | null;
  onChange: (value: number | null) => void;
  min?: number;
  max?: number;
  helper?: string;
  error?: string | null;
  testId?: string;
}) {
  const id = useId();
  return (
    <div className={`field${error ? ' invalid' : ''}`}>
      <label htmlFor={id}>{label}</label>
      <input
        id={id}
        type="number"
        inputMode="numeric"
        min={min}
        max={max}
        value={value ?? ''}
        onChange={(e) => {
          const t = e.target.value.trim();
          onChange(t === '' ? null : Math.trunc(Number(t)));
        }}
        data-testid={testId}
      />
      {(error || helper) && <div className={error ? 'field-error' : 'field-helper'}>{error || helper}</div>}
    </div>
  );
}

/** An amount in US dollars, kept as micro-dollars; empty is null. */
export function UsdField({
  label,
  micros,
  onChange,
  helper,
  testId,
}: {
  label: string;
  micros: number | null;
  onChange: (micros: number | null) => void;
  helper?: string;
  testId?: string;
}) {
  const id = useId();
  const [text, setText] = useState(micros == null ? '' : microsToUsdText(micros));
  const [error, setError] = useState<string | null>(null);
  return (
    <div className={`field${error ? ' invalid' : ''}`}>
      <label htmlFor={id}>{label}</label>
      <div className="icon-input">
        <span aria-hidden>$</span>
        <input
          id={id}
          inputMode="decimal"
          value={text}
          onChange={(e) => {
            const t = e.target.value;
            setText(t);
            if (t.trim() === '') {
              setError(null);
              onChange(null);
              return;
            }
            const m = usdToMicros(t);
            setError(m == null ? 'An amount in US dollars, such as 2.50.' : null);
            if (m != null) onChange(m);
          }}
          data-testid={testId}
        />
      </div>
      {(error || helper) && <div className={error ? 'field-error' : 'field-helper'}>{error || helper}</div>}
    </div>
  );
}

/** A switch with its label and what it does. */
export function Toggle({
  label,
  checked,
  onChange,
  helper,
  disabled,
  testId,
}: {
  label: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  helper?: string;
  /** While its change is being saved. */
  disabled?: boolean;
  testId?: string;
}) {
  return (
    <label className="toggle">
      <input
        type="checkbox"
        role="switch"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
        data-testid={testId}
      />
      <span className="toggle-track" aria-hidden />
      <span className="toggle-text">
        <span>{label}</span>
        {helper && <span className="field-helper">{helper}</span>}
      </span>
    </label>
  );
}

/** One choice of a few, as chips. */
export function ChoiceChips<T extends string>({
  label,
  options,
  value,
  onChange,
  testId,
}: {
  label?: string;
  options: { value: T; label: string }[];
  value: T;
  onChange: (value: T) => void;
  testId?: string;
}) {
  return (
    <div className="field" data-testid={testId}>
      {label && <span className="field-label">{label}</span>}
      <div className="wrap" role="radiogroup" aria-label={label}>
        {options.map((o) => (
          <button
            key={o.value}
            type="button"
            role="radio"
            aria-checked={value === o.value}
            className={`chip${value === o.value ? ' selected' : ''}`}
            onClick={() => onChange(o.value)}
            data-testid={testId ? `${testId}.${o.value}` : undefined}
          >
            {o.label}
          </button>
        ))}
      </div>
    </div>
  );
}

/** Any of several, as chips that toggle. */
export function MultiChips<T extends string>({
  label,
  options,
  values,
  onChange,
  helper,
  testId,
}: {
  label?: string;
  options: { value: T; label: string; title?: string }[];
  values: T[];
  onChange: (values: T[]) => void;
  helper?: string;
  testId?: string;
}) {
  const toggle = (v: T) => onChange(values.includes(v) ? values.filter((x) => x !== v) : [...values, v]);
  return (
    <div className="field" data-testid={testId}>
      {label && <span className="field-label">{label}</span>}
      <div className="wrap">
        {options.map((o) => (
          <button
            key={o.value}
            type="button"
            aria-pressed={values.includes(o.value)}
            className={`chip${values.includes(o.value) ? ' selected' : ''}`}
            title={o.title}
            onClick={() => toggle(o.value)}
            data-testid={testId ? `${testId}.${o.value}` : undefined}
          >
            {o.label}
          </button>
        ))}
      </div>
      {helper && <div className="field-helper">{helper}</div>}
    </div>
  );
}

/** A list of short texts (labels, arguments): type one and press Enter; each has its ×. */
export function StringList({
  label,
  values,
  onChange,
  placeholder,
  helper,
  mono = false,
  testId,
}: {
  label: string;
  values: string[];
  onChange: (values: string[]) => void;
  placeholder?: string;
  helper?: string;
  mono?: boolean;
  testId?: string;
}) {
  const id = useId();
  const [draft, setDraft] = useState('');
  const add = () => {
    const v = draft.trim();
    if (!v) return;
    onChange([...values, v]);
    setDraft('');
  };
  return (
    <div className="field" data-testid={testId}>
      <label htmlFor={id}>{label}</label>
      <div className="tag-input">
        {values.map((v, i) => (
          <span key={`${v}-${i}`} className={`chip static${mono ? ' mono' : ''}`}>
            {v}
            <button type="button" className="chip-remove" aria-label={`Remove ${v}`} onClick={() => onChange(values.filter((_, j) => j !== i))}>
              <X size={14} aria-hidden />
            </button>
          </span>
        ))}
        <input
          id={id}
          value={draft}
          placeholder={values.length === 0 ? placeholder : undefined}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ',') {
              e.preventDefault();
              add();
            } else if (e.key === 'Backspace' && draft === '' && values.length > 0) {
              onChange(values.slice(0, -1));
            }
          }}
          onBlur={add}
          className={mono ? 'mono' : undefined}
          data-testid={testId ? `${testId}.input` : undefined}
        />
      </div>
      {helper && <div className="field-helper">{helper}</div>}
    </div>
  );
}

/** Name and value pairs (headers, environment variables), each row editable and removable. */
export function KeyValueList({
  label,
  value,
  onChange,
  keyHint = 'Name',
  valueHint = 'Value',
  helper,
  addLabel = 'Add',
  testId,
}: {
  label: string;
  value: Record<string, string>;
  onChange: (value: Record<string, string>) => void;
  keyHint?: string;
  valueHint?: string;
  helper?: ReactNode;
  addLabel?: string;
  testId?: string;
}) {
  // Rows keep their order and an empty name while typed; the record drops empty names.
  const [rows, setRows] = useState<[string, string][]>(() => Object.entries(value));
  const set = (next: [string, string][]) => {
    setRows(next);
    onChange(Object.fromEntries(next.filter(([k]) => k.trim() !== '').map(([k, v]) => [k.trim(), v])));
  };
  return (
    <div className="field" data-testid={testId}>
      <span className="field-label">{label}</span>
      <div className="stack tight">
        {rows.map(([k, v], i) => (
          <div key={i} className="kv-row">
            <input
              aria-label={`${label}: name ${i + 1}`}
              className="mono"
              value={k}
              placeholder={keyHint}
              onChange={(e) => set(rows.map((r, j) => (j === i ? [e.target.value, r[1]] : r)))}
              data-testid={testId ? `${testId}.${i}.key` : undefined}
            />
            <input
              aria-label={`${label}: value ${i + 1}`}
              className="mono"
              value={v}
              placeholder={valueHint}
              onChange={(e) => set(rows.map((r, j) => (j === i ? [r[0], e.target.value] : r)))}
              data-testid={testId ? `${testId}.${i}.value` : undefined}
            />
            <button type="button" className="icon-btn" aria-label={`Remove ${k || 'row'}`} onClick={() => set(rows.filter((_, j) => j !== i))}>
              <X size={18} aria-hidden />
            </button>
          </div>
        ))}
        <div>
          <button type="button" className="btn text" onClick={() => set([...rows, ['', '']])} data-testid={testId ? `${testId}.add` : undefined}>
            <Plus size={16} aria-hidden /> {addLabel}
          </button>
        </div>
      </div>
      {helper && <div className="field-helper">{helper}</div>}
    </div>
  );
}

/**
 * Upload JSON (fills the form from a file) and Download JSON (saves what the form holds). A
 * file that is not a JSON object is refused with why; [onLoad] decides what of it the form
 * takes.
 */
export function JsonFileBar({
  value,
  fileName,
  onLoad,
  onError,
  testId = 'json',
}: {
  value: Json;
  fileName: string;
  onLoad: (json: Json) => void;
  onError: (message: string) => void;
  testId?: string;
}) {
  const input = useRef<HTMLInputElement>(null);
  const download = () => {
    const blob = new Blob([`${JSON.stringify(value, null, 2)}\n`], { type: 'application/json' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = fileName;
    a.click();
    URL.revokeObjectURL(url);
  };
  const read = async (file: File) => {
    try {
      const parsed: unknown = JSON.parse(await file.text());
      if (parsed == null || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error('not an object');
      onLoad(parsed as Json);
    } catch {
      onError(`${file.name} is not a JSON object.`);
    }
  };
  return (
    <div className="wrap">
      <input
        ref={input}
        type="file"
        accept="application/json,.json"
        hidden
        onChange={(e) => {
          const f = e.target.files?.[0];
          e.target.value = '';
          if (f) void read(f);
        }}
        data-testid={`${testId}.file`}
      />
      <button type="button" className="btn outlined" onClick={() => input.current?.click()} data-testid={`${testId}.upload`}>
        <Upload size={16} aria-hidden /> Upload JSON
      </button>
      <button type="button" className="btn text" onClick={download} data-testid={`${testId}.download`}>
        <Download size={16} aria-hidden /> Download JSON
      </button>
    </div>
  );
}

/** A list of entries each edited as a card, with Add and a remove per card. */
export function CardList<T>({
  items,
  onChange,
  render,
  make,
  addLabel,
  empty,
  testId,
}: {
  items: T[];
  onChange: (items: T[]) => void;
  render: (item: T, set: (item: T) => void, index: number) => ReactNode;
  make: () => T;
  addLabel: string;
  empty?: string;
  testId?: string;
}) {
  return (
    <div className="stack" data-testid={testId}>
      {items.length === 0 && empty && <p className="muted small">{empty}</p>}
      {items.map((item, i) => (
        <div key={i} className="card form-card" data-testid={testId ? `${testId}.${i}` : undefined}>
          <button
            type="button"
            className="icon-btn form-card-remove"
            aria-label="Remove"
            onClick={() => onChange(items.filter((_, j) => j !== i))}
            data-testid={testId ? `${testId}.${i}.remove` : undefined}
          >
            <X size={18} aria-hidden />
          </button>
          {render(item, (next) => onChange(items.map((x, j) => (j === i ? next : x))), i)}
        </div>
      ))}
      <div>
        <button type="button" className="btn outlined" onClick={() => onChange([...items, make()])} data-testid={testId ? `${testId}.add` : undefined}>
          <Plus size={16} aria-hidden /> {addLabel}
        </button>
      </div>
    </div>
  );
}

// ---- Editing a JSON file in place -----------------------------------------------------

/** The value at [path] of [json], or undefined. */
export function jsonAt(json: Json, path: string[]): unknown {
  let at: unknown = json;
  for (const k of path) {
    if (at == null || typeof at !== 'object' || Array.isArray(at)) return undefined;
    at = (at as Json)[k];
  }
  return at;
}

/**
 * [json] with [value] at [path], every other field kept as it was. Undefined removes the
 * field, and an object it leaves empty (a nested one, never [json] itself) goes with it, so
 * a field typed and cleared again leaves the file as it was.
 */
export function jsonWith(json: Json, path: string[], value: unknown): Json {
  const [head, ...rest] = path;
  if (head == null) return json;
  const next: Json = { ...json };
  if (rest.length === 0) {
    if (value === undefined) delete next[head];
    else next[head] = value;
    return next;
  }
  const child = next[head];
  const inner = jsonWith(child != null && typeof child === 'object' && !Array.isArray(child) ? (child as Json) : {}, rest, value);
  if (Object.keys(inner).length === 0 && value === undefined) delete next[head];
  else next[head] = inner;
  return next;
}

/** Whether two JSON values hold the same, whatever the order of their fields. */
export function sameJson(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (a == null || b == null || typeof a !== 'object' || typeof b !== 'object') return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  if (Array.isArray(a)) {
    const bs = b as unknown[];
    return a.length === bs.length && a.every((x, i) => sameJson(x, bs[i]));
  }
  const ak = Object.keys(a as Json);
  const bo = b as Json;
  return ak.length === Object.keys(bo).length && ak.every((k) => k in bo && sameJson((a as Json)[k], bo[k]));
}

/**
 * A form's hold on a JSON file: the loaded file with the form's edits laid over it, so a
 * field the form does not show is saved as it came. [replace] (Upload JSON) takes a whole
 * file and bumps [generation], which a form keys its fields by so they start from it.
 */
export function useJsonDraft(initial: Json) {
  const [state, setState] = useState({ draft: initial, generation: 0 });
  return {
    draft: state.draft,
    generation: state.generation,
    set: (path: string[], value: unknown) => setState((s) => ({ ...s, draft: jsonWith(s.draft, path, value) })),
    update: (change: (draft: Json) => Json) => setState((s) => ({ ...s, draft: change(s.draft) })),
    replace: (json: Json) => setState((s) => ({ draft: json, generation: s.generation + 1 })),
  };
}

const decimalText = (v: number | null) => (v == null ? '' : String(v));

/** A number that may have decimals (a threshold, a similarity); empty is null. */
export function DecimalField({
  label,
  value,
  onChange,
  min,
  max,
  helper,
  hint,
  testId,
}: {
  label: string;
  value: number | null;
  onChange: (value: number | null) => void;
  /** Inclusive bounds, said in the error when the number is outside them. */
  min?: number;
  max?: number;
  helper?: string;
  hint?: string;
  testId?: string;
}) {
  const id = useId();
  const [text, setText] = useState(decimalText(value));
  const [shown, setShown] = useState(value);
  // A value set from outside (another card removed above this one) shows its own text.
  if (value !== shown) {
    setShown(value);
    setText(decimalText(value));
  }
  const parsed = /^\d*\.?\d+$|^\d+\.$/.test(text.trim()) ? Number(text.trim()) : null;
  const error =
    text.trim() === ''
      ? null
      : parsed == null
        ? 'A number, such as 0.85.'
        : (min != null && parsed < min) || (max != null && parsed > max)
          ? `A number from ${min ?? 0} to ${max ?? '∞'}.`
          : null;
  return (
    <div className={`field${error ? ' invalid' : ''}`}>
      <label htmlFor={id}>{label}</label>
      <input
        id={id}
        inputMode="decimal"
        value={text}
        placeholder={hint}
        onChange={(e) => {
          const t = e.target.value;
          setText(t);
          const n = /^\d*\.?\d+$|^\d+\.$/.test(t.trim()) ? Number(t.trim()) : null;
          if (t.trim() === '') {
            setShown(null);
            onChange(null);
          } else if (n != null) {
            setShown(n);
            onChange(n);
          }
        }}
        data-testid={testId}
      />
      {(error || helper) && <div className={error ? 'field-error' : 'field-helper'}>{error || helper}</div>}
    </div>
  );
}

/** Rows of a few fields each (a model and its prices, a label and its criteria), with Add. */
export function RowList<T>({
  label,
  items,
  onChange,
  render,
  make,
  addLabel,
  helper,
  empty,
  testId,
}: {
  label: string;
  items: T[];
  onChange: (items: T[]) => void;
  /** The row's fields; they sit side by side, the remove button after them. */
  render: (item: T, set: (item: T) => void, index: number) => ReactNode;
  make: () => T;
  addLabel: string;
  helper?: ReactNode;
  empty?: string;
  testId?: string;
}) {
  return (
    <div className="field" data-testid={testId}>
      <span className="field-label">{label}</span>
      <div className="stack tight">
        {items.length === 0 && empty && <p className="muted small">{empty}</p>}
        {items.map((item, i) => (
          <div key={i} className="form-row" data-testid={testId ? `${testId}.${i}` : undefined}>
            <div className="form-row-fields">{render(item, (next) => onChange(items.map((x, j) => (j === i ? next : x))), i)}</div>
            <button
              type="button"
              className="icon-btn"
              aria-label={`${label}: remove row ${i + 1}`}
              onClick={() => onChange(items.filter((_, j) => j !== i))}
              data-testid={testId ? `${testId}.${i}.remove` : undefined}
            >
              <X size={18} aria-hidden />
            </button>
          </div>
        ))}
        <div>
          <button type="button" className="btn text" onClick={() => onChange([...items, make()])} data-testid={testId ? `${testId}.add` : undefined}>
            <Plus size={16} aria-hidden /> {addLabel}
          </button>
        </div>
      </div>
      {helper && <div className="field-helper">{helper}</div>}
    </div>
  );
}
