import { cleanup, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import { connectRequestJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { connectNavigation, destination } from './connect';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const ID = '5f0c3a52-8e1b-4a7d-9c1e-2b3a4c5d6e7f';
const PATH = `/auth/oauth/requests/${ID}`;
const BACK = 'http://localhost:33418/callback?code=c0de&state=xyz';
const needsCode = new Reply(403, { error: 'factor_required', message: 'enter a code from your authenticator or a recovery code' });
const gone = new Reply(404, { error: 'not_found', message: 'no such request to connect, or it expired or was decided' });

const connectBoard = () => new FakeBoard().on(`GET ${PATH}`, connectRequestJson());
const watchLeaving = () => vi.spyOn(connectNavigation, 'leave').mockImplementation(() => {});

describe('approving an MCP client', () => {
  it('shows what asks and where it goes back to, approves it with the password, and goes back', async () => {
    const leave = watchLeaving();
    const board = connectBoard().on(`POST ${PATH}/approve`, { redirect_uri: BACK });
    const { user } = await renderApp(board, `/connect?request=${ID}`);
    expect(await screen.findByTestId('connect.name')).toHaveTextContent('Claude Code');
    expect(screen.getByTestId('connect.destination')).toHaveTextContent('a program on this computer');
    expect(screen.getByTestId('connect.request')).toHaveTextContent('203.0.113.7');

    await user.click(screen.getByTestId('connect.approve'));
    expect(await screen.findByText('Your password is required.')).toBeInTheDocument();
    expect(board.sent(`POST ${PATH}/approve`)).toHaveLength(0);

    await user.type(screen.getByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('connect.approve'));
    expect(await screen.findByTestId('connect.approved')).toHaveTextContent('it is connected');
    expect(board.sent(`POST ${PATH}/approve`).map((r) => r.body)).toEqual([{ password: 'my password' }]);
    expect(leave).toHaveBeenCalledWith(BACK);
  });

  it('asks for a code on factor_required and approves again with it', async () => {
    const leave = watchLeaving();
    const board = connectBoard().on(`POST ${PATH}/approve`, (r: Recorded) =>
      (r.body as { code?: string }).code ? { redirect_uri: BACK } : needsCode,
    );
    const { user } = await renderApp(board, `/connect?request=${ID}`);
    await user.type(await screen.findByTestId('identity.password'), 'my password');
    await user.click(screen.getByTestId('connect.approve'));
    await user.type(await screen.findByTestId('identity.code'), '123456');
    await user.click(screen.getByTestId('connect.approve'));
    expect(await screen.findByTestId('connect.approved')).toBeInTheDocument();
    expect(leave).toHaveBeenCalledTimes(1);
  });

  it('denies it, and sends the browser back to say so', async () => {
    const leave = watchLeaving();
    const denied = 'http://localhost:33418/callback?error=access_denied&state=xyz';
    const board = connectBoard().on(`POST ${PATH}/deny`, { redirect_uri: denied });
    const { user } = await renderApp(board, `/connect?request=${ID}`);
    await user.click(await screen.findByTestId('connect.deny'));
    expect(await screen.findByTestId('connect.denied')).toBeInTheDocument();
    expect(board.sent(`POST ${PATH}/approve`)).toHaveLength(0);
    expect(leave).toHaveBeenCalledWith(denied);
  });

  it('says a request that expired or was decided is gone', async () => {
    const board = new FakeBoard().on(`GET ${PATH}`, gone);
    await renderApp(board, `/connect?request=${ID}`);
    expect(await screen.findByTestId('connect.gone')).toHaveTextContent('Connect again');
  });

  it('names a site by its host', () => {
    expect(destination('https://claude.ai/api/mcp/auth_callback')).toBe('claude.ai');
    expect(destination('http://127.0.0.1:9/cb')).toBe('a program on this computer');
  });
});
