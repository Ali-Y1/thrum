import { cleanup, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import {
  accountSessionJson,
  authEventJson,
  deviceSessionJson,
  mcpSessionJson,
  itemJson,
  meJson,
  mfaStatusJson,
  orgJson,
  passkeyJson,
  projectJson,
  summaryJson,
  userJson,
} from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { eventLabel, QrCode } from './security';

afterEach(() => {
  cleanup();
  Object.defineProperty(navigator, 'credentials', { configurable: true, value: undefined });
});

const strong = 'a long enough passphrase';

const securityBoard = (mfa = mfaStatusJson()) =>
  new FakeBoard()
    .on('GET /me/mfa', mfa)
    .on('GET /me/sessions', [accountSessionJson('s-1', true), accountSessionJson('s-2', false)])
    .on('GET /me/auth-events', [authEventJson('signed_in'), authEventJson('some_new_kind')]);

const needsCode = new Reply(403, { error: 'factor_required', message: 'enter a code from your authenticator or a recovery code' });

describe('reaching the security page', () => {
  it('is in the account menu, wherever the person is', async () => {
    const board = securityBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/items', [summaryJson({ key: 'AC-1' })]);
    const { user } = await renderApp(board);
    await user.click(await screen.findByTestId('account.menu'));
    await user.click(screen.getByTestId('account.security'));
    expect(await screen.findByRole('heading', { name: 'Account security' })).toBeInTheDocument();
    expect(window.location.hash).toBe('#/security');
  });

  it('shows what protects the account', async () => {
    const board = securityBoard(mfaStatusJson({ totp: true, passkeys: [passkeyJson()], recovery_codes: 7 }));
    await renderApp(board, '/security');
    expect(await screen.findByTestId('recovery.left')).toHaveTextContent('7 left');
    expect(screen.getByTestId('security.totp')).toHaveTextContent('On');
    expect(screen.getByTestId('passkey.pk-1')).toHaveTextContent('Laptop');
    expect(screen.getByTestId('passkey.pk-1')).toHaveTextContent('never used');
  });
});

describe('what the board cannot offer', () => {
  it('hides TOTP and passkeys, saying why', async () => {
    const board = securityBoard(mfaStatusJson({ totp_available: false, passkeys_available: false }));
    await renderApp(board, '/security');
    expect(await screen.findByTestId('totp.unavailable')).toHaveTextContent('THRUM_SECRETS_KEY');
    expect(screen.getByTestId('passkeys.unavailable')).toHaveTextContent('THRUM_PUBLIC_URL');
    expect(screen.queryByTestId('totp.add')).not.toBeInTheDocument();
    expect(screen.queryByTestId('passkey.add')).not.toBeInTheDocument();
  });

  it('offers nothing to someone who has no password to confirm with', async () => {
    await renderApp(securityBoard(mfaStatusJson({ has_password: false })), '/security');
    expect(await screen.findByTestId('security.no-password')).toBeInTheDocument();
    expect(screen.queryByTestId('totp.add')).not.toBeInTheDocument();
    expect(screen.queryByTestId('passkey.add')).not.toBeInTheDocument();
  });

  it('still lets someone remove the factors they have', async () => {
    const board = securityBoard(
      mfaStatusJson({ totp: true, passkeys: [passkeyJson()], recovery_codes: 3, totp_available: false, passkeys_available: false }),
    );
    await renderApp(board, '/security');
    expect(await screen.findByTestId('totp.remove')).toBeInTheDocument();
    expect(screen.getByTestId('passkey.pk-1.remove')).toBeInTheDocument();
    expect(screen.getByTestId('passkeys.unavailable')).toBeInTheDocument();
    expect(screen.queryByTestId('passkey.add')).not.toBeInTheDocument();
  });

  it('says so when this browser cannot make a passkey', async () => {
    await renderApp(securityBoard(), '/security');
    expect(await screen.findByTestId('passkeys.unsupported')).toBeInTheDocument();
    expect(screen.queryByTestId('passkey.add')).not.toBeInTheDocument();
  });
});

describe('changing the password', () => {
  const open = async (board: FakeBoard) => {
    const view = await renderApp(board, '/security');
    await view.user.click(await screen.findByTestId('password.change'));
    return view;
  };

  it('states the rule and checks it here first', async () => {
    const board = securityBoard().on('POST /me/password', {});
    const { user } = await open(board);
    expect(screen.getByTestId('password.new').closest('.field')).toHaveTextContent('At least 15 characters');
    expect(screen.getByTestId('password.new')).toHaveAttribute('autocomplete', 'new-password');
    expect(screen.getByTestId('password.current')).toHaveAttribute('autocomplete', 'current-password');
    await user.type(screen.getByTestId('password.current'), 'old password');
    await user.type(screen.getByTestId('password.new'), 'too short');
    await user.click(screen.getByTestId('password.submit'));
    expect(screen.getByText('A password needs at least 15 characters; this has 9.')).toBeInTheDocument();
    expect(board.sent('POST /me/password')).toHaveLength(0);
  });

  it('refuses two different new passwords', async () => {
    const board = securityBoard().on('POST /me/password', {});
    const { user } = await open(board);
    await user.type(screen.getByTestId('password.current'), 'old password');
    await user.type(screen.getByTestId('password.new'), strong);
    await user.type(screen.getByTestId('password.again'), `${strong}!`);
    await user.click(screen.getByTestId('password.submit'));
    expect(screen.getByText('The two new passwords differ.')).toBeInTheDocument();
    expect(board.sent('POST /me/password')).toHaveLength(0);
  });

  it('changes it, and the page reads its sessions again', async () => {
    const board = securityBoard().on('POST /me/password', {});
    const { user } = await open(board);
    await screen.findByTestId('session.s-2');
    const before = board.sent('GET /me/sessions').length;
    await user.type(screen.getByTestId('password.current'), 'old password');
    await user.type(screen.getByTestId('password.new'), strong);
    await user.type(screen.getByTestId('password.again'), strong);
    await user.click(screen.getByTestId('password.submit'));
    expect(await screen.findByText('Password changed. Your other sessions ended.')).toBeInTheDocument();
    expect(board.sent('POST /me/password')[0].body).toEqual({ current_password: 'old password', new_password: strong });
    await waitFor(() => expect(board.sent('GET /me/sessions').length).toBeGreaterThan(before));
  });

  it('shows every problem the board lists', async () => {
    const board = securityBoard().on(
      'POST /me/password',
      new Reply(422, { error: 'invalid', message: 'that password cannot be used', details: ['it is in a known breach', 'it is common'] }),
    );
    const { user } = await open(board);
    await user.type(screen.getByTestId('password.current'), 'old password');
    await user.type(screen.getByTestId('password.new'), strong);
    await user.type(screen.getByTestId('password.again'), strong);
    await user.click(screen.getByTestId('password.submit'));
    expect(await screen.findByText('it is in a known breach')).toBeInTheDocument();
    expect(screen.getByText('it is common')).toBeInTheDocument();
  });

  it('asks for a code on factor_required and sends the change again with it', async () => {
    const board = securityBoard().on('POST /me/password', (r: Recorded) =>
      (r.body as { code?: string }).code ? {} : needsCode,
    );
    const { user } = await open(board);
    await user.type(screen.getByTestId('password.current'), 'old password');
    await user.type(screen.getByTestId('password.new'), strong);
    await user.type(screen.getByTestId('password.again'), strong);
    await user.click(screen.getByTestId('password.submit'));
    const code = await screen.findByTestId('identity.code');
    expect(code).toHaveAttribute('autocomplete', 'one-time-code');
    expect(screen.queryByTestId('identity.error')).not.toBeInTheDocument();
    await user.type(code, '123456');
    await user.click(screen.getByTestId('password.submit'));
    expect(await screen.findByText('Password changed. Your other sessions ended.')).toBeInTheDocument();
    expect(board.sent('POST /me/password').map((r) => (r.body as { code?: string }).code)).toEqual([undefined, '123456']);
  });

  it('a wrong code is said to be wrong, and the field stays', async () => {
    const board = securityBoard().on('POST /me/password', needsCode);
    const { user } = await open(board);
    await user.type(screen.getByTestId('password.current'), 'old password');
    await user.type(screen.getByTestId('password.new'), strong);
    await user.type(screen.getByTestId('password.again'), strong);
    await user.click(screen.getByTestId('password.submit'));
    await user.type(await screen.findByTestId('identity.code'), '000000');
    await user.click(screen.getByTestId('password.submit'));
    expect(await screen.findByTestId('identity.error')).toHaveTextContent('enter a code from your authenticator');
    expect(screen.getByTestId('identity.code')).toHaveValue('');
  });

  it('keeps the code when the new password is refused: judged first, it spent nothing', async () => {
    const board = securityBoard().on('POST /me/password', (r: Recorded) =>
      (r.body as { code?: string }).code
        ? new Reply(422, { error: 'invalid', message: 'refused', details: ['it is common'] })
        : needsCode,
    );
    const { user } = await open(board);
    await user.type(screen.getByTestId('password.current'), 'old password');
    await user.type(screen.getByTestId('password.new'), strong);
    await user.type(screen.getByTestId('password.again'), strong);
    await user.click(screen.getByTestId('password.submit'));
    await user.type(await screen.findByTestId('identity.code'), '123456');
    await user.click(screen.getByTestId('password.submit'));
    expect(await screen.findByText('it is common')).toBeInTheDocument();
    expect(screen.getByTestId('identity.code')).toHaveValue('123456');
    await user.click(screen.getByTestId('password.submit'));
    await waitFor(() => expect(board.sent('POST /me/password')).toHaveLength(3));
    expect((board.sent('POST /me/password')[2].body as { code?: string }).code).toBe('123456');
  });

  it('holding a token in memory, stays signed in on the new one', async () => {
    let live = 't-1';
    const board = securityBoard();
    board.on('GET /me/sessions', (r: Recorded) =>
      r.headers['Authorization'] === `Bearer ${live}`
        ? [accountSessionJson('s-1', true)]
        : new Reply(401, { error: 'unauthenticated', message: 'sign in first' }),
    );
    board.on('POST /me/password', () => {
      live = 't-2';
      return { token: 't-2' };
    });
    const { user, session } = await open(board);
    await screen.findByTestId('session.s-1');
    await user.type(screen.getByTestId('password.current'), 'old password');
    await user.type(screen.getByTestId('password.new'), strong);
    await user.type(screen.getByTestId('password.again'), strong);
    await user.click(screen.getByTestId('password.submit'));
    expect(await screen.findByText('Password changed. Your other sessions ended.')).toBeInTheDocument();
    await waitFor(() =>
      expect(board.sent('GET /me/sessions').at(-1)?.headers['Authorization']).toBe('Bearer t-2'),
    );
    expect(session.isSignedIn).toBe(true);
  });

  it('keeps a code the board never looked at, after a wrong password', async () => {
    const board = securityBoard().on('POST /me/password', (r: Recorded) =>
      (r.body as { code?: string }).code
        ? new Reply(403, { error: 'forbidden', message: 'the current password is wrong' })
        : needsCode,
    );
    const { user } = await open(board);
    await user.type(screen.getByTestId('password.current'), 'wrong one');
    await user.type(screen.getByTestId('password.new'), strong);
    await user.type(screen.getByTestId('password.again'), strong);
    await user.click(screen.getByTestId('password.submit'));
    await user.type(await screen.findByTestId('identity.code'), '123456');
    await user.click(screen.getByTestId('password.submit'));
    expect(await screen.findByText('the current password is wrong')).toBeInTheDocument();
    expect(screen.getByTestId('identity.code')).toHaveValue('123456');
  });

  it('shows the wait of a 429', async () => {
    const board = securityBoard().on(
      'POST /me/password',
      new Reply(429, { error: 'too_many_attempts', message: 'wait' }, { 'Retry-After': '300' }),
    );
    const { user } = await open(board);
    await user.type(screen.getByTestId('password.current'), 'old password');
    await user.type(screen.getByTestId('password.new'), strong);
    await user.type(screen.getByTestId('password.again'), strong);
    await user.click(screen.getByTestId('password.submit'));
    expect(await screen.findByText('Too many attempts. Try again in 5 minutes.')).toBeInTheDocument();
  });
});

describe('an authenticator app', () => {
  const totpBoard = () =>
    securityBoard()
      .on('POST /me/mfa/totp', { secret: 'JBSWY3DPEHPK3PXP', uri: 'otpauth://totp/x', qr: ['101', '010', '101'] })
      .on('POST /me/mfa/totp/confirm', { recovery_codes: ['AAAA-BBBB', 'CCCC-DDDD'] });

  it('asks for the password, draws the QR here, shows the secret, and takes a code', async () => {
    const board = totpBoard();
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('totp.add'));
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('identity.submit'));
    const qr = await screen.findByTestId('totp.qr');
    expect(qr.tagName.toLowerCase()).toBe('svg');
    expect(screen.getByTestId('secret.Setup key')).toHaveTextContent('JBSWY3DPEHPK3PXP');
    expect(board.sent('POST /me/mfa/totp')[0].body).toEqual({ password: 'my password' });
    await user.type(screen.getByTestId('totp.code'), '123456');
    await user.click(screen.getByTestId('totp.confirm'));
    expect(await screen.findByTestId('recovery.codes')).toHaveTextContent('AAAA-BBBB');
    expect(board.sent('POST /me/mfa/totp/confirm')[0].body).toEqual({ code: '123456' });
  });

  it('stays on a wrong code', async () => {
    const board = totpBoard().on(
      'POST /me/mfa/totp/confirm',
      new Reply(422, { error: 'invalid', message: 'that code is not right' }),
    );
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('totp.add'));
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('identity.submit'));
    await user.type(await screen.findByTestId('totp.code'), '000000');
    await user.click(screen.getByTestId('totp.confirm'));
    expect(await screen.findByText('that code is not right')).toBeInTheDocument();
    expect(screen.getByTestId('totp.qr')).toBeInTheDocument();
  });

  it('asks for a code too when the account has another factor', async () => {
    const board = totpBoard().on('POST /me/mfa/totp', (r: Recorded) =>
      (r.body as { code?: string }).code ? { secret: 'ABC', uri: 'otpauth://x', qr: ['1'] } : needsCode,
    );
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('totp.add'));
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('identity.submit'));
    await user.type(await screen.findByTestId('identity.code'), 'AAAA-BBBB');
    await user.click(screen.getByTestId('identity.submit'));
    expect(await screen.findByTestId('totp.qr')).toBeInTheDocument();
    expect(board.sent('POST /me/mfa/totp')[1].body).toEqual({ password: 'my password', code: 'AAAA-BBBB' });
  });

  it('warns before the last factor goes, then removes it', async () => {
    const board = securityBoard(mfaStatusJson({ totp: true, recovery_codes: 10 })).on('POST /me/mfa/totp/remove', null);
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('totp.remove'));
    expect(screen.getByText(/your recovery codes stop working/)).toBeInTheDocument();
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('identity.submit'));
    await waitFor(() => expect(board.sent('POST /me/mfa/totp/remove')).toHaveLength(1));
    expect(board.sent('POST /me/mfa/totp/remove')[0].body).toEqual({ password: 'my password' });
    await waitFor(() => expect(board.sent('GET /me').length).toBeGreaterThan(0));
  });
});

describe('the QR code', () => {
  it('draws a dark cell for each 1, inside a quiet zone, on white', () => {
    const { container } = render(<QrCode rows={['10', '01']} label="Scan" />);
    const svg = container.querySelector('svg')!;
    expect(svg).toHaveAttribute('viewBox', '0 0 10 10');
    expect(svg).toHaveAttribute('aria-label', 'Scan');
    expect(container.querySelector('rect')).toHaveAttribute('fill', '#ffffff');
    expect(container.querySelector('path')).toHaveAttribute('d', 'M4 4h1v1h-1zM5 5h1v1h-1z');
  });
});

describe('passkeys', () => {
  const browser = (create = vi.fn()) => {
    Object.defineProperty(navigator, 'credentials', { configurable: true, value: { create } });
    return create;
  };

  const madeByBrowser = {
    id: 'BQ',
    rawId: new Uint8Array([5]).buffer,
    type: 'public-key',
    getClientExtensionResults: () => ({}),
    response: {
      attestationObject: new Uint8Array([6]).buffer,
      clientDataJSON: new Uint8Array([7]).buffer,
      getTransports: () => ['internal'],
    },
  };

  const passkeyBoard = () =>
    securityBoard()
      .on('POST /me/mfa/passkeys/options', {
        options: { publicKey: { challenge: 'AQ', user: { id: 'Ag', name: 'a', displayName: 'a' }, rp: { name: 'thrum' } } },
      })
      .on('POST /me/mfa/passkeys', { id: 'pk-1', name: 'Laptop', recovery_codes: ['AAAA-BBBB'] });

  it('adds one: the name and password, the browser, then what it made', async () => {
    const create = browser(vi.fn().mockResolvedValue(madeByBrowser));
    const board = passkeyBoard();
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('passkey.add'));
    await user.click(screen.getByTestId('passkey.submit'));
    expect(screen.getByText('A passkey needs a name.')).toBeInTheDocument();
    await user.type(screen.getByTestId('passkey.name'), ' Laptop ');
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('passkey.submit'));
    expect(await screen.findByTestId('recovery.codes')).toHaveTextContent('AAAA-BBBB');
    expect(create).toHaveBeenCalledOnce();
    expect(board.sent('POST /me/mfa/passkeys/options')[0].body).toEqual({ password: 'my password' });
    expect(board.sent('POST /me/mfa/passkeys')[0].body).toEqual({
      name: 'Laptop',
      credential: {
        id: 'BQ',
        rawId: 'BQ',
        type: 'public-key',
        extensions: {},
        response: { attestationObject: 'Bg', clientDataJSON: 'Bw', transports: ['internal'] },
      },
    });
  });

  it('asks for a code before the browser prompt when the board wants one', async () => {
    const create = browser(vi.fn().mockResolvedValue(madeByBrowser));
    const board = passkeyBoard().on('POST /me/mfa/passkeys/options', (r: Recorded) =>
      (r.body as { code?: string }).code
        ? { options: { publicKey: { challenge: 'AQ', user: { id: 'Ag', name: 'a', displayName: 'a' } } } }
        : needsCode,
    );
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('passkey.add'));
    await user.type(screen.getByTestId('passkey.name'), 'Laptop');
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('passkey.submit'));
    await user.type(await screen.findByTestId('identity.code'), '123456');
    expect(create).not.toHaveBeenCalled();
    await user.click(screen.getByTestId('passkey.submit'));
    await screen.findByTestId('recovery.codes');
    expect(board.sent('POST /me/mfa/passkeys/options')[1].body).toEqual({ password: 'my password', code: '123456' });
  });

  it('adds nothing when the prompt is cancelled, and says so', async () => {
    browser(vi.fn().mockRejectedValue(new DOMException('no', 'NotAllowedError')));
    const board = passkeyBoard();
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('passkey.add'));
    await user.type(screen.getByTestId('passkey.name'), 'Laptop');
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('passkey.submit'));
    expect(await screen.findByText('No passkey was used. Try again, or use another way.')).toBeInTheDocument();
    expect(board.sent('POST /me/mfa/passkeys')).toHaveLength(0);
  });

  it('removes one with the password', async () => {
    browser();
    const board = securityBoard(
      mfaStatusJson({ totp: true, passkeys: [passkeyJson()], recovery_codes: 5 }),
    ).on('POST /me/mfa/passkeys/pk-1/remove', null);
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('passkey.pk-1.remove'));
    expect(screen.queryByText(/your recovery codes stop working/)).not.toBeInTheDocument();
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('identity.submit'));
    await waitFor(() => expect(board.sent('POST /me/mfa/passkeys/pk-1/remove')).toHaveLength(1));
    expect(board.sent('POST /me/mfa/passkeys/pk-1/remove')[0].body).toEqual({ password: 'my password' });
  });
});

describe('recovery codes', () => {
  const codes = ['AAAA-BBBB', 'CCCC-DDDD'];
  const renewing = () =>
    securityBoard(mfaStatusJson({ totp: true, recovery_codes: 2 })).on('POST /me/mfa/recovery-codes', { recovery_codes: codes });

  const renew = async (board: FakeBoard) => {
    const view = await renderApp(board, '/security');
    await view.user.click(await screen.findByTestId('recovery.renew'));
    await view.user.type(screen.getByTestId('identity.password'), 'my password');
    await view.user.click(screen.getByTestId('identity.submit'));
    await screen.findByTestId('recovery.codes');
    return view;
  };

  it('stay up until the person says they saved them', async () => {
    const { user } = await renew(renewing());
    expect(screen.getByTestId('recovery.done')).toBeDisabled();
    await user.keyboard('{Escape}');
    expect(screen.getByTestId('recovery.codes')).toBeInTheDocument();
    await user.click(screen.getByTestId('recovery.saved'));
    expect(screen.getByTestId('recovery.done')).toBeEnabled();
    await user.click(screen.getByTestId('recovery.done'));
    await waitFor(() => expect(screen.queryByTestId('recovery.codes')).not.toBeInTheDocument());
  });

  it('copy as one list', async () => {
    const { user } = await renew(renewing());
    const writeText = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue();
    await user.click(screen.getByTestId('recovery.copy'));
    expect(writeText).toHaveBeenCalledWith('AAAA-BBBB\nCCCC-DDDD');
    expect(await screen.findByText('Copied')).toBeInTheDocument();
    writeText.mockRestore();
  });

  it('are not offered with no factor to recover', async () => {
    await renderApp(securityBoard(), '/security');
    await screen.findByTestId('security.totp');
    expect(screen.queryByTestId('security.recovery')).not.toBeInTheDocument();
  });
});

describe('sessions', () => {
  it('lists each with its address, device, last sighting and which is this one', async () => {
    await renderApp(securityBoard(), '/security');
    const mine = await screen.findByTestId('session.s-1');
    expect(mine).toHaveTextContent('Firefox on Linux');
    expect(mine).toHaveTextContent('203.0.113.7');
    expect(mine).toHaveTextContent('last seen');
    expect(within(mine).getByTestId('session.s-1.current')).toHaveTextContent('This session');
    expect(within(mine).queryByTestId('session.s-1.end')).not.toBeInTheDocument();
  });

  it('shows a terminal signed in through the app by its name, and ends it as any other', async () => {
    const board = securityBoard()
      .on('GET /me/sessions', [accountSessionJson('s-1', true), deviceSessionJson('s-3')])
      .on('DELETE /me/sessions/s-3', null);
    const { user } = await renderApp(board, '/security');
    const terminal = await screen.findByTestId('session.s-3');
    expect(terminal).toHaveTextContent('thrumctl on laptop');
    expect(within(terminal).getByTestId('session.s-3.terminal')).toHaveTextContent('Terminal');
    expect(screen.queryByTestId('session.s-1.terminal')).not.toBeInTheDocument();
    await user.click(within(terminal).getByTestId('session.s-3.end'));
    await waitFor(() => expect(board.sent('DELETE /me/sessions/s-3')).toHaveLength(1));
  });

  it('shows an MCP client by its name, and ends it as any other', async () => {
    const board = securityBoard()
      .on('GET /me/sessions', [accountSessionJson('s-1', true), mcpSessionJson('s-4')])
      .on('DELETE /me/sessions/s-4', null);
    const { user } = await renderApp(board, '/security');
    const client = await screen.findByTestId('session.s-4');
    expect(client).toHaveTextContent('Claude Code');
    expect(within(client).getByTestId('session.s-4.mcp')).toHaveTextContent('MCP client');
    expect(within(client).queryByTestId('session.s-4.terminal')).not.toBeInTheDocument();
    await user.click(within(client).getByTestId('session.s-4.end'));
    await waitFor(() => expect(board.sent('DELETE /me/sessions/s-4')).toHaveLength(1));
  });

  it('ends one', async () => {
    const board = securityBoard().on('DELETE /me/sessions/s-2', null);
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('session.s-2.end'));
    await waitFor(() => expect(board.sent('DELETE /me/sessions/s-2')).toHaveLength(1));
  });

  it('ends every other one, after asking', async () => {
    const board = securityBoard().on('DELETE /me/sessions', null);
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('sessions.endothers'));
    expect(board.sent('DELETE /me/sessions')).toHaveLength(0);
    await user.click(screen.getByTestId('sessions.confirm'));
    await waitFor(() => expect(board.sent('DELETE /me/sessions')).toHaveLength(1));
  });

  it('offers no "all others" when there are none', async () => {
    const board = securityBoard().on('GET /me/sessions', [accountSessionJson('s-1', true)]);
    await renderApp(board, '/security');
    await screen.findByTestId('session.s-1');
    expect(screen.queryByTestId('sessions.endothers')).not.toBeInTheDocument();
  });
});

describe('recent activity', () => {
  it('shows the latest events in words, and an unknown kind as a sentence', async () => {
    await renderApp(securityBoard(), '/security');
    expect(await screen.findByText('Signed in')).toBeInTheDocument();
    expect(screen.getByText('Some new kind')).toBeInTheDocument();
    expect(eventLabel('recovery_code_used')).toBe('Recovery code used');
  });
});

describe('a person the board holds at enrolment', () => {
  const heldBoard = () => {
    let enrolled = false;
    const board = securityBoard()
      .on('GET /me', () => meJson(!enrolled))
      .on('POST /me/mfa/totp', { secret: 'ABC', uri: 'otpauth://x', qr: ['1'] })
      .on('POST /me/mfa/totp/confirm', () => {
        enrolled = true;
        return { recovery_codes: ['AAAA-BBBB'] };
      })
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/items', [summaryJson({ key: 'AC-1' })])
      .on('GET /items/AC-1', itemJson());
    return board;
  };

  const enrol = async (user: Awaited<ReturnType<typeof renderApp>>['user']) => {
    await user.click(await screen.findByTestId('totp.add'));
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('identity.submit'));
    await user.type(await screen.findByTestId('totp.code'), '123456');
    await user.click(screen.getByTestId('totp.confirm'));
    await user.click(await screen.findByTestId('recovery.saved'));
    await user.click(screen.getByTestId('recovery.done'));
  };

  it('stays on the security page, with no way back, and can still sign out', async () => {
    await renderApp(heldBoard(), '/insights');
    expect(await screen.findByTestId('security.held')).toBeInTheDocument();
    expect(window.location.hash).toBe('#/security');
    expect(screen.queryByTestId('back')).not.toBeInTheDocument();
    expect(screen.getByTestId('account.menu')).toBeInTheDocument();
  });

  it('goes on to the page they were heading for, once they have a factor', async () => {
    const { user } = await renderApp(heldBoard(), '/items/AC-1');
    await screen.findByTestId('security.held');
    await enrol(user);
    expect(await screen.findByText('Statement totals overflow')).toBeInTheDocument();
    expect(window.location.hash).toBe('#/items/AC-1');
  });

  it('a 403 enrol_required sends them there too', async () => {
    const board = securityBoard()
      .on('GET /orgs', [orgJson()])
      .on('GET /orgs/AC/projects', new Reply(403, { error: 'enrol_required', message: 'set up a second factor before using the board' }))
      .on('GET /orgs/AC/items', new Reply(403, { error: 'enrol_required', message: 'set up a second factor before using the board' }));
    await renderApp(board, '/');
    expect(await screen.findByTestId('security.held')).toBeInTheDocument();
    expect(window.location.hash).toBe('#/security');
  });
});

describe('removing a member', () => {
  const ana = { id: 'u-ana', email: 'ana@b.c', name: 'Ana', is_admin: false };
  const removalBoard = () =>
    new FakeBoard().on('GET /orgs/AC/members', [{ user: ana, role: 'staff', space: null }]).on('DELETE /orgs/AC/members/u-ana', null);

  it('says what it does, and removes only after asking', async () => {
    const board = removalBoard();
    const { user } = await renderApp(board, '/settings/members');
    await user.click(await screen.findByTestId('member.ana@b.c.remove'));
    const asked = screen.getByRole('dialog');
    expect(asked).toHaveTextContent('Remove Ana?');
    expect(asked).toHaveTextContent('ends their sessions');
    expect(asked).toHaveTextContent('gives back any job they hold');
    expect(board.sent('DELETE /orgs/AC/members/u-ana')).toHaveLength(0);
    await user.click(screen.getByTestId('member.remove.confirm'));
    await waitFor(() => expect(board.sent('DELETE /orgs/AC/members/u-ana')).toHaveLength(1));
    expect(await screen.findByText('Ana removed.')).toBeInTheDocument();
    await waitFor(() => expect(board.sent('GET /orgs/AC/members')).toHaveLength(2));
  });

  it('does nothing on Back', async () => {
    const board = removalBoard();
    const { user } = await renderApp(board, '/settings/members');
    await user.click(await screen.findByTestId('member.ana@b.c.remove'));
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Back' }));
    expect(board.sent('DELETE /orgs/AC/members/u-ana')).toHaveLength(0);
  });

  it('shows the 409 for the last staff member', async () => {
    const board = removalBoard().on(
      'DELETE /orgs/AC/members/u-ana',
      new Reply(409, { error: 'conflict', message: 'an org needs at least one staff member' }),
    );
    const { user } = await renderApp(board, '/settings/members');
    await user.click(await screen.findByTestId('member.ana@b.c.remove'));
    await user.click(screen.getByTestId('member.remove.confirm'));
    expect(await screen.findByText('an org needs at least one staff member')).toBeInTheDocument();
    expect(screen.queryByText('Ana removed.')).not.toBeInTheDocument();
  });

  it('warns someone removing themselves that it signs them out, and it does', async () => {
    const me = { id: userJson().id as string, email: 'kim@example.com', name: 'Kim', is_admin: false };
    let left = false;
    const board = new FakeBoard()
      .on('GET /orgs/AC/members', () =>
        left ? new Reply(401, { error: 'unauthenticated', message: 'sign in first' }) : [{ user: me, role: 'staff', space: null }],
      )
      .on(`DELETE /orgs/AC/members/${me.id}`, () => {
        left = true;
        return null;
      });
    const { user, session } = await renderApp(board, '/settings/members');
    await user.click(await screen.findByTestId('member.kim@example.com.remove'));
    expect(screen.getByRole('dialog')).toHaveTextContent('You are signed out everywhere');
    await user.click(screen.getByTestId('member.remove.confirm'));
    expect(await screen.findByTestId('signin.submit')).toBeInTheDocument();
    expect(session.isSignedIn).toBe(false);
  });
});

describe('adding a member', () => {
  const membersBoard = () =>
    new FakeBoard()
      .on('GET /orgs/AC/members', [])
      .on('GET /orgs/AC/spaces', [])
      .on('POST /orgs/AC/members', {
        user: { id: 'u-1', email: 'new@b.c', name: 'New', is_admin: false },
        role: 'staff',
        space: null,
      });

  const openForm = async (board: FakeBoard) => {
    const view = await renderApp(board, '/settings/members');
    await view.user.click(await screen.findByRole('button', { name: 'Add member' }));
    await view.user.type(await screen.findByTestId('member.email'), 'new@b.c');
    await view.user.selectOptions(screen.getByTestId('member.role'), 'staff');
    return view;
  };

  it('states the 15-character minimum', async () => {
    await openForm(membersBoard());
    expect(screen.getByTestId('member.password').closest('.field')).toHaveTextContent('At least 15 characters');
  });

  it('refuses a shorter password before it reaches the board', async () => {
    const board = membersBoard();
    const { user } = await openForm(board);
    await user.type(screen.getByTestId('member.password'), 'fourteen chars');
    await user.click(screen.getByTestId('member.add'));
    expect(screen.getByText('A password needs at least 15 characters; this has 14.')).toBeInTheDocument();
    expect(board.sent('POST /orgs/AC/members')).toHaveLength(0);
  });

  it('shows the 409 for making someone with no password staff', async () => {
    const message = 'this person has no password; set one with `thrum reset-password` first';
    const board = membersBoard().on('POST /orgs/AC/members', new Reply(409, { error: 'conflict', message }));
    const { user } = await openForm(board);
    await user.click(screen.getByTestId('member.add'));
    expect(await screen.findByText(message)).toBeInTheDocument();
  });

  it('takes 15, and no password at all for someone who already has an account', async () => {
    const board = membersBoard();
    const { user } = await openForm(board);
    await user.type(screen.getByTestId('member.password'), 'fifteen chars..');
    await user.click(screen.getByTestId('member.add'));
    await waitFor(() => expect(board.sent('POST /orgs/AC/members')).toHaveLength(1));
    await user.click(await screen.findByRole('button', { name: 'Add member' }));
    await user.type(await screen.findByTestId('member.email'), 'known@b.c');
    await user.selectOptions(screen.getByTestId('member.role'), 'staff');
    await user.click(screen.getByTestId('member.add'));
    await waitFor(() => expect(board.sent('POST /orgs/AC/members')).toHaveLength(2));
  });
});
