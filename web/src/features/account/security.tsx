// A person's own account: password, second factors, recovery codes, where they are signed
// in and what happened lately. Anything that protects the account asks for the
// password again, and for a code when the board wants one. The board holds someone who must
// enrol here until they have a factor; then they go back where they were heading.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Bot, Copy, KeyRound, Laptop, Plus, ShieldCheck, Smartphone, Terminal, Trash2 } from 'lucide-react';
import { useState } from 'react';
import { useLocation, useNavigate } from 'react-router-dom';
import { ApiError } from '../../api/client';
import {
  humanize,
  type AccountSession,
  type AuthEvent,
  type Confirm,
  type MfaStatus,
  type Passkey,
  type PasskeyAdded,
  type TotpSetup,
} from '../../api/models';
import { formatAge, formatTime } from '../../shared/lib/format';
import { createPasskey, passkeysSupported } from '../../shared/lib/passkeys';
import { passwordProblem, passwordRule } from '../../shared/lib/passwords';
import { AccountMenu, Secret } from './account';
import { BackButton } from '../../shared/ui/back';
import { IconButton, QueryView, Readable, Section, Tag, TopBar } from '../../shared/ui/common';
import { ConfirmDialog, DialogShell, Field } from '../../shared/ui/dialogs';
import { ErrorBody, useBusy, useDialog, useSession, useShowError, useToast } from '../../shared/providers';

type Close<T> = (value?: T) => void;

const securityKey = ['security'];

/** The board's event names, in words. An unknown one still reads as a sentence. */
const eventLabels: Record<string, string> = {
  signed_in: 'Signed in',
  sign_in_failed: 'Failed sign-in',
  signed_out: 'Signed out',
  factor_failed: 'Wrong second-factor code',
  password_changed: 'Password changed',
  totp_enabled: 'Authenticator app added',
  totp_removed: 'Authenticator app removed',
  passkey_added: 'Passkey added',
  passkey_removed: 'Passkey removed',
  recovery_code_used: 'Recovery code used',
  recovery_codes_renewed: 'Recovery codes renewed',
  session_ended: 'A session was ended',
  sessions_ended: 'Every other session was ended',
  membership_ended: 'Removed from an organization',
  device_approved: 'A terminal was approved',
  device_denied: 'A terminal was denied',
  refresh_reused: 'A phone sign-in was used from two places and ended',
};

export const eventLabel = (kind: string): string => eventLabels[kind] ?? humanize(kind);

export function SecurityScreen() {
  const session = useSession();
  const held = session.mustEnrol;
  const status = useQuery({
    queryKey: [...securityKey, 'mfa'],
    queryFn: () => session.request((api) => api.mfaStatus()),
  });
  return (
    <div className="page">
      <TopBar
        leading={held ? undefined : <BackButton />}
        title={<h1>Account security</h1>}
        actions={<AccountMenu />}
      />
      <div className="page-body">
        <Readable width={720}>
          <div className="stack">
            {held && (
              <p className="callout" role="status" data-testid="security.held">
                This board asks you to set up a second factor before you continue: a passkey or an
                authenticator app.
              </p>
            )}
            <QueryView query={status}>
              {(mfa) =>
                mfa.hasPassword ? (
                  <>
                    <PasswordSection />
                    <FactorSections mfa={mfa} />
                  </>
                ) : (
                  <p className="callout" role="status" data-testid="security.no-password">
                    You sign in through your product&apos;s link, so this account has no password or
                    second factor to manage here.
                  </p>
                )
              }
            </QueryView>
            <SessionsSection />
            <EventsSection />
          </div>
        </Readable>
      </div>
    </div>
  );
}

// ---- Confirming who is asking -----------------------------------------------------

/**
 * The code half of a confirmation: `attempt` runs a change with whatever code is typed, and
 * a `factor_required` refusal brings the field up, so the person can send it again.
 */
export function useFactorCode() {
  const [code, setCode] = useState('');
  const [asked, setAsked] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const attempt = async (call: (code: string | undefined) => Promise<void>) => {
    if (busy) return;
    const typed = code.trim() || undefined;
    if (asked && !typed) {
      setError(new Error('Enter a code.'));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await call(typed);
    } catch (e) {
      if (e instanceof ApiError && e.isFactorRequired) {
        setAsked(true);
        // The first time is the board asking; after that the code was wrong.
        if (typed) setError(e);
        setCode('');
      } else {
        // The code stays: whatever was refused spent nothing the retry still needs, since a
        // proved code counts for 15 minutes and the board then does not look at another.
        setError(e);
      }
    } finally {
      setBusy(false);
    }
  };
  return { code, setCode, asked, error, setError, busy, attempt };
}

export type FactorCode = ReturnType<typeof useFactorCode>;

export function CodeField({ factor }: { factor: FactorCode }) {
  if (!factor.asked) return null;
  return (
    <Field
      label="Code"
      value={factor.code}
      onChange={factor.setCode}
      helper="From your authenticator, or a recovery code, which this uses up."
      autoComplete="one-time-code"
      autoFocus
      testId="identity.code"
    />
  );
}

export const Failure = ({ error }: { error: unknown }) =>
  error != null ? (
    <div className="error-text" data-testid="identity.error">
      <ErrorBody error={error} />
    </div>
  ) : null;

export function PasswordField({ value, onChange, error }: { value: string; onChange: (v: string) => void; error?: string | null }) {
  return (
    <Field
      label="Your password"
      type="password"
      value={value}
      onChange={onChange}
      error={error}
      autoComplete="current-password"
      autoFocus
      testId="identity.password"
    />
  );
}

/** Asks for the password (and a code when needed), runs [run] with them and closes with what it answered. */
function ConfirmIdentityDialog<T>({
  title,
  body,
  action,
  run,
  close,
}: {
  title: string;
  body?: string;
  action: string;
  run: (confirm: Confirm) => Promise<T>;
  close: Close<{ value: T }>;
}) {
  const factor = useFactorCode();
  const [password, setPassword] = useState('');
  const [missing, setMissing] = useState(false);
  const submit = () => {
    setMissing(!password);
    if (!password) return;
    void factor.attempt(async (code) => close({ value: await run({ password, code }) }));
  };
  return (
    <DialogShell
      title={title}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" disabled={factor.busy} onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" disabled={factor.busy} data-testid="identity.submit">
            {action}
          </button>
        </>
      }
    >
      {body && <p>{body}</p>}
      <PasswordField value={password} onChange={setPassword} error={missing ? 'Your password is required.' : null} />
      <CodeField factor={factor} />
      <Failure error={factor.error} />
    </DialogShell>
  );
}

/** Opens a confirmation; resolves with what its action answered, undefined when dismissed. */
function useConfirmIdentity() {
  const dialog = useDialog();
  return <T,>(options: { title: string; body?: string; action: string; run: (confirm: Confirm) => Promise<T> }) =>
    dialog<{ value: T }>((close) => <ConfirmIdentityDialog {...options} close={close} />);
}

/**
 * After a factor changed: the page reads again, the board says whether it still holds this
 * person, [codes] are shown once, and someone just released goes where they were heading.
 */
function useFactorChanged() {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const showError = useShowError();
  const navigate = useNavigate();
  const location = useLocation();
  return async (codes: string[] | null) => {
    const wasHeld = session.mustEnrol;
    void queries.invalidateQueries({ queryKey: securityKey });
    try {
      await session.refreshEnrolment();
    } catch (e) {
      await showError(e);
    }
    if (codes) {
      await dialog<void>((close) => <RecoveryCodesDialog codes={codes} close={close} />, { dismissible: false });
    }
    if (wasHeld && !session.mustEnrol) {
      const from = (location.state as { from?: string } | null)?.from ?? '/';
      navigate(from, { replace: true });
    }
  };
}

// ---- Password ---------------------------------------------------------------------

function PasswordSection() {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const toast = useToast();
  const change = async () => {
    const done = await dialog<boolean>((close) => <ChangePasswordDialog close={close} />);
    if (!done) return;
    void queries.invalidateQueries({ queryKey: securityKey });
    toast('Password changed. Your other sessions ended.');
  };
  return (
    <Section title="Password" testId="security.password">
      <div className="card list-row">
        <span className="row-card-text">
          <span>Signed in as {session.user?.email}</span>
          <span className="small muted">Changing it ends every other session.</span>
        </span>
        <button type="button" className="btn outlined" onClick={() => void change()} data-testid="password.change">
          Change
        </button>
      </div>
    </Section>
  );
}

function ChangePasswordDialog({ close }: { close: Close<boolean> }) {
  const session = useSession();
  const factor = useFactorCode();
  const [current, setCurrent] = useState('');
  const [next, setNext] = useState('');
  const [again, setAgain] = useState('');
  const [errors, setErrors] = useState<{ current?: string | null; next?: string | null; again?: string | null }>({});
  const submit = () => {
    const found = {
      current: current ? null : 'Your password is required.',
      next: passwordProblem(next),
      again: next === again ? null : 'The two new passwords differ.',
    };
    setErrors(found);
    if (found.current || found.next || found.again) return;
    void factor.attempt(async (code) => {
      await session.request((api) => api.changePassword(current, next, code));
      close(true);
    });
  };
  return (
    <DialogShell
      title="Change password"
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" disabled={factor.busy} onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" disabled={factor.busy} data-testid="password.submit">
            Change password
          </button>
        </>
      }
    >
      <Field
        label="Current password"
        type="password"
        value={current}
        onChange={setCurrent}
        error={errors.current}
        autoComplete="current-password"
        autoFocus
        testId="password.current"
      />
      <Field
        label="New password"
        type="password"
        value={next}
        onChange={setNext}
        error={errors.next}
        helper={passwordRule}
        autoComplete="new-password"
        testId="password.new"
      />
      <Field
        label="New password again"
        type="password"
        value={again}
        onChange={setAgain}
        error={errors.again}
        autoComplete="new-password"
        testId="password.again"
      />
      <CodeField factor={factor} />
      <Failure error={factor.error} />
    </DialogShell>
  );
}

// ---- Second factors ----------------------------------------------------------------

function FactorSections({ mfa }: { mfa: MfaStatus }) {
  const hasFactor = mfa.totp || mfa.passkeys.length > 0;
  return (
    <>
      <TotpSection mfa={mfa} />
      <PasskeysSection mfa={mfa} />
      {hasFactor && <RecoverySection left={mfa.recoveryCodes} />}
    </>
  );
}

function TotpSection({ mfa }: { mfa: MfaStatus }) {
  const session = useSession();
  const dialog = useDialog();
  const confirm = useConfirmIdentity();
  const changed = useFactorChanged();
  const toast = useToast();

  const setUp = async () => {
    const begun = await confirm<TotpSetup>({
      title: 'Add an authenticator app',
      action: 'Continue',
      run: (c) => session.request((api) => api.beginTotp(c)),
    });
    if (!begun) return;
    const done = await dialog<{ codes: string[] | null }>(
      (close) => <TotpDialog setup={begun.value} close={close} />,
      { dismissible: false },
    );
    if (done) {
      toast('Authenticator app added. Your other sessions ended.');
      await changed(done.codes);
    }
  };

  const remove = async () => {
    const done = await confirm<void>({
      title: 'Remove the authenticator app',
      body: lastFactor(mfa, 'totp')
        ? 'This is your last second factor: your password alone will sign you in, and your recovery codes stop working.'
        : 'Your other sessions end.',
      action: 'Remove',
      run: (c) => session.request((api) => api.removeTotp(c)),
    });
    if (done) await changed(null);
  };

  if (!mfa.totp && !mfa.totpAvailable) {
    return (
      <Section title="Authenticator app" testId="security.totp">
        <p className="small muted" data-testid="totp.unavailable">
          Not available: the board has no secrets key (THRUM_SECRETS_KEY) to seal the app's seed with.
        </p>
      </Section>
    );
  }
  return (
    <Section title="Authenticator app" testId="security.totp">
      <div className="card list-row">
        <span className="row-card-text">
          <span>{mfa.totp ? 'On' : 'Off'}</span>
          <span className="small muted">A six-digit code from an app on your phone. Works from every client.</span>
        </span>
        {mfa.totp ? (
          <button type="button" className="btn outlined" onClick={() => void remove()} data-testid="totp.remove">
            Remove
          </button>
        ) : (
          <button type="button" className="btn outlined" onClick={() => void setUp()} data-testid="totp.add">
            Set up
          </button>
        )}
      </div>
    </Section>
  );
}

/** Whether removing [gone] leaves the account with no factor. */
function lastFactor(mfa: MfaStatus, gone: 'totp' | Passkey): boolean {
  const totp = gone === 'totp' ? false : mfa.totp;
  const passkeys = mfa.passkeys.filter((p) => p !== gone).length;
  return !totp && passkeys === 0;
}

/**
 * A QR code from the board's rows, drawn here: the seed in it goes to no other service.
 * Always dark on white with its quiet zone, or scanners fail on a dark theme.
 */
export function QrCode({ rows, label, testId = 'totp.qr' }: { rows: string[]; label: string; testId?: string }) {
  const quiet = 4;
  const size = rows.length + quiet * 2;
  const cells = rows.flatMap((row, y) =>
    [...row].flatMap((cell, x) => (cell === '1' ? [`M${x + quiet} ${y + quiet}h1v1h-1z`] : [])),
  );
  return (
    <svg className="qr" viewBox={`0 0 ${size} ${size}`} role="img" aria-label={label} shapeRendering="crispEdges" data-testid={testId}>
      <rect width={size} height={size} fill="#ffffff" />
      <path d={cells.join('')} fill="#000000" />
    </svg>
  );
}

function TotpDialog({ setup, close }: { setup: TotpSetup; close: Close<{ codes: string[] | null }> }) {
  const session = useSession();
  const [code, setCode] = useState('');
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    const typed = code.trim();
    if (!typed) {
      setError(new Error('Enter the code your app shows.'));
      return;
    }
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const { recoveryCodes } = await session.request((api) => api.confirmTotp(typed));
      close({ codes: recoveryCodes });
    } catch (e) {
      setError(e);
      setBusy(false);
    }
  };
  return (
    <DialogShell
      title="Add an authenticator app"
      width={460}
      onSubmit={() => void submit()}
      actions={
        <>
          <button type="button" className="btn text" disabled={busy} onClick={() => close()}>
            Cancel
          </button>
          <button type="submit" className="btn filled" disabled={busy} data-testid="totp.confirm">
            Turn on
          </button>
        </>
      }
    >
      <p>Scan this with your authenticator app, or type the setup key into it, then enter the code it shows.</p>
      <QrCode rows={setup.qr} label="QR code for your authenticator app" />
      <Secret label="Setup key" value={setup.secret} />
      <Field
        label="Code from your app"
        value={code}
        onChange={setCode}
        autoComplete="one-time-code"
        autoFocus
        testId="totp.code"
      />
      <Failure error={error} />
    </DialogShell>
  );
}

function PasskeysSection({ mfa }: { mfa: MfaStatus }) {
  const session = useSession();
  const dialog = useDialog();
  const confirm = useConfirmIdentity();
  const changed = useFactorChanged();
  const toast = useToast();
  const supported = passkeysSupported();

  const add = async () => {
    const added = await dialog<PasskeyAdded>((close) => <NewPasskeyDialog close={close} />);
    if (!added) return;
    toast(`Passkey ${added.name} added. Your other sessions ended.`);
    await changed(added.recoveryCodes);
  };

  const remove = async (p: Passkey) => {
    const done = await confirm<void>({
      title: `Remove passkey ${p.name}`,
      body: lastFactor(mfa, p)
        ? 'This is your last second factor: your password alone will sign you in, and your recovery codes stop working.'
        : 'Your other sessions end.',
      action: 'Remove',
      run: (c) => session.request((api) => api.removePasskey(p.id, c)),
    });
    if (done) await changed(null);
  };

  if (!mfa.passkeysAvailable && mfa.passkeys.length === 0) {
    return (
      <Section title="Passkeys" testId="security.passkeys">
        <p className="small muted" data-testid="passkeys.unavailable">
          Not available: passkeys are bound to the board's address, and it has none set (THRUM_PUBLIC_URL).
        </p>
      </Section>
    );
  }
  const canAdd = mfa.passkeysAvailable && supported;
  return (
    <Section
      title="Passkeys"
      testId="security.passkeys"
      trailing={
        canAdd && (
          <button type="button" className="btn text compact" onClick={() => void add()} data-testid="passkey.add">
            <Plus size={18} aria-hidden /> Add
          </button>
        )
      }
    >
      <div className="stack tight">
        {mfa.passkeys.length === 0 && <p className="small muted">The strongest second factor: it cannot be phished.</p>}
        {!mfa.passkeysAvailable && (
          <p className="small muted" data-testid="passkeys.unavailable">
            No new passkey can be added: the board has no address set (THRUM_PUBLIC_URL).
          </p>
        )}
        {mfa.passkeysAvailable && !supported && (
          <p className="small muted" data-testid="passkeys.unsupported">
            This browser cannot create passkeys here.
          </p>
        )}
        {mfa.passkeys.map((p) => (
          <div key={p.id} className="card list-row" data-testid={`passkey.${p.id}`}>
            <KeyRound size={22} aria-hidden />
            <span className="row-card-text">
              <span>{p.name}</span>
              <span className="small muted">
                Added {formatTime(p.createdAt)} · {p.lastUsedAt ? `used ${formatAge(p.lastUsedAt)}` : 'never used'}
              </span>
            </span>
            <IconButton
              icon={Trash2}
              label={`Remove passkey ${p.name}`}
              onClick={() => void remove(p)}
              testId={`passkey.${p.id}.remove`}
            />
          </div>
        ))}
      </div>
    </Section>
  );
}

function NewPasskeyDialog({ close }: { close: Close<PasskeyAdded> }) {
  const session = useSession();
  const factor = useFactorCode();
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [errors, setErrors] = useState<{ name?: string | null; password?: string | null }>({});
  const submit = () => {
    const label = name.trim();
    const found = {
      name: !label ? 'A passkey needs a name.' : [...label].length > 60 ? 'At most 60 characters.' : null,
      password: password ? null : 'Your password is required.',
    };
    setErrors(found);
    if (found.name || found.password) return;
    void factor.attempt(async (code) => {
      const options = await session.request((api) => api.passkeyOptions({ password, code }));
      const credential = await createPasskey(options);
      close(await session.request((api) => api.addPasskey(label, credential)));
    });
  };
  return (
    <DialogShell
      title="Add a passkey"
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" disabled={factor.busy} onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" disabled={factor.busy} data-testid="passkey.submit">
            Continue
          </button>
        </>
      }
    >
      <Field
        label="Name"
        value={name}
        onChange={setName}
        hint="Work laptop"
        error={errors.name}
        autoFocus
        testId="passkey.name"
      />
      <PasswordField value={password} onChange={setPassword} error={errors.password} />
      <CodeField factor={factor} />
      <Failure error={factor.error} />
    </DialogShell>
  );
}

function RecoverySection({ left }: { left: number }) {
  const session = useSession();
  const confirm = useConfirmIdentity();
  const changed = useFactorChanged();
  const renew = async () => {
    const renewed = await confirm<string[]>({
      title: 'Renew recovery codes',
      body: 'You get ten new codes, and the old ones stop working.',
      action: 'Renew',
      run: (c) => session.request((api) => api.renewRecoveryCodes(c)),
    });
    if (renewed) await changed(renewed.value);
  };
  return (
    <Section title="Recovery codes" testId="security.recovery">
      <div className="card list-row">
        <span className="row-card-text">
          <span data-testid="recovery.left">{left} left</span>
          <span className="small muted">The way back in if you lose your passkey or authenticator.</span>
        </span>
        <button type="button" className="btn outlined" onClick={() => void renew()} data-testid="recovery.renew">
          Renew
        </button>
      </div>
    </Section>
  );
}

/** Recovery codes, shown this once: the dialog stays until they say they saved them. */
function RecoveryCodesDialog({ codes, close }: { codes: string[]; close: () => void }) {
  const toast = useToast();
  const [saved, setSaved] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(codes.join('\n'));
      toast('Copied');
    } catch {
      toast('The browser refused: select the codes and copy them by hand.');
    }
  };
  return (
    <DialogShell
      title="Save your recovery codes"
      width={460}
      onSubmit={() => saved && close()}
      actions={
        <button type="submit" className="btn filled" disabled={!saved} data-testid="recovery.done">
          Done
        </button>
      }
    >
      <p>
        Each code works once, when you cannot use your passkey or authenticator. <strong>They are shown this once.</strong>{' '}
        Keep them somewhere safe, away from this device.
      </p>
      <ol className="recovery-codes" data-testid="recovery.codes">
        {codes.map((c) => (
          <li key={c}>{c}</li>
        ))}
      </ol>
      <button type="button" className="btn outlined" onClick={() => void copy()} data-testid="recovery.copy">
        <Copy size={18} aria-hidden /> Copy all codes
      </button>
      <label className="check-row">
        <input type="checkbox" checked={saved} onChange={(e) => setSaved(e.target.checked)} data-testid="recovery.saved" />
        <span>I have saved these codes</span>
      </label>
    </DialogShell>
  );
}

// ---- Sessions and events -----------------------------------------------------------

function SessionsSection() {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const toast = useToast();
  const { busy, run } = useBusy();
  const sessions = useQuery({
    queryKey: [...securityKey, 'sessions'],
    queryFn: () => session.request((api) => api.listSessions()),
  });
  const reload = () => void queries.invalidateQueries({ queryKey: securityKey });

  const end = async (s: AccountSession) => {
    if (await run(() => session.request((api) => api.endSession(s.id)))) {
      reload();
      toast('Session ended.');
    }
  };

  const endOthers = async () => {
    const sure = await dialog<boolean>((close) => (
      <ConfirmDialog
        title="End every other session"
        body="Every device but this one is signed out."
        action="End them"
        close={close}
        testId="sessions.confirm"
      />
    ));
    if (sure && (await run(() => session.request((api) => api.endOtherSessions())))) {
      reload();
      toast('Other sessions ended.');
    }
  };

  const others = (sessions.data ?? []).filter((s) => !s.current).length;
  return (
    <Section
      title="Sessions"
      testId="security.sessions"
      trailing={
        others > 0 && (
          <button
            type="button"
            className="btn text compact"
            disabled={busy}
            onClick={() => void endOthers()}
            data-testid="sessions.endothers"
          >
            End all others
          </button>
        )
      }
    >
      <QueryView query={sessions}>
        {(list) => (
          <div className="stack tight">
            {list.map((s) => (
              <div key={s.id} className="card list-row" data-testid={`session.${s.id}`}>
                {s.kind === 'device' ? (
                  <Terminal size={22} aria-hidden />
                ) : s.kind === 'phone' ? (
                  <Smartphone size={22} aria-hidden />
                ) : s.kind === 'mcp' ? (
                  <Bot size={22} aria-hidden />
                ) : (
                  <Laptop size={22} aria-hidden />
                )}
                <span className="row-card-text">
                  <span className="ellipsis" title={s.userAgent ?? undefined}>
                    {s.kind === 'device'
                      ? (s.name ?? 'A terminal')
                      : s.kind === 'phone'
                        ? (s.name ?? 'A phone')
                        : s.kind === 'mcp'
                          ? (s.name ?? 'An MCP client')
                          : (s.userAgent ?? 'Unknown device')}
                  </span>
                  <span className="small muted">
                    {[s.ip, `last seen ${formatAge(s.lastSeenAt)}`, `until ${formatTime(s.expiresAt)}`]
                      .filter(Boolean)
                      .join(' · ')}
                  </span>
                </span>
                {s.kind === 'device' && <Tag testId={`session.${s.id}.terminal`}>Terminal</Tag>}
                {s.kind === 'mcp' && <Tag testId={`session.${s.id}.mcp`}>MCP client</Tag>}
                {s.kind === 'phone' && <Tag testId={`session.${s.id}.phone`}>Phone</Tag>}
                {s.current ? (
                  <Tag tone="primary" testId={`session.${s.id}.current`}>
                    This session
                  </Tag>
                ) : (
                  <button
                    type="button"
                    className="btn text compact"
                    disabled={busy}
                    onClick={() => void end(s)}
                    data-testid={`session.${s.id}.end`}
                  >
                    End
                  </button>
                )}
              </div>
            ))}
          </div>
        )}
      </QueryView>
    </Section>
  );
}

function EventsSection() {
  const session = useSession();
  const events = useQuery({
    queryKey: [...securityKey, 'events'],
    queryFn: () => session.request((api) => api.listAuthEvents()),
  });
  return (
    <Section title="Recent activity" testId="security.events">
      <QueryView query={events}>
        {(list) =>
          list.length === 0 ? (
            <p className="small muted">Nothing yet.</p>
          ) : (
            <ul className="auth-events">
              {list.map((e, i) => (
                <EventRow key={i} event={e} />
              ))}
            </ul>
          )
        }
      </QueryView>
    </Section>
  );
}

function EventRow({ event: e }: { event: AuthEvent }) {
  return (
    <li>
      <ShieldCheck size={18} aria-hidden />
      <span className="row-card-text">
        <span>{eventLabel(e.kind)}</span>
        <span className="small muted ellipsis" title={e.userAgent ?? undefined}>
          {[formatTime(e.at), e.ip, e.userAgent].filter(Boolean).join(' · ')}
        </span>
      </span>
    </li>
  );
}
