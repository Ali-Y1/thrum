import { cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import { deviceRequestJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';

afterEach(cleanup);

const needsCode = new Reply(403, { error: 'factor_required', message: 'enter a code from your authenticator or a recovery code' });
const gone = new Reply(404, { error: 'not_found', message: 'no such sign-in request, or it expired or was decided' });

const deviceBoard = () => new FakeBoard().on('GET /auth/device/BCDFGHJK', deviceRequestJson());

describe('approving a terminal', () => {
  it('shows what asks, and approves it with the password', async () => {
    const board = deviceBoard().on('POST /auth/device/BCDFGHJK/approve', null);
    const { user } = await renderApp(board, '/device?code=BCDFGHJK');
    expect(await screen.findByTestId('device.name')).toHaveTextContent('thrumctl on laptop');
    expect(screen.getByTestId('device.usercode')).toHaveTextContent('BCDF-GHJK');
    expect(screen.getByTestId('device.request')).toHaveTextContent('203.0.113.7');

    await user.click(screen.getByTestId('device.approve'));
    expect(await screen.findByText('Your password is required.')).toBeInTheDocument();
    expect(board.sent('POST /auth/device/BCDFGHJK/approve')).toHaveLength(0);

    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('device.approve'));
    expect(await screen.findByTestId('device.approved')).toHaveTextContent('Go back to your terminal');
    expect(board.sent('POST /auth/device/BCDFGHJK/approve').map((r) => r.body)).toEqual([{ password: 'my password' }]);
  });

  it('asks for a code on factor_required and approves again with it', async () => {
    const board = deviceBoard().on('POST /auth/device/BCDFGHJK/approve', (r: Recorded) =>
      (r.body as { code?: string }).code ? null : needsCode,
    );
    const { user } = await renderApp(board, '/device?code=BCDFGHJK');
    await user.type(await screen.findByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('device.approve'));
    await user.type(await screen.findByTestId('identity.code'), '123456');
    await user.click(screen.getByTestId('device.approve'));
    expect(await screen.findByTestId('device.approved')).toBeInTheDocument();
    expect(board.sent('POST /auth/device/BCDFGHJK/approve').map((r) => (r.body as { code?: string }).code)).toEqual([
      undefined,
      '123456',
    ]);
  });

  it('denies it', async () => {
    const board = deviceBoard().on('POST /auth/device/BCDFGHJK/deny', null);
    const { user } = await renderApp(board, '/device?code=BCDFGHJK');
    await user.click(await screen.findByTestId('device.deny'));
    expect(await screen.findByTestId('device.denied')).toBeInTheDocument();
    expect(board.sent('POST /auth/device/BCDFGHJK/approve')).toHaveLength(0);
  });

  it('says a request that expired or was decided is gone', async () => {
    const board = new FakeBoard().on('GET /auth/device/BCDFGHJK', gone);
    await renderApp(board, '/device?code=BCDFGHJK');
    expect(await screen.findByTestId('device.gone')).toHaveTextContent('thrumctl login');
  });

  it('takes the code typed when the address has none', async () => {
    const board = deviceBoard();
    const { user } = await renderApp(board, '/device');
    await user.type(await screen.findByTestId('device.code'), 'BCDFGHJK');
    await user.click(screen.getByTestId('device.find'));
    expect(await screen.findByTestId('device.name')).toHaveTextContent('thrumctl on laptop');
    await waitFor(() => expect(window.location.hash).toBe('#/device?code=BCDFGHJK'));
  });
});
