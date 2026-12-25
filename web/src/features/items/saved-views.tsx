// Saved views: tabs above the board, each a name over the board's filters (its
// address). "Everything" shows every space and project with no other filter; a view applies its
// filters and stays the active tab (`?tab=<id>`) while the reader narrows further, marked as
// changed until its filters are saved again or put back. Staff also read the org's shared
// views, first, and may share their own. Kept by the board, so the tabs follow the person to
// every device; a view preference, not item data.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { LayoutGrid, MoreHorizontal, Plus, Users } from 'lucide-react';
import { useState } from 'react';
import type { SavedView } from '../../api/models';
import { ConfirmDialog, DialogShell, Field } from '../../shared/ui/dialogs';
import { Toggle } from '../../shared/ui/forms';
import { Menu, type MenuEntry } from '../../shared/ui/menu';
import { useDialog, useSession, useShowError } from '../../shared/providers';

export const viewsKey = (orgKey: string) => ['views', orgKey];

/** The two filter sets are the same, whatever their keys' order. */
export function sameFilter(a: Record<string, string>, b: Record<string, string>): boolean {
  const ka = Object.keys(a);
  return ka.length === Object.keys(b).length && ka.every((k) => b[k] === a[k]);
}

export function ViewTabs({
  orgKey,
  staff,
  current,
  everything,
  tab,
  onApply,
}: {
  orgKey: string;
  staff: boolean;
  /** The board's filters as they stand, as a view would keep them. */
  current: Record<string, string>;
  /** What "Everything" shows. */
  everything: Record<string, string>;
  /** The tab the address names (`?tab=`), if any. */
  tab: string | null;
  /** Show [view]'s filters, or Everything for null. */
  onApply: (view: SavedView | null) => void;
}) {
  const session = useSession();
  const dialog = useDialog();
  const showError = useShowError();
  const queries = useQueryClient();
  const views = useQuery({
    queryKey: viewsKey(orgKey),
    queryFn: () => session.request((api) => api.listViews(orgKey)),
    staleTime: 30_000,
  });
  const list = views.data ?? [];
  // The tab the address names, else the first view whose filters are the board's.
  const active =
    (tab != null ? list.find((v) => v.id === tab) : list.find((v) => sameFilter(v.filter, current))) ?? null;
  const onEverything = active == null && sameFilter(everything, current);
  const changed = active != null && !sameFilter(active.filter, current);

  const run = async <T,>(work: () => Promise<T>): Promise<T | undefined> => {
    try {
      return await work();
    } catch (e) {
      await showError(e);
      return undefined;
    } finally {
      await queries.invalidateQueries({ queryKey: viewsKey(orgKey) });
    }
  };

  const saveNew = async () => {
    const answer = await dialog<{ name: string; shared: boolean }>((close) => (
      <ViewDialog title="Save view" submitLabel="Save" staff={staff} close={close} />
    ));
    if (!answer) return;
    const made = await run(() => session.request((api) => api.createView(orgKey, { ...answer, filter: current })));
    if (made) onApply(made);
  };

  const entries = (v: SavedView): MenuEntry[] => {
    const strip = list.filter((o) => o.shared === v.shared);
    const at = strip.findIndex((o) => o.id === v.id);
    // Moves renumber the strip from 0, so positions stay distinct.
    const move = (by: number) => async () => {
      const order = [...strip];
      order.splice(at, 1);
      order.splice(at + by, 0, v);
      await run(async () => {
        for (const [i, o] of order.entries()) {
          if (o.position !== i) await session.request((api) => api.updateView(orgKey, o.id, { position: i }));
        }
      });
    };
    const out: MenuEntry[] = [];
    if (changed) {
      out.push(
        {
          label: `Save changes to ${v.name}`,
          onSelect: () => void run(() => session.request((api) => api.updateView(orgKey, v.id, { filter: current }))),
          testId: 'views.update',
        },
        { label: 'Put its filters back', onSelect: () => onApply(v), testId: 'views.revert' },
        { divider: true },
      );
    }
    out.push({
      label: 'Rename',
      testId: 'views.rename',
      onSelect: () =>
        void (async () => {
          const answer = await dialog<{ name: string; shared: boolean }>((close) => (
            <ViewDialog title="Rename view" submitLabel="Rename" staff={false} initialName={v.name} close={close} />
          ));
          if (answer) await run(() => session.request((api) => api.updateView(orgKey, v.id, { name: answer.name })));
        })(),
    });
    if (staff) {
      out.push({
        icon: Users,
        label: v.shared ? 'Make it mine only' : 'Share with staff',
        testId: 'views.share',
        onSelect: () => void run(() => session.request((api) => api.updateView(orgKey, v.id, { shared: !v.shared }))),
      });
    }
    if (at > 0) out.push({ label: 'Move left', onSelect: () => void move(-1)(), testId: 'views.left' });
    if (at < strip.length - 1) out.push({ label: 'Move right', onSelect: () => void move(1)(), testId: 'views.right' });
    out.push({ divider: true });
    out.push({
      label: 'Remove',
      testId: 'views.remove',
      onSelect: () =>
        void (async () => {
          const sure = await dialog<boolean>((close) => (
            <ConfirmDialog
              title={`Remove ${v.name}?`}
              body={v.shared ? 'Every staff member loses this tab. The items stay as they are.' : 'Only the tab goes; the items stay as they are.'}
              action="Remove"
              close={close}
              testId="views.remove.confirm"
            />
          ));
          if (!sure) return;
          await run(() => session.request((api) => api.deleteView(orgKey, v.id)));
          if (active?.id === v.id) onApply(null);
        })(),
    });
    return out;
  };

  return (
    <div className="view-tabs" role="tablist" aria-label="Saved views" data-testid="views">
      <button
        type="button"
        role="tab"
        aria-selected={onEverything}
        className={`view-tab${onEverything ? ' active' : ''}`}
        onClick={() => onApply(null)}
        data-testid="views.everything"
      >
        <LayoutGrid size={14} aria-hidden /> Everything
      </button>
      {list.map((v) => {
        const on = active?.id === v.id;
        return (
          <span key={v.id} className={`view-tab-wrap${on ? ' active' : ''}`}>
            <button
              type="button"
              role="tab"
              aria-selected={on}
              className={`view-tab${on ? ' active' : ''}`}
              onClick={() => onApply(v)}
              title={v.shared ? 'Shared with staff' : undefined}
              data-testid={`views.tab.${v.name}`}
            >
              {v.shared && <Users size={14} aria-label="shared" />}
              {v.name}
              {on && changed && (
                <span className="view-tab-changed" title="Filters changed since it was saved" data-testid="views.changed">
                  •
                </span>
              )}
            </button>
            {on && <Menu icon={MoreHorizontal} label={`${v.name}: view actions`} entries={entries(v)} testId="views.menu" />}
          </span>
        );
      })}
      <button type="button" className="view-tab add" onClick={() => void saveNew()} data-testid="views.save">
        <Plus size={14} aria-hidden /> Save view
      </button>
    </div>
  );
}

/** A view's name, and for staff whether it is shared; closes with both. */
function ViewDialog({
  title,
  submitLabel,
  staff,
  initialName = '',
  close,
}: {
  title: string;
  submitLabel: string;
  staff: boolean;
  initialName?: string;
  close: (value?: { name: string; shared: boolean }) => void;
}) {
  const [name, setName] = useState(initialName);
  const [shared, setShared] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const submit = () => {
    const n = name.trim();
    if (!n) return setError('A view needs a name.');
    if ([...n].length > 60) return setError('At most 60 characters.');
    close({ name: n, shared });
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
          <button type="submit" className="btn filled" data-testid="views.dialog.submit">
            {submitLabel}
          </button>
        </>
      }
    >
      <Field label="Name" value={name} onChange={setName} error={error} autoFocus testId="views.dialog.name" />
      {staff && (
        <Toggle
          label="Share with staff"
          helper="Every staff member of the org gets this tab."
          checked={shared}
          onChange={setShared}
          testId="views.dialog.shared"
        />
      )}
    </DialogShell>
  );
}
