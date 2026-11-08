// The board's epic filter: a chip that opens a panel with every item, the items in
// no epic, and each epic with its colour, progress and what waits for the reader. The panel is
// drawn on the page, not in the filter bar, which scrolls sideways and would clip it.

import { Check, ChevronDown, CircleDashed, LayoutGrid, Search, Target, X } from 'lucide-react';
import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

import { epicClosed, type EpicFilter, type EpicProgress } from '../../api/models';
import { EpicBar } from '../../shared/ui/common';
import { EpicSwatch } from './epics';

/** An epic the picker offers: its key, title, progress, and how many of its cards the board holds. */
export interface EpicChoice {
  key: string;
  title: string;
  progress: EpicProgress | null;
  cards: number;
}

/** Above this many epics the panel offers a search. */
const searchFrom = 6;
const panelWidth = 360;

type Option = { value: 'all' | 'none' | string; label: string };

export function EpicPicker({
  value,
  epics,
  allCount,
  noneCount,
  onChange,
}: {
  value: EpicFilter;
  epics: EpicChoice[];
  /** Cards on the board with no epic filter. */
  allCount: number;
  /** Cards in no epic. */
  noneCount: number;
  /** `null` shows every item, `none` the items in no epic, a key that epic's. */
  onChange: (value: string | null) => void;
}) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [active, setActive] = useState(0);
  const [place, setPlace] = useState<{ top: number; left: number } | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const listId = useId();
  const current = value.kind === 'one' ? value.key : value.kind;
  const chosen = value.kind === 'one' ? epics.find((e) => e.key === value.key) : undefined;

  const shownEpics = useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (words.length === 0) return epics;
    return epics.filter((e) => {
      const text = `${e.key} ${e.title}`.toLowerCase();
      return words.every((w) => text.includes(w));
    });
  }, [epics, query]);
  const options: Option[] = useMemo(
    () => [
      ...(query.trim() ? [] : [
        { value: 'all', label: 'All items' },
        { value: 'none', label: 'Not in an epic' },
      ]),
      ...shownEpics.map((e) => ({ value: e.key, label: `${e.key} ${e.title}` })),
    ],
    [shownEpics, query],
  );

  // The active row, kept inside the list when a search shortens it.
  const at = Math.max(0, Math.min(active, options.length - 1));

  const place_ = () => {
    const r = button.current?.getBoundingClientRect();
    if (!r) return;
    const width = Math.min(panelWidth, window.innerWidth - 16);
    setPlace({ top: r.bottom + 6, left: Math.max(8, Math.min(r.left, window.innerWidth - width - 8)) });
  };

  const show = () => {
    setQuery('');
    setActive(Math.max(0, options.findIndex((o) => o.value === current)));
    place_();
    setOpen(true);
  };
  const close = (refocus = true) => {
    setOpen(false);
    if (refocus) button.current?.focus();
  };
  const choose = (v: string) => {
    onChange(v === 'all' ? null : v);
    close();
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

  useEffect(() => {
    if (!open) return;
    panel.current?.querySelector(`[data-index="${at}"]`)?.scrollIntoView?.({ block: 'nearest' });
  }, [at, open]);

  const onKey = (e: KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      close();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      setActive(Math.min(options.length - 1, at + 1));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setActive(Math.max(0, at - 1));
    } else if (e.key === 'Enter') {
      e.preventDefault();
      const o = options[at];
      if (o) choose(o.value);
    } else if (e.key === 'Tab') {
      close(false);
    }
  };

  const optionId = (i: number) => `${listId}-${i}`;
  const first = query.trim() ? 0 : 2;
  const row = (o: Option, i: number, body: ReactNode, testId: string) => {
    const selected = o.value === current;
    return (
      <div
        key={o.value}
        id={optionId(i)}
        role="option"
        aria-selected={selected}
        data-index={i}
        className={`epic-picker-option${i === at ? ' active' : ''}${selected ? ' selected' : ''}`}
        onMouseEnter={() => setActive(i)}
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => choose(o.value)}
        data-testid={testId}
      >
        {body}
        <span className="epic-picker-check">{selected && <Check size={16} aria-hidden />}</span>
      </div>
    );
  };

  return (
    <>
      <span className={`chip epic-picker-chip${value.kind === 'all' ? '' : ' selected'}`}>
        <button
          ref={button}
          type="button"
          className="epic-picker-button"
          aria-haspopup="listbox"
          aria-expanded={open}
          aria-label={
            value.kind === 'all' ? 'Filter by epic' : value.kind === 'none' ? 'Epic filter: not in an epic' : `Epic filter: ${value.key}`
          }
          onClick={() => (open ? close() : show())}
          onKeyDown={(e) => {
            if (!open && (e.key === 'ArrowDown' || e.key === 'Enter' || e.key === ' ')) {
              e.preventDefault();
              show();
            }
          }}
          data-testid="filter.epic"
        >
          {value.kind === 'one' ? (
            <>
              <EpicSwatch epicKey={value.key} />
              <span className="mono small strong">{value.key}</span>
              {chosen?.title && <span className="epic-picker-title">{chosen.title}</span>}
            </>
          ) : value.kind === 'none' ? (
            <>
              <CircleDashed size={16} aria-hidden /> Not in an epic
            </>
          ) : (
            <>
              <Target size={16} aria-hidden /> Epic
            </>
          )}
          <ChevronDown size={16} aria-hidden />
        </button>
        {value.kind !== 'all' && (
          <button
            type="button"
            className="epic-picker-clear"
            aria-label="Show every item"
            title="Show every item"
            onClick={() => onChange(null)}
            data-testid="filter.epic.clear"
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
            data-testid="filter.epic.panel"
          >
            {epics.length >= searchFrom && (
              <label className="epic-picker-search">
                <Search size={16} aria-hidden />
                <input
                  ref={search}
                  type="search"
                  placeholder="Find an epic"
                  aria-label="Find an epic"
                  aria-controls={listId}
                  aria-activedescendant={options[at] ? optionId(at) : undefined}
                  value={query}
                  onChange={(e) => {
                    setQuery(e.target.value);
                    setActive(0);
                  }}
                  data-testid="filter.epic.search"
                />
              </label>
            )}
            <div id={listId} role="listbox" aria-label="Epic filter" className="epic-picker-list">
              {!query.trim() && (
                <>
                  {row(
                    options[0],
                    0,
                    <>
                      <LayoutGrid size={16} aria-hidden className="epic-picker-icon" />
                      <span className="epic-picker-main">All items</span>
                      <span className="muted small">{allCount}</span>
                    </>,
                    'filter.epic.all',
                  )}
                  {row(
                    options[1],
                    1,
                    <>
                      <CircleDashed size={16} aria-hidden className="epic-picker-icon" />
                      <span className="epic-picker-main">Not in an epic</span>
                      <span className="muted small">{noneCount}</span>
                    </>,
                    'filter.epic.none',
                  )}
                  {epics.length > 0 && (
                    <div className="epic-picker-head small muted" role="presentation">
                      Epics <span>{epics.length}</span>
                    </div>
                  )}
                </>
              )}
              {shownEpics.map((e, n) =>
                row(
                  { value: e.key, label: `${e.key} ${e.title}` },
                  first + n,
                  <>
                    <EpicSwatch epicKey={e.key} />
                    <span className="epic-picker-main">
                      <span className="epic-picker-line">
                        <span className="mono small strong">{e.key}</span>
                        <span className="epic-picker-title">{e.title}</span>
                      </span>
                      {e.progress && (
                        <span className="epic-picker-line small muted">
                          <span className="epic-picker-bar">
                            <EpicBar progress={e.progress} />
                          </span>
                          {epicClosed(e.progress)} of {e.progress.total} closed
                          {e.progress.needsYou > 0 && <span className="epic-picker-needs"> · {e.progress.needsYou} need{e.progress.needsYou === 1 ? 's' : ''} you</span>}
                        </span>
                      )}
                    </span>
                    <span className="muted small" title="Cards on the board">
                      {e.cards}
                    </span>
                  </>,
                  `filter.epic.${e.key}`,
                ),
              )}
              {query.trim() && shownEpics.length === 0 && <p className="epic-picker-empty small muted">No epic matches “{query.trim()}”.</p>}
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
