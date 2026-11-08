// A terminal asking to sign in: `thrumctl login` shows a code and this page's
// address, `/#/device?code=BCDFGHJK`. The person checks what asks, compares the code with
// their terminal's, and approves it with their password (and a code when the board wants one),
// or denies it.

import { useQuery } from '@tanstack/react-query';
import { Terminal } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { useSearchParams } from 'react-router-dom';
import { ApiError } from '../../api/client';
import type { DeviceRequest } from '../../api/models';
import { formatAge, formatTime } from '../../shared/lib/format';
import { AccountMenu } from './account';
import { BackButton } from '../../shared/ui/back';
import { QueryView, Readable, Section, TopBar } from '../../shared/ui/common';
import { Field } from '../../shared/ui/dialogs';
import { ErrorBody, useSession } from '../../shared/providers';
import { CodeField, Failure, PasswordField, useFactorCode } from './security';

const GONE = 'This request expired or was already decided. Run `thrumctl login` again.';

export function DeviceScreen() {
  const [params, setParams] = useSearchParams();
  const code = params.get('code')?.trim() ?? '';
  return (
    <div className="page">
      <TopBar leading={<BackButton />} title={<h1>Sign in a terminal</h1>} actions={<AccountMenu />} />
      <div className="page-body">
        <Readable width={560}>
          {code ? (
            <Request key={code} code={code} />
          ) : (
            <TypeCode onCode={(typed) => setParams({ code: typed }, { replace: true })} />
          )}
        </Readable>
      </div>
    </div>
  );
}

function TypeCode({ onCode }: { onCode: (code: string) => void }) {
  const [typed, setTyped] = useState('');
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (typed.trim()) onCode(typed.trim());
  };
  return (
    <Section title="The code your terminal shows" testId="device.type">
      <form className="stack" onSubmit={submit}>
        <Field label="Code" value={typed} onChange={setTyped} mono autoFocus testId="device.code" />
        <div>
          <button type="submit" className="btn filled" data-testid="device.find">
            Continue
          </button>
        </div>
      </form>
    </Section>
  );
}

function Request({ code }: { code: string }) {
  const session = useSession();
  const [done, setDone] = useState<'approved' | 'denied' | null>(null);
  const request = useQuery({
    queryKey: ['device', code],
    queryFn: () => session.request((api) => api.deviceRequest(code)),
    retry: false,
  });
  if (done) {
    return (
      <p className="callout" role="status" data-testid={`device.${done}`}>
        {done === 'approved'
          ? 'Approved. Go back to your terminal: it is signed in.'
          : 'Denied. The terminal is told so, and is not signed in.'}
      </p>
    );
  }
  if (request.error instanceof ApiError && request.error.status === 404) {
    return (
      <p className="callout" role="status" data-testid="device.gone">
        {GONE}
      </p>
    );
  }
  return (
    <QueryView query={request}>
      {(found) => <Decide code={code} request={found} onDone={setDone} />}
    </QueryView>
  );
}

function Decide({
  code,
  request,
  onDone,
}: {
  code: string;
  request: DeviceRequest;
  onDone: (done: 'approved' | 'denied') => void;
}) {
  const session = useSession();
  const factor = useFactorCode();
  const [password, setPassword] = useState('');
  const [missing, setMissing] = useState(false);
  const [denyError, setDenyError] = useState<unknown>(null);

  const approve = (e: FormEvent) => {
    e.preventDefault();
    setMissing(!password);
    if (!password) return;
    void factor.attempt(async (typed) => {
      try {
        await session.request((api) => api.approveDevice(code, { password, code: typed }));
      } catch (err) {
        if (err instanceof ApiError && err.status === 404) throw new Error(GONE, { cause: err });
        throw err;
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
      setDenyError(err instanceof ApiError && err.status === 404 ? new Error(GONE, { cause: err }) : err);
    }
  };

  return (
    <Section title="A terminal asks to sign in as you" testId="device.request">
      <form className="stack" onSubmit={approve} noValidate>
        <div className="card list-row">
          <Terminal size={22} aria-hidden />
          <span className="row-card-text">
            <span data-testid="device.name">{request.name}</span>
            <span className="small muted">
              {[request.ip, request.userAgent, `asked ${formatAge(request.createdAt)}`, `until ${formatTime(request.expiresAt)}`]
                .filter(Boolean)
                .join(' · ')}
            </span>
          </span>
        </div>
        <p className="mono" style={{ fontSize: '1.75rem', letterSpacing: '0.15em' }} data-testid="device.usercode">
          {request.userCode}
        </p>
        <p className="callout warning">
          Approve only if you started this in your own terminal just now, and it shows this code. The
          terminal can then use the board as you for weeks, but cannot change your password, second
          factors or sessions.
        </p>
        <PasswordField value={password} onChange={setPassword} error={missing ? 'Your password is required.' : null} />
        <CodeField factor={factor} />
        <Failure error={factor.error} />
        {denyError != null && (
          <div className="error-text" data-testid="device.denyerror">
            <ErrorBody error={denyError} />
          </div>
        )}
        <div className="row">
          <button type="submit" className="btn filled" disabled={factor.busy} data-testid="device.approve">
            Approve
          </button>
          <button
            type="button"
            className="btn text"
            disabled={factor.busy}
            onClick={() => void deny()}
            data-testid="device.deny"
          >
            Deny
          </button>
        </div>
      </form>
    </Section>
  );
}
