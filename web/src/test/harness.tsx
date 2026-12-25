import { QueryClient } from '@tanstack/react-query';
import { render, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect } from 'vitest';
import { App } from '../app/app';
import { ThrumApi } from '../api/client';
import { Session } from '../shared/session';
import { FakeBoard, Reply } from './fake-board';
import { meJson, orgJson, userJson } from './fixtures';

/**
 * Renders the app at [path] (a hash route) against [board]. With [role], the user
 * is signed in first, in org AC with that role. Without one the app looks for a
 * session as it does at start-up: `GET /me` is a 401 until someone has signed in.
 */
export async function renderApp(board: FakeBoard, path = '/', role: 'staff' | 'reporter' | 'tester' | null = 'staff') {
  localStorage.clear();
  window.location.hash = `#${path}`;
  // Signed in, against another origin, with a token in memory; else on the page's own origin.
  const session = new Session(
    localStorage,
    (baseUrl, token) => new ThrumApi({ baseUrl, token, fetch: board.fetch }),
    role ? 'http://board.test' : undefined,
  );
  if (!board.has('GET /me')) {
    const signedIn = () =>
      ['POST /auth/login', 'POST /auth/mfa', 'POST /auth/exchange'].some((r) => board.sent(r).length > 0);
    board.on('GET /me', () => (signedIn() ? meJson() : new Reply(401, { error: 'unauthenticated', message: 'sign in first' })));
  }
  if (role) {
    board.on('POST /auth/login', { token: 't-1', user: userJson() });
    if (!board.has('GET /orgs')) board.on('GET /orgs', [orgJson('AC', 'acme', role)]);
    await session.signIn('kim@example.com', 'pw');
  }
  const queries = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  session.onSignedOut = () => queries.clear();
  const user = userEvent.setup();
  const view = render(<App session={session} queries={queries} />);
  if (!path.startsWith('/exchange')) await waitFor(() => expect(session.checked).toBe(true));
  return { session, user, queries, ...view };
}
