// One filter of the board as a chip that opens a panel, drawn like the epic picker
// so every filter above the board looks and behaves the same: the chip names the
// filter and what is chosen, a cross clears it, and the panel lists the choices with a check,
// several at once where the filter takes several, with a search when the list is long. The
// panel is drawn on the page, not in the filter bar, which would clip it.

import { Check, ChevronDown, Search, X, type LucideIcon } from 'lucide-react';
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

export interface PickOption {
  value: string;
  label: string;
  icon?: ReactNode;
}

/** Above this many choices the panel offers a search. */
const searchFrom = 8;
const panelWidth = 280;

export function FilterPicker({
  icon: Icon,
  label,
  options,
  value,
  multi = false,
  allLabel,
  clearable = true,
  onChange,
  testId,
}: {
  icon: LucideIcon;
  /** The filter's name: "Kind", "Space". */
  label: string;
  options: PickOption[];
  /** What is chosen; empty is nothing (or `allLabel`). */
  value: string[];
  /** Several may be chosen; the panel stays open while choosing. */
  multi?: boolean;
  /** A first row that clears the choice ("Every space"), for a filter that takes one. */
  allLabel?: string;
  /** False for a filter that always holds one choice (the sort). */
  clearable?: boolean;
  onChange: (value: string[]) => void;
  testId: string;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const [place, setPlace] = useState<{ top: number; left: number } | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const listId = useId();
  const searchable = options.length >= searchFrom;

  const rows: PickOption[] = useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    const found = words.length ? options.filter((o) => words.every((w) => o.label.toLowerCase().includes(w))) : options;
    return allLabel && !words.length ? [{ value: '', label: allLabel }, ...found] : found;
  }, [options, query, allLabel]);
  const at = Math.max(0, Math.min(active, rows.length - 1));
  const chosen = options.filter((o) => value.includes(o.value));
  const isOn = (v: string) => (v === '' ? value.length === 0 : value.includes(v));

  const place_ = () => {
    const r = button.current?.getBoundingClientRect();
    if (!r) return;
    const width = Math.min(panelWidth, window.innerWidth - 16);
    setPlace({ top: r.bottom + 6, left: Math.max(8, Math.min(r.left, window.innerWidth - width - 8)) });
  };
  const show = () => {
    setQuery('');
    setActive(Math.max(0, rows.findIndex((o) => isOn(o.value))));
    place_();
    setOpen(true);
  };
  const close = (refocus = true) => {
    setOpen(false);
    if (refocus) button.current?.focus();
  };
  const choose = (v: string) => {
    if (!multi) {
      onChange(v === '' ? [] : [v]);
      close();
      return;
    }
    onChange(value.includes(v) ? value.filter((x) => x !== v) : [...value, v]);
  };

  useLayoutEffect(() => {
    if (!open) return;
    place_();
    const again = () => place_();
    window.addEventListener('resize', again);
    window.addEventListener('scroll', again, true);
    return () => {
      window.removeEventListener('resize', again);
      window.removeEventListener('scroll', again, true);
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    (search.current ?? panel.current)?.focus();
    const outside = (e: MouseEvent) => {
      const t = e.target as Node;
      if (!panel.current?.contains(t) && !button.current?.contains(t)) close(false);
    };
    document.addEventListener('mousedown', outside);
    return () => document.removeEventListener('mousedown', outside);
  }, [open]);

  const onKey = (e: KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      close();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      setActive(Math.min(rows.length - 1, at + 1));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setActive(Math.max(0, at - 1));
    } else if (e.key === 'Enter') {
      e.preventDefault();
      const o = rows[at];
      if (o) choose(o.value);
    } else if (e.key === 'Tab') {
      close(false);
    }
  };

  const summary = chosen.length === 0 ? null : chosen.length === 1 ? chosen[0].label : `${chosen[0].label} +${chosen.length - 1}`;
  const optionId = (i: number) => `${listId}-${i}`;

  return (
    <>
      <span className={`chip epic-picker-chip filter-picker${chosen.length && clearable ? ' selected' : ''}`}>
        <button
          ref={button}
          type="button"
          className="epic-picker-button"
          aria-haspopup="listbox"
          aria-expanded={open}
          aria-label={summary ? `${label}: ${chosen.map((c) => c.label).join(', ')}` : `Filter by ${label.toLowerCase()}`}
          onClick={() => (open ? close() : show())}
          onKeyDown={(e) => {
            if (!open && (e.key === 'ArrowDown' || e.key === 'Enter' || e.key === ' ')) {
              e.preventDefault();
              show();
            }
          }}
          data-testid={testId}
        >
          <Icon size={16} aria-hidden />
          {summary ? (
            <>
              {clearable && <span className="filter-picker-name">{label}:</span>}
              <span className="filter-picker-value">{summary}</span>
            </>
          ) : (
            <span>{allLabel && !clearable ? allLabel : label}</span>
          )}
          <ChevronDown size={16} aria-hidden className="filter-picker-caret" />
        </button>
        {summary && clearable && (
          <button
            type="button"
            className="epic-picker-clear"
            aria-label={`Clear ${label.toLowerCase()}`}
            title={`Clear ${label.toLowerCase()}`}
            onClick={() => onChange([])}
            data-testid={`${testId}.clear`}
          >
            <X size={14} aria-hidden />
          </button>
        )}
      </span>
      {open &&
        place &&
        createPortal(
          <div
            ref={panel}
            className="epic-picker"
            style={{ top: place.top, left: place.left, width: Math.min(panelWidth, window.innerWidth - 16) }}
            tabIndex={-1}
            onKeyDown={onKey}
            data-testid={`${testId}.panel`}
          >
            {searchable && (
              <label className="epic-picker-search">
                <Search size={16} aria-hidden />
                <input
                  ref={search}
                  type="search"
                  placeholder={`Find a ${label.toLowerCase()}`}
                  aria-label={`Find a ${label.toLowerCase()}`}
                  aria-controls={listId}
                  aria-activedescendant={rows[at] ? optionId(at) : undefined}
                  value={query}
                  onChange={(e) => {
                    setQuery(e.target.value);
                    setActive(0);
                  }}
                  data-testid={`${testId}.search`}
                />
              </label>
            )}
            <div
              id={listId}
              role="listbox"
              aria-label={label}
              aria-multiselectable={multi || undefined}
              className="epic-picker-list"
            >
              {rows.length === 0 && <div className="epic-picker-empty muted small">Nothing matches</div>}
              {rows.map((o, i) => {
                const on = isOn(o.value);
                return (
                  <div
                    key={o.value || '-all'}
                    id={optionId(i)}
                    role="option"
                    aria-selected={on}
                    data-index={i}
                    className={`epic-picker-option${i === at ? ' active' : ''}${on ? ' selected' : ''}${
                      o.value === '' ? ' filter-picker-all' : ''
                    }`}
                    onMouseEnter={() => setActive(i)}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={() => choose(o.value)}
                    data-testid={`${testId}.${o.value || 'all'}`}
                  >
                    {multi && (
                      <span className={`filter-picker-box${on ? ' on' : ''}`} aria-hidden>
                        {on && <Check size={12} strokeWidth={3} />}
                      </span>
                    )}
                    {o.icon && <span className="epic-picker-icon filter-picker-icon">{o.icon}</span>}
                    <span className="epic-picker-main epic-picker-title">{o.label}</span>
                    {!multi && <span className="epic-picker-check">{on && <Check size={16} aria-hidden />}</span>}
                  </div>
                );
              })}
            </div>
            {multi && value.length > 0 && (
              <div className="filter-picker-foot">
                <span className="muted small">{value.length} chosen</span>
                <button type="button" className="btn text" onClick={() => onChange([])} data-testid={`${testId}.none`}>
                  Clear
                </button>
              </div>
            )}
          </div>,
          document.body,
        )}
    </>
  );
}
