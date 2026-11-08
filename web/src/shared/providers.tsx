// The session, dialogs and toasts every screen reaches through hooks.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from 'react';
import { ApiError } from '../api/client';
import { FormatError, type Project } from '../api/models';
import { formatWait } from './lib/format';
import type { Session } from './session';

// ---- Session --------------------------------------------------------------------

const SessionContext = createContext<Session | null>(null);

export function SessionProvider({ session, children }: { session: Session; children: ReactNode }) {
  return <SessionContext.Provider value={session}>{children}</SessionContext.Provider>;
}

/** The session; the caller renders again whenever it changes. */
export function useSession(): Session {
  const session = useContext(SessionContext);
  if (!session) throw new Error('useSession outside SessionProvider');
  useSyncExternalStore(session.subscribe, () => session.version);
  return session;
}

/** The org's projects, read once and kept until a settings change invalidates them. */
export function useProjects(orgKey: string | null | undefined) {
  const session = useSession();
  return useQuery({
    queryKey: ['projects', orgKey],
    queryFn: () => session.request((api) => api.listProjects(orgKey!)),
    enabled: !!orgKey && session.isSignedIn,
    staleTime: Infinity,
  });
}

/** Org [orgKey]'s projects changed: they are read again where they show. */
export function useProjectsChanged(): (orgKey: string) => Promise<void> {
  const queries = useQueryClient();
  return useCallback(
    (orgKey: string) => queries.invalidateQueries({ queryKey: ['projects', orgKey] }),
    [queries],
  );
}

/** The chosen project's slug, while the org has it and more than one project. */
export function projectShown(projects: Project[] | undefined, choice: string | null): string | null {
  if (!projects || projects.length < 2) return null;
  return projects.find((p) => p.slug === choice)?.slug ?? null;
}

// ---- Dialogs --------------------------------------------------------------------

type Render = (close: (value?: unknown) => void) => ReactNode;

interface OpenDialog {
  id: number;
  render: Render;
  resolve: (value: unknown) => void;
  dismissible: boolean;
}

/** `dismissible: false` keeps the dialog up on Escape or a click outside (a secret shown once). */
export interface DialogOptions {
  dismissible?: boolean;
}

type OpenFn = <T>(
  render: (close: (value?: T) => void) => ReactNode,
  options?: DialogOptions,
) => Promise<T | undefined>;

const DialogContext = createContext<OpenFn | null>(null);

/** Shows dialogs on top of the page, one above the other. */
export function DialogProvider({ children }: { children: ReactNode }) {
  const [stack, setStack] = useState<OpenDialog[]>([]);
  const next = useRef(1);
  const open = useCallback<OpenFn>(
    <T,>(render: (close: (value?: T) => void) => ReactNode, options?: DialogOptions) =>
      new Promise<T | undefined>((resolve) => {
        const id = next.current++;
        const entry: OpenDialog = {
          id,
          render: render as Render,
          resolve: resolve as (v: unknown) => void,
          dismissible: options?.dismissible ?? true,
        };
        setStack((s) => [...s, entry]);
      }),
    [],
  );
  const close = (d: OpenDialog, value?: unknown) => {
    setStack((s) => s.filter((e) => e.id !== d.id));
    d.resolve(value);
  };
  return (
    <DialogContext.Provider value={open}>
      {children}
      {stack.map((d) => (
        <DialogFrame key={d.id} onDismiss={() => d.dismissible && close(d)}>
          {d.render((value) => close(d, value))}
        </DialogFrame>
      ))}
    </DialogContext.Provider>
  );
}

/** The backdrop; Escape or a click outside dismisses the dialog. */
function DialogFrame({ children, onDismiss }: { children: ReactNode; onDismiss: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const box = ref.current;
    const first = box?.querySelector<HTMLElement>('[autofocus], input, textarea, select, button');
    first?.focus();
    return () => previous?.focus?.();
  }, []);
  return (
    <div
      className="backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onDismiss();
      }}
      onKeyDown={(e) => {
        if (e.key === 'Escape') {
          e.stopPropagation();
          onDismiss();
        }
      }}
    >
      <div ref={ref} className="dialog" role="dialog" aria-modal="true">
        {children}
      </div>
    </div>
  );
}

/** Opens a dialog; resolves with what it closed with, undefined when dismissed. */
export function useDialog(): OpenFn {
  const open = useContext(DialogContext);
  if (!open) throw new Error('useDialog outside DialogProvider');
  return open;
}

// ---- Toasts -----------------------------------------------------------------------

const ToastContext = createContext<((message: string) => void) | null>(null);

/** A line at the bottom of the screen for a few seconds. */
export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<{ id: number; message: string }[]>([]);
  const next = useRef(1);
  const show = useCallback((message: string) => {
    const id = next.current++;
    setToasts((t) => [...t.slice(-2), { id, message }]);
    setTimeout(() => setToasts((t) => t.filter((e) => e.id !== id)), 4000);
  }, []);
  return (
    <ToastContext.Provider value={show}>
      {children}
      <div className="toasts" role="status" aria-live="polite">
        {toasts.map((t) => (
          <div key={t.id} className="toast">
            {t.message}
          </div>
        ))}
      </div>
    </ToastContext.Provider>
  );
}

export function useToast(): (message: string) => void {
  const show = useContext(ToastContext);
  if (!show) throw new Error('useToast outside ToastProvider');
  return show;
}

// ---- Errors -------------------------------------------------------------------------

export function errorMessage(error: unknown): string {
  if (error instanceof ApiError) {
    if (error.status !== 429) return error.message;
    return error.retryAfter != null
      ? `Too many attempts. Try again in ${formatWait(error.retryAfter)}.`
      : 'Too many attempts. An administrator must unlock this account.';
  }
  if (error instanceof FormatError) {
    return `The server sent a response the app cannot read (${error.message}).`;
  }
  return error instanceof Error ? error.message : String(error);
}

export const errorDetails = (error: unknown): string[] =>
  error instanceof ApiError ? error.details : [];

/** The message and a bullet per detail. */
export function ErrorBody({ error }: { error: unknown }) {
  const details = errorDetails(error);
  return (
    <div className="error-body">
      <p>{errorMessage(error)}</p>
      {details.length > 0 && (
        <ul>
          {details.map((d) => (
            <li key={d}>{d}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

/**
 * Shows an API error: the message, and each of its details in a dialog when there
 * are any (a 422 refusal). A 401 shows nothing: the session already went back to
 * the sign-in screen.
 */
export function useShowError(): (error: unknown) => Promise<void> {
  const dialog = useDialog();
  const toast = useToast();
  return useCallback(
    async (error: unknown) => {
      if (error instanceof ApiError && error.isUnauthenticated) return;
      if (errorDetails(error).length === 0) {
        toast(errorMessage(error));
        return;
      }
      await dialog<void>((close) => (
        <>
          <h2>Refused</h2>
          <div className="dialog-body">
            <ErrorBody error={error} />
          </div>
          <div className="dialog-actions">
            <button className="btn text" onClick={() => close()}>
              OK
            </button>
          </div>
        </>
      ));
    },
    [dialog, toast],
  );
}

/**
 * A busy flag and a runner that sets it while a write runs and shows its error
 * once the busy bar is gone. The runner resolves true when the write succeeded;
 * a second write while one runs is ignored (false).
 */
export function useBusy() {
  const [busy, setBusy] = useState(false);
  const showError = useShowError();
  const running = useRef(false);
  const run = useCallback(
    async (call: () => Promise<unknown>): Promise<boolean> => {
      if (running.current) return false;
      running.current = true;
      setBusy(true);
      let error: unknown = null;
      let failed = false;
      try {
        await call();
      } catch (e) {
        error = e;
        failed = true;
      } finally {
        running.current = false;
        setBusy(false);
      }
      if (failed) await showError(error);
      return !failed;
    },
    [showError],
  );
  return useMemo(() => ({ busy, run }), [busy, run]);
}
