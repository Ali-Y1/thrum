import { AtSign, KeyRound, Lock, Mountain, ShieldCheck } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { passkeysSupported, signWithPasskey } from '../../shared/lib/passkeys';
import type { PendingSignIn } from '../../shared/session';
import { Spinner } from '../../shared/ui/common';
import { ErrorBody, useSession } from '../../shared/providers';

/** Email and password, for the board that served this page: there is no server to choose. */
export function SignInScreen() {
  const session = useSession();
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [missing, setMissing] = useState<{ email?: string; password?: string }>({});
  const [pending, setPending] = useState<PendingSignIn | null>(null);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const found = {
      email: email.trim() ? undefined : 'Your email is required.',
      password: password ? undefined : 'Your password is required.',
    };
    setMissing(found);
    if (found.email || found.password) return;
    setBusy(true);
    setError(null);
    try {
      const next = await session.signIn(email.trim(), password);
      if (next) {
        setPassword('');
        setPending(next);
        setBusy(false);
      }
    } catch (err) {
      setError(err);
      setBusy(false);
    }
  };

  if (pending) return <SecondStep pending={pending} onBack={() => setPending(null)} />;

  const notice = session.notice;
  return (
    <main className="sign-in">
      <form className="sign-in-form" onSubmit={(e) => void submit(e)} noValidate>
        <Mountain className="brand-icon" size={40} aria-hidden />
        <h1>thrum</h1>
        <p className="muted">Sign in to follow and move your items.</p>
        <IconField icon={<AtSign size={18} />} label="Email" error={missing.email}>
          <input
            type="email"
            autoComplete="username"
            value={email}
            onChange={(e) => setEmail(e.target.value)}
            data-testid="signin.email"
            aria-label="Email"
          />
        </IconField>
        <IconField icon={<Lock size={18} />} label="Password" error={missing.password}>
          <input
            type="password"
            autoComplete="current-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            data-testid="signin.password"
            aria-label="Password"
          />
        </IconField>
        {error != null ? (
          <div className="error-text">
            <ErrorBody error={error} />
          </div>
        ) : (
          notice && <p className="error-text">{notice}</p>
        )}
        <button type="submit" className="btn filled wide" disabled={busy} data-testid="signin.submit">
          {busy ? <Spinner size={18} /> : 'Sign in'}
        </button>
      </form>
    </main>
  );
}

/** The password was right: a passkey or a code finishes the sign-in. */
function SecondStep({ pending, onBack }: { pending: PendingSignIn; onBack: () => void }) {
  const session = useSession();
  const [code, setCode] = useState('');
  const [missing, setMissing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const hasPasskey = pending.methods.includes('passkey');
  const hasTotp = pending.methods.includes('totp');
  const hasRecovery = pending.methods.includes('recovery_code');
  const takesCode = hasTotp || hasRecovery;

  /** Runs one attempt; a success leaves this screen by itself. */
  const attempt = async (call: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await call();
    } catch (e) {
      setError(e);
      setBusy(false);
    }
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const typed = code.trim();
    setMissing(!typed);
    if (typed) void attempt(() => session.finishSignIn(pending, { code: typed }));
  };

  const withPasskey = () =>
    void attempt(async () => {
      const options = await session.passkeyChallenge(pending);
      await session.finishSignIn(pending, { passkey: await signWithPasskey(options) });
    });

  const label = hasTotp && hasRecovery ? 'Authenticator or recovery code' : hasTotp ? 'Authenticator code' : 'Recovery code';
  return (
    <main className="sign-in">
      <form className="sign-in-form" onSubmit={submit} noValidate>
        <ShieldCheck className="brand-icon" size={40} aria-hidden />
        <h1>Second step</h1>
        <p className="muted">Your password was right. Prove it is you with a second factor.</p>
        {hasPasskey &&
          (passkeysSupported() ? (
            <button
              type="button"
              className={`btn wide ${takesCode ? 'tonal' : 'filled'}`}
              disabled={busy}
              onClick={withPasskey}
              data-testid="signin.passkey"
            >
              <KeyRound size={18} aria-hidden /> Use a passkey
            </button>
          ) : (
            <p className="small muted" data-testid="signin.nopasskey">
              This browser cannot use passkeys here.
            </p>
          ))}
        {takesCode && (
          <IconField icon={<Lock size={18} />} label={label} error={missing ? 'Enter a code.' : undefined}>
            <input
              type="text"
              autoComplete="one-time-code"
              autoFocus
              spellCheck={false}
              value={code}
              onChange={(e) => setCode(e.target.value)}
              data-testid="signin.code"
              aria-label={label}
            />
          </IconField>
        )}
        {error != null && (
          <div className="error-text">
            <ErrorBody error={error} />
          </div>
        )}
        {takesCode && (
          <button type="submit" className="btn filled wide" disabled={busy} data-testid="signin.verify">
            {busy ? <Spinner size={18} /> : 'Continue'}
          </button>
        )}
        <button type="button" className="btn text wide" onClick={onBack} data-testid="signin.back">
          Start again
        </button>
      </form>
    </main>
  );
}

function IconField({
  icon,
  label,
  error,
  children,
}: {
  icon: React.ReactNode;
  label: string;
  error?: string;
  children: React.ReactNode;
}) {
  return (
    <label className={`field icon-field${error ? ' invalid' : ''}`}>
      <span className="field-label">{label}</span>
      <span className="icon-input">
        {icon}
        {children}
      </span>
      {error && <span className="field-error">{error}</span>}
    </label>
  );
}
