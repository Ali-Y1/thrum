// An MCP client asking to use the board as the person (Claude Code, claude.ai): the board's
// OAuth endpoint sends the browser here, `/#/connect?request=<id>`. The person checks what asks
// and where it sends them back, and approves it with their password (and a code when the board
// wants one), or denies it; either way the browser goes back to the client.

import { useQuery } from '@tanstack/react-query';
import { Bot } from 'lucide-react';
import { useState, type FormEvent } from 'react';
import { useSearchParams } from 'react-router-dom';
import { ApiError } from '../../api/client';
import type { ConnectRequest } from '../../api/models';
import { formatAge, formatTime } from '../../shared/lib/format';
import { AccountMenu } from './account';
import { BackButton } from '../../shared/ui/back';
import { QueryView, Readable, Section, TopBar } from '../../shared/ui/common';
import { ErrorBody, useSession } from '../../shared/providers';
import { CodeField, Failure, PasswordField, useFactorCode } from './security';

const GONE = 'This request expired or was already decided. Connect again from your MCP client.';

/** Where the browser leaves for once decided; an object so a test can watch it. */
export const connectNavigation = {
  leave(url: string) {
    window.location.assign(url);
  },
};

/** Where a redirect URI goes, as a person reads it: a program on this computer, or a site. */
export function destination(uri: string): string {
  try {
    const url = new URL(uri);
    if (['localhost', '127.0.0.1', '[::1]'].includes(url.hostname)) return 'a program on this computer';
    return url.host;
  } catch {
    return uri;
  }
}

export function ConnectScreen() {
  const [params] = useSearchParams();
  const id = params.get('request')?.trim() ?? '';
  return (
    <div className="page">
      <TopBar leading={<BackButton />} title={<h1>Connect an MCP client</h1>} actions={<AccountMenu />} />
      <div className="page-body">
        <Readable width={560}>
          {id ? (
            <Request key={id} id={id} />
          ) : (
            <p className="callout" role="status" data-testid="connect.gone">
              {GONE}
            </p>
          )}
        </Readable>
      </div>
    </div>
  );
}

function Request({ id }: { id: string }) {
  const session = useSession();
  const [done, setDone] = useState<'approved' | 'denied' | null>(null);
  const request = useQuery({
    queryKey: ['connect', id],
    queryFn: () => session.request((api) => api.connectRequest(id)),
    retry: false,
  });
  if (done) {
    return (
      <p className="callout" role="status" data-testid={`connect.${done}`}>
        {done === 'approved'
          ? 'Approved. Going back to your MCP client: it is connected.'
          : 'Denied. Going back to your MCP client, which is told so.'}
      </p>
    );
  }
  if (request.error instanceof ApiError && request.error.status === 404) {
    return (
      <p className="callout" role="status" data-testid="connect.gone">
        {GONE}
      </p>
    );
  }
  return (
    <QueryView query={request}>{(found) => <Decide request={found} onDone={setDone} />}</QueryView>
  );
}

function Decide({
  request,
  onDone,
}: {
  request: ConnectRequest;
  onDone: (done: 'approved' | 'denied') => void;
}) {
  const session = useSession();
  const factor = useFactorCode();
  const [password, setPassword] = useState('');
  const [missing, setMissing] = useState(false);
  const [denyError, setDenyError] = useState<unknown>(null);
  const gone = (err: unknown) =>
    err instanceof ApiError && err.status === 404 ? new Error(GONE, { cause: err }) : err;

  const approve = (e: FormEvent) => {
    e.preventDefault();
    setMissing(!password);
    if (!password) return;
    void factor.attempt(async (typed) => {
      let back: string;
      try {
        back = await session.request((api) => api.approveConnect(request.id, { password, code: typed }));
      } catch (err) {
        throw gone(err);
      }
      onDone('approved');
      connectNavigation.leave(back);
    });
  };

  const deny = async () => {
    setDenyError(null);
    try {
      const back = await session.request((api) => api.denyConnect(request.id));
      onDone('denied');
      connectNavigation.leave(back);
    } catch (err) {
      setDenyError(gone(err));
    }
  };

  return (
    <Section title="An MCP client asks to use the board as you" testId="connect.request">
      <form className="stack" onSubmit={approve} noValidate>
        <div className="card list-row">
          <Bot size={22} aria-hidden />
          <span className="row-card-text">
            <span data-testid="connect.name">{request.clientName}</span>
            <span className="small muted">
              {[request.ip, request.userAgent, `asked ${formatAge(request.createdAt)}`, `until ${formatTime(request.expiresAt)}`]
                .filter(Boolean)
                .join(' · ')}
            </span>
          </span>
        </div>
        <p>
          It sends you back to <strong data-testid="connect.destination">{destination(request.redirectUri)}</strong>.
        </p>
        <p className="callout warning">
          Approve only if you just asked your own MCP client to connect to this board. The name is what
          the client calls itself. Once approved, it acts on the board as you for weeks: it searches,
          reads, files and comments, and, if you are staff, approves, moves, sends back, answers
          decisions and triages items in your name. It sees only what you see. It cannot change the
          org's settings, your password, second factors or sessions. You can end it under Sessions.
        </p>
        <PasswordField value={password} onChange={setPassword} error={missing ? 'Your password is required.' : null} />
        <CodeField factor={factor} />
        <Failure error={factor.error} />
        {denyError != null && (
          <div className="error-text" data-testid="connect.denyerror">
            <ErrorBody error={denyError} />
          </div>
        )}
        <div className="row">
          <button type="submit" className="btn filled" disabled={factor.busy} data-testid="connect.approve">
            Approve
          </button>
          <button
            type="button"
            className="btn text"
            disabled={factor.busy}
            onClick={() => void deny()}
            data-testid="connect.deny"
          >
            Deny
          </button>
        </div>
      </form>
    </Section>
  );
}
