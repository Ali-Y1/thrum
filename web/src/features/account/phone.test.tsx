import { cleanup, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import { newPairingJson, pairingJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';

afterEach(cleanup);

const needsCode = new Reply(403, { error: 'factor_required', message: 'enter a code from your authenticator or a recovery code' });
const gone = new Reply(404, { error: 'not_found', message: 'no such pairing, or it expired' });

/** A board whose pairing a phone asked with already. */
const askedBoard = () =>
  new FakeBoard().on('POST /me/pairings', newPairingJson()).on('GET /me/pairings/pair-1', pairingJson('asked'));

describe('signing in a phone', () => {
  it('shows a QR code, then what scanned it, and approves it with the password', async () => {
    let asks = 0;
    const board = new FakeBoard()
      .on('POST /me/pairings', newPairingJson())
      .on('GET /me/pairings/pair-1', () => (asks++ === 0 ? pairingJson('waiting') : pairingJson('asked')))
      .on('POST /auth/device/BCDF-GHJK/approve', null);
    const { user } = await renderApp(board, '/phone');
    const qr = await screen.findByTestId('phone.qr');
    expect(qr.querySelector('path')?.getAttribute('d')).toContain('M4 4h1v1h-1z');
    expect(screen.getByTestId('phone.show')).toHaveTextContent('Scan to sign in');
    expect(board.sent('POST /me/pairings')).toHaveLength(1);

    // The page watches the pairing until a phone asks with it.
    expect(await screen.findByTestId('phone.name', {}, { timeout: 4000 })).toHaveTextContent('Pixel 9');
    expect(screen.getByTestId('phone.usercode')).toHaveTextContent('BCDF-GHJK');
    expect(screen.getByTestId('phone.request')).toHaveTextContent('198.51.100.4');

    await user.click(screen.getByTestId('phone.approve'));
    expect(await screen.findByText('Your password is required.')).toBeInTheDocument();
    expect(board.sent('POST /auth/device/BCDF-GHJK/approve')).toHaveLength(0);
    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('phone.approve'));
    expect(await screen.findByTestId('phone.approved')).toHaveTextContent('Your phone is signed in');
    expect(board.sent('POST /auth/device/BCDF-GHJK/approve').map((r) => r.body)).toEqual([{ password: 'my password' }]);
  });

  it('asks for a code on factor_required and approves again with it', async () => {
    const board = askedBoard().on('POST /auth/device/BCDF-GHJK/approve', (r: Recorded) =>
      (r.body as { code?: string }).code ? null : needsCode,
    );
    const { user } = await renderApp(board, '/phone');
    await user.type(await screen.findByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('phone.approve'));
    await user.type(await screen.findByTestId('identity.code'), '123456');
    await user.click(screen.getByTestId('phone.approve'));
    expect(await screen.findByTestId('phone.approved')).toBeInTheDocument();
    expect(board.sent('POST /auth/device/BCDF-GHJK/approve').map((r) => (r.body as { code?: string }).code)).toEqual([
      undefined,
      '123456',
    ]);
  });

  it('denies it', async () => {
    const board = askedBoard().on('POST /auth/device/BCDF-GHJK/deny', null);
    const { user } = await renderApp(board, '/phone');
    await user.click(await screen.findByTestId('phone.deny'));
    expect(await screen.findByTestId('phone.denied')).toHaveTextContent('not signed in');
    expect(board.sent('POST /auth/device/BCDF-GHJK/approve')).toHaveLength(0);
  });

  it('offers a new code once one expired', async () => {
    let made = 0;
    const board = new FakeBoard()
      .on('POST /me/pairings', () => newPairingJson({ id: made++ === 0 ? 'pair-1' : 'pair-2' }))
      .on('GET /me/pairings/pair-1', gone)
      .on('GET /me/pairings/pair-2', pairingJson('waiting', { id: 'pair-2' }));
    const { user } = await renderApp(board, '/phone');
    expect(await screen.findByTestId('phone.gone')).toHaveTextContent('expired');
    await user.click(screen.getByTestId('phone.again'));
    expect(await screen.findByTestId('phone.qr')).toBeInTheDocument();
    expect(board.sent('POST /me/pairings')).toHaveLength(2);
    expect(board.sent('GET /me/pairings/pair-2')).toHaveLength(1);
  });

  it('is in the account menu', async () => {
    const board = new FakeBoard()
      .on('GET /me/mfa', { has_password: true, totp: false, passkeys: [], recovery_codes: 0, totp_available: true, passkeys_available: true })
      .on('GET /me/sessions', [])
      .on('GET /me/auth-events', [])
      .on('POST /me/pairings', newPairingJson())
      .on('GET /me/pairings/pair-1', pairingJson('waiting'));
    const { user } = await renderApp(board, '/security');
    await user.click(await screen.findByTestId('account.menu'));
    await user.click(within(document.body).getByTestId('account.phone'));
    expect(await screen.findByTestId('phone.qr')).toBeInTheDocument();
    expect(window.location.hash).toBe('#/phone');
  });
});
