// Sign in a phone: the board makes a pairing and this page shows it as a QR code. The
// phone scans it and asks to sign in; this page sees the request, the person compares the code
// the phone shows and approves it with their password (and a code when the board wants one), or
// denies it. The QR code holds no credential: only the approval here signs the phone in.

import { useQuery } from '@tanstack/react-query';
import { Smartphone } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { ApiError } from '../../api/client';
import type { DeviceRequest } from '../../api/models';
import { formatAge, formatTime } from '../../shared/lib/format';
import { AccountMenu } from './account';
import { BackButton } from '../../shared/ui/back';
import { QueryView, Readable, Section, TopBar } from '../../shared/ui/common';
import { ErrorBody, useSession } from '../../shared/providers';
import { CodeField, Failure, PasswordField, QrCode, useFactorCode } from './security';

/** How often the page asks whether a phone has scanned the code. */
export const PAIRING_POLL_MS = 2000;

const GONE = 'This code expired, or the request was already decided.';

export function PhoneScreen() {
  // Each round is a new pairing: after one expires, or to sign in another phone.
  const [round, setRound] = useState(0);
  return (
    <div className="page">
      <TopBar leading={<BackButton />} title={<h1>Sign in a phone</h1>} actions={<AccountMenu />} />
      <div className="page-body">
        <Readable width={560}>
          <Pairing key={round} round={round} again={() => setRound((r) => r + 1)} />
        </Readable>
      </div>
    </div>
  );
}

function Pairing({ round, again }: { round: number; again: () => void }) {
  const session = useSession();
  const [done, setDone] = useState<'approved' | 'denied' | null>(null);
  const pairing = useQuery({
    queryKey: ['phone-pairing', 'new', round],
    queryFn: () => session.request((api) => api.createPairing()),
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const id = pairing.data?.id;
  const status = useQuery({
    queryKey: ['phone-pairing', 'status', id],
    queryFn: () => session.request((api) => api.pairing(id!)),
    enabled: id != null && done == null,
    retry: false,
    refetchInterval: (query) => (query.state.data?.status === 'waiting' ? PAIRING_POLL_MS : false),
    refetchOnWindowFocus: false,
  });

  const newCode = (
    <button type="button" className="btn tonal" onClick={again} data-testid="phone.again">
      {done ? 'Sign in another phone' : 'Show a new code'}
    </button>
  );
  if (done) {
    return (
      <div className="stack">
        <p className="callout" role="status" data-testid={`phone.${done}`}>
          {done === 'approved'
            ? 'Approved. Your phone is signed in.'
            : 'Denied. The phone is told so, and is not signed in.'}
        </p>
        <div>{newCode}</div>
      </div>
    );
  }
  const decided = status.data?.status;
  if (
    (status.error instanceof ApiError && status.error.status === 404) ||
    decided === 'approved' ||
    decided === 'denied'
  ) {
    return (
      <div className="stack">
        <p className="callout" role="status" data-testid="phone.gone">
          {GONE}
        </p>
        <div>{newCode}</div>
      </div>
    );
  }
  return (
    <QueryView query={pairing}>
      {(made) =>
        status.data?.status === 'asked' && status.data.request ? (
          <Decide request={status.data.request} onDone={setDone} />
        ) : (
          <Section title="Scan this with the thrum app" testId="phone.show">
            <div className="stack">
              <QrCode rows={made.qr} label="QR code to sign in the thrum app" testId="phone.qr" />
              <p>
                Open thrum on your phone and choose <strong>Scan to sign in</strong>. The code only
                lets the phone ask: you approve it here next.
              </p>
              <p className="small muted" data-testid="phone.expires">
                The code works once, until {formatTime(made.expiresAt)}.
              </p>
              {status.error != null && (
                <div className="error-text">
                  <ErrorBody error={status.error} />
                </div>
              )}
            </div>
          </Section>
        )
      }
    </QueryView>
  );
}

function Decide({ request, onDone }: { request: DeviceRequest; onDone: (done: 'approved' | 'denied') => void }) {
  const session = useSession();
  const factor = useFactorCode();
  const [password, setPassword] = useState('');
  const [missing, setMissing] = useState(false);
  const [denyError, setDenyError] = useState<unknown>(null);
  const code = request.userCode;
  const gone = (err: unknown) => (err instanceof ApiError && err.status === 404 ? new Error(GONE, { cause: err }) : err);

  const approve = (e: FormEvent) => {
    e.preventDefault();
    setMissing(!password);
    if (!password) return;
    void factor.attempt(async (typed) => {
      try {
        await session.request((api) => api.approveDevice(code, { password, code: typed }));
      } catch (err) {
        throw gone(err);
      }
      onDone('approved');
    });
  };

  const deny = async () => {
    setDenyError(null);
    try {
      await session.request((api) => api.denyDevice(code));
      onDone('denied');
    } catch (err) {
      setDenyError(gone(err));
    }
  };

  return (
    <Section title="A phone asks to sign in as you" testId="phone.request">
      <form className="stack" onSubmit={approve} noValidate>
        <div className="card list-row">
          <Smartphone size={22} aria-hidden />
          <span className="row-card-text">
            <span data-testid="phone.name">{request.name}</span>
            <span className="small muted">
              {[request.ip, request.userAgent, `asked ${formatAge(request.createdAt)}`, `until ${formatTime(request.expiresAt)}`]
                .filter(Boolean)
                .join(' · ')}
            </span>
          </span>
        </div>
        <p className="mono" style={{ fontSize: '1.75rem', letterSpacing: '0.15em' }} data-testid="phone.usercode">
          {code}
        </p>
        <p className="callout warning">
          Approve only if this is your phone, in your hand, and it shows this code. It then stays
          signed in as you until it is unused for 90 days, and you can end it under Account
          security.
        </p>
        <PasswordField value={password} onChange={setPassword} error={missing ? 'Your password is required.' : null} />
        <CodeField factor={factor} />
        <Failure error={factor.error} />
        {denyError != null && (
          <div className="error-text" data-testid="phone.denyerror">
            <ErrorBody error={denyError} />
          </div>
        )}
        <div className="row">
          <button type="submit" className="btn filled" disabled={factor.busy} data-testid="phone.approve">
            Approve
          </button>
          <button type="button" className="btn text" disabled={factor.busy} onClick={() => void deny()} data-testid="phone.deny">
            Deny
          </button>
        </div>
      </form>
    </Section>
  );
}
