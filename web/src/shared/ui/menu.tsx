import { useEffect, useRef, useState, type ReactNode } from 'react';
import type { LucideIcon } from 'lucide-react';

export type MenuEntry =
  | { divider: true }
  | {
      divider?: false;
      label: ReactNode;
      detail?: string;
      icon?: LucideIcon;
      onSelect?: () => void;
      testId?: string;
    };

/** A button that opens a list of entries; an entry without onSelect is shown, not chosen. */
export function Menu({
  icon: Icon,
  label,
  entries,
  testId,
}: {
  icon: LucideIcon;
  label: string;
  entries: MenuEntry[];
  testId?: string;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const outside = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) setOpen(false);
    };
    const escape = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('mousedown', outside);
    document.addEventListener('keydown', escape);
    return () => {
      document.removeEventListener('mousedown', outside);
      document.removeEventListener('keydown', escape);
    };
  }, [open]);
  return (
    <div className="menu" ref={ref}>
      <button
        type="button"
        className="icon-btn"
        title={label}
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
        data-testid={testId}
      >
        <Icon size={20} aria-hidden />
      </button>
      {open && (
        <div className="menu-list" role="menu">
          {entries.map((e, i) => {
            if (e.divider) return <hr key={i} />;
            const EntryIcon = e.icon;
            const body = (
              <>
                {EntryIcon && <EntryIcon size={20} aria-hidden />}
                <span className="menu-text">
                  <span>{e.label}</span>
                  {e.detail && <span className="muted small">{e.detail}</span>}
                </span>
              </>
            );
            return e.onSelect ? (
              <button
                key={i}
                type="button"
                role="menuitem"
                className="menu-item"
                data-testid={e.testId}
                onClick={() => {
                  setOpen(false);
                  e.onSelect?.();
                }}
              >
                {body}
              </button>
            ) : (
              <div key={i} className="menu-item static" data-testid={e.testId}>
                {body}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
