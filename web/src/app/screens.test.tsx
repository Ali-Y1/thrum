import { screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent } from '@testing-library/react';
import { idleAfterMs, isIdle } from '../shared/lib/idle';
import { FakeBoard, Reply, type Recorded } from '../test/fake-board';
import {
  spaceJson,
  entryJson,
  insightsJson,
  decisionJson,
  itemJson,
  meJson,
  orgDetailJson,
  orgJson,
  partRowJson,
  projectJson,
  runnerJson,
  summaryJson,
  triageArtifactId,
  triageArtifactJson,
  userJson,
} from '../test/fixtures';
import { renderApp } from '../test/harness';

afterEach(() => cleanup());

const boardWith = (items: unknown[]) =>
  new FakeBoard().on('GET /orgs/AC/projects', [projectJson()]).on('GET /orgs/AC/items', items);


/** Opens the board filter `filter` (a FilterPicker) and chooses `value` in it. */
async function pick(user: { click: (element: Element) => Promise<void> }, filter: string, value: string) {
  await user.click(screen.getByTestId(`filter.${filter}`));
  await user.click(await screen.findByTestId(`filter.${filter}.${value}`));
}

describe('sign in', () => {
  it('asks for what is missing, then signs in with a cookie and shows the board', async () => {
    const board = boardWith([summaryJson({ key: 'AC-1' })])
      .on('POST /auth/login', { user: userJson() })
      .on('GET /orgs', [orgJson()]);
    const { user, session } = await renderApp(board, '/', null);
    // The board that served the page is the one it signs in to: nothing to choose.
    expect(screen.queryByTestId('signin.server')).not.toBeInTheDocument();
    expect(screen.queryByLabelText('Server')).not.toBeInTheDocument();
    await user.click(screen.getByTestId('signin.submit'));
    expect(screen.getByText('Your email is required.')).toBeInTheDocument();
    expect(screen.queryByText('The server address is required.')).not.toBeInTheDocument();
    expect(screen.getByText('Your password is required.')).toBeInTheDocument();
    await user.type(screen.getByTestId('signin.email'), 'kim@example.com');
    await user.type(screen.getByTestId('signin.password'), 'pw');
    await user.click(screen.getByTestId('signin.submit'));
    expect(await screen.findByTestId('card.AC-1')).toBeInTheDocument();
    const login = board.sent('POST /auth/login')[0];
    expect(login.body).toEqual({ email: 'kim@example.com', password: 'pw', cookie: true });
    expect(login.headers['X-Thrum-CSRF']).toBe('1');
    expect(session.api.token).toBeNull();
    expect(session.serverUrl).toBe(window.location.origin);
    expect(localStorage.getItem('thrum.server')).toBeNull();
  });

  it('names its fields for password managers, and allows pasting into them', async () => {
    const board = new FakeBoard().on('POST /auth/login', {
      mfa_required: true,
      ticket: 'tick',
      methods: ['totp', 'recovery_code'],
    });
    const { user } = await renderApp(board, '/', null);
    expect(screen.getByTestId('signin.email')).toHaveAttribute('autocomplete', 'username');
    expect(screen.getByTestId('signin.password')).toHaveAttribute('autocomplete', 'current-password');
    await user.click(screen.getByTestId('signin.password'));
    await user.paste('pasted-password-1');
    expect(screen.getByTestId('signin.password')).toHaveValue('pasted-password-1');
    await user.type(screen.getByTestId('signin.email'), 'a@b.c');
    await user.click(screen.getByTestId('signin.submit'));
    const code = await screen.findByTestId('signin.code');
    expect(code).toHaveAttribute('autocomplete', 'one-time-code');
    await user.click(code);
    await user.paste('123456');
    expect(code).toHaveValue('123456');
  });

  it('shows the board refusal', async () => {
    const board = new FakeBoard().on(
      'POST /auth/login',
      new Reply(401, { error: 'unauthenticated', message: 'Wrong email or password.' }),
    );
    const { user } = await renderApp(board, '/', null);
    await user.type(screen.getByTestId('signin.email'), 'a@b.c');
    await user.type(screen.getByTestId('signin.password'), 'x');
    await user.click(screen.getByTestId('signin.submit'));
    expect(await screen.findByText('Wrong email or password.')).toBeInTheDocument();
  });

  it('shows how long a 429 waits, and when only an administrator can help', async () => {
    const board = new FakeBoard().on(
      'POST /auth/login',
      new Reply(429, { error: 'too_many_attempts', message: 'wait' }, { 'Retry-After': '90' }),
    );
    const { user } = await renderApp(board, '/', null);
    await user.type(screen.getByTestId('signin.email'), 'a@b.c');
    await user.type(screen.getByTestId('signin.password'), 'x');
    await user.click(screen.getByTestId('signin.submit'));
    expect(await screen.findByText('Too many attempts. Try again in 2 minutes.')).toBeInTheDocument();
    board.on('POST /auth/login', new Reply(429, { error: 'too_many_attempts', message: 'stopped' }));
    await user.click(screen.getByTestId('signin.submit'));
    expect(await screen.findByText('Too many attempts. An administrator must unlock this account.')).toBeInTheDocument();
  });

  describe('the second step', () => {
    const passwordRight = (methods: string[]) =>
      boardWith([summaryJson({ key: 'AC-1' })])
        .on('POST /auth/login', { mfa_required: true, ticket: 'tick', methods })
        .on('POST /auth/mfa', { user: userJson() })
        .on('GET /orgs', [orgJson()]);

    const toSecondStep = async (board: FakeBoard) => {
      const view = await renderApp(board, '/', null);
      await view.user.type(screen.getByTestId('signin.email'), 'kim@example.com');
      await view.user.type(screen.getByTestId('signin.password'), 'pw');
      await view.user.click(screen.getByTestId('signin.submit'));
      await screen.findByRole('heading', { name: 'Second step' });
      return view;
    };

    afterEach(() => {
      Object.defineProperty(navigator, 'credentials', { configurable: true, value: undefined });
    });

    it('takes a code, signs in, and shows the board', async () => {
      const board = passwordRight(['totp', 'recovery_code']);
      const { user } = await toSecondStep(board);
      expect(screen.queryByTestId('signin.passkey')).not.toBeInTheDocument();
      await user.click(screen.getByTestId('signin.verify'));
      expect(screen.getByText('Enter a code.')).toBeInTheDocument();
      expect(board.sent('POST /auth/mfa')).toHaveLength(0);
      await user.type(screen.getByTestId('signin.code'), ' 123456 ');
      await user.click(screen.getByTestId('signin.verify'));
      expect(await screen.findByTestId('card.AC-1')).toBeInTheDocument();
      expect(board.sent('POST /auth/mfa')[0].body).toEqual({ ticket: 'tick', code: '123456' });
    });

    it('stays on a wrong code, and starts again from the password', async () => {
      const board = passwordRight(['totp']).on(
        'POST /auth/mfa',
        new Reply(401, { error: 'unauthenticated', message: 'that code is not right' }),
      );
      const { user } = await toSecondStep(board);
      await user.type(screen.getByTestId('signin.code'), '000000');
      await user.click(screen.getByTestId('signin.verify'));
      expect(await screen.findByText('that code is not right')).toBeInTheDocument();
      expect(screen.getByRole('heading', { name: 'Second step' })).toBeInTheDocument();
      await user.click(screen.getByTestId('signin.back'));
      expect(screen.getByTestId('signin.email')).toHaveValue('kim@example.com');
      expect(screen.getByTestId('signin.password')).toHaveValue('');
    });

    it('offers a passkey only where the account has one and the browser can', async () => {
      const { user } = await toSecondStep(passwordRight(['passkey', 'recovery_code']));
      expect(screen.queryByTestId('signin.passkey')).not.toBeInTheDocument();
      expect(screen.getByTestId('signin.nopasskey')).toBeInTheDocument();
      await user.click(screen.getByTestId('signin.back'));
    });

    it('signs in with a passkey: the challenge, the browser, then the answer', async () => {
      const get = vi.fn().mockResolvedValue({
        id: 'BQ',
        rawId: new Uint8Array([5]).buffer,
        type: 'public-key',
        getClientExtensionResults: () => ({}),
        response: {
          authenticatorData: new Uint8Array([6]).buffer,
          clientDataJSON: new Uint8Array([7]).buffer,
          signature: new Uint8Array([8]).buffer,
          userHandle: null,
        },
      });
      Object.defineProperty(navigator, 'credentials', { configurable: true, value: { get } });
      const board = passwordRight(['passkey', 'totp']).on('POST /auth/mfa/passkey', {
        options: { publicKey: { challenge: 'AQ', rpId: 'board.test', allowCredentials: [] } },
      });
      const { user } = await toSecondStep(board);
      await user.click(screen.getByTestId('signin.passkey'));
      expect(await screen.findByTestId('card.AC-1')).toBeInTheDocument();
      expect(board.sent('POST /auth/mfa/passkey')[0].body).toEqual({ ticket: 'tick' });
      expect(board.sent('POST /auth/mfa')[0].body).toEqual({
        ticket: 'tick',
        passkey: {
          id: 'BQ',
          rawId: 'BQ',
          type: 'public-key',
          extensions: {},
          response: { authenticatorData: 'Bg', clientDataJSON: 'Bw', signature: 'CA', userHandle: null },
        },
      });
    });

    it('says so when the passkey prompt is cancelled, and the code still works', async () => {
      const get = vi.fn().mockRejectedValue(new DOMException('cancelled', 'NotAllowedError'));
      Object.defineProperty(navigator, 'credentials', { configurable: true, value: { get } });
      const board = passwordRight(['passkey', 'totp']).on('POST /auth/mfa/passkey', {
        options: { publicKey: { challenge: 'AQ' } },
      });
      const { user } = await toSecondStep(board);
      await user.click(screen.getByTestId('signin.passkey'));
      expect(await screen.findByText('No passkey was used. Try again, or use another way.')).toBeInTheDocument();
      expect(board.sent('POST /auth/mfa')).toHaveLength(0);
      await user.type(screen.getByTestId('signin.code'), '123456');
      await user.click(screen.getByTestId('signin.verify'));
      expect(await screen.findByTestId('card.AC-1')).toBeInTheDocument();
    });

    it('shows a 429 on a code with its wait', async () => {
      const board = passwordRight(['totp']).on(
        'POST /auth/mfa',
        new Reply(429, { error: 'too_many_attempts', message: 'wait' }, { 'Retry-After': '30' }),
      );
      const { user } = await toSecondStep(board);
      await user.type(screen.getByTestId('signin.code'), '000000');
      await user.click(screen.getByTestId('signin.verify'));
      expect(await screen.findByText('Too many attempts. Try again in 30 seconds.')).toBeInTheDocument();
    });
  });

  it('opens an open session at start-up, without asking anyone to sign in', async () => {
    const board = boardWith([summaryJson({ key: 'AC-1' })])
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson()]);
    await renderApp(board, '/', null);
    expect(await screen.findByTestId('card.AC-1')).toBeInTheDocument();
  });

  it('a 401 at start-up shows the sign-in screen with no complaint', async () => {
    await renderApp(new FakeBoard(), '/', null);
    expect(screen.getByTestId('signin.submit')).toBeInTheDocument();
    expect(screen.queryByText('Your session ended. Sign in again.')).not.toBeInTheDocument();
  });

  it('a handoff link signs in and opens the item it names', async () => {
    const board = new FakeBoard()
      .on('POST /auth/exchange', { user: userJson() })
      .on('GET /orgs', [orgJson('AC', 'acme', 'reporter')])
      .on('GET /items/AC-1', itemJson());
    await renderApp(board, '/exchange?code=abc&item=AC-1', null);
    expect(await screen.findByText('Statement totals overflow')).toBeInTheDocument();
    expect(board.sent('POST /auth/exchange')[0].body).toEqual({ code: 'abc', cookie: true });
  });

  it('takes the code out of the address before it is sent anywhere', async () => {
    let addressAtRequest = '';
    const board = new FakeBoard()
      .on('POST /auth/exchange', () => {
        addressAtRequest = window.location.href;
        return { user: userJson() };
      })
      .on('GET /orgs', [orgJson('AC', 'acme', 'reporter')])
      .on('GET /items/AC-1', itemJson());
    await renderApp(board, '/exchange?code=abc&item=AC-1', null);
    await screen.findByText('Statement totals overflow');
    expect(addressAtRequest).toMatch(/#\/exchange\?item=AC-1$/);
    expect(window.location.hash).toBe('#/items/AC-1');
  });

  describe('a handoff link for someone already signed in', () => {
    const live = () =>
      new FakeBoard()
        .on('POST /auth/exchange', { user: userJson() })
        .on('GET /orgs', [orgJson()])
        .on('GET /items/AC-1', itemJson());

    it('swaps nothing: the code leaves the address and the item opens', async () => {
      const board = live();
      await renderApp(board, '/exchange?code=abc&item=AC-1');
      expect(await screen.findByText('Statement totals overflow')).toBeInTheDocument();
      expect(board.sent('POST /auth/exchange')).toHaveLength(0);
      expect(window.location.hash).toBe('#/items/AC-1');
      expect(window.location.href).not.toContain('abc');
    });

    it('finds a cookie first, since a fresh page does not know it is signed in', async () => {
      const board = live();
      let addressAtFirstRequest = '';
      board.on('GET /me', () => {
        addressAtFirstRequest ||= window.location.href;
        return meJson();
      });
      await renderApp(board, '/exchange?code=abc&item=AC-1', null);
      expect(await screen.findByText('Statement totals overflow')).toBeInTheDocument();
      expect(board.sent('POST /auth/exchange')).toHaveLength(0);
      expect(addressAtFirstRequest).not.toContain('abc');
      expect(window.location.hash).toBe('#/items/AC-1');
    });

    it('with no item named, goes to the board', async () => {
      const board = live()
        .on('GET /orgs/AC/projects', [projectJson()])
        .on('GET /orgs/AC/items', [summaryJson({ key: 'AC-1' })]);
      await renderApp(board, '/exchange?code=abc');
      expect(await screen.findByTestId('card.AC-1')).toBeInTheDocument();
      expect(board.sent('POST /auth/exchange')).toHaveLength(0);
    });
  });

  it('a handoff link that did not work says so, with no code left in the address', async () => {
    const board = new FakeBoard().on('POST /auth/exchange', new Reply(401, { error: 'unauthenticated', message: 'Expired.' }));
    await renderApp(board, '/exchange?code=old', null);
    expect(await screen.findByText('This sign-in link did not work')).toBeInTheDocument();
    expect(screen.getByText('Expired.')).toBeInTheDocument();
    expect(window.location.href).not.toContain('old');
  });

  it('a handoff link that did not work still leads to its item, once signed in', async () => {
    const board = new FakeBoard()
      .on('POST /auth/exchange', new Reply(401, { error: 'unauthenticated', message: 'Expired.' }))
      .on('POST /auth/login', { user: userJson() })
      .on('GET /me', () =>
        board.sent('POST /auth/login').length > 0 ? meJson() : new Reply(401, { error: 'unauthenticated', message: 'sign in first' }),
      )
      .on('GET /orgs', [orgJson()])
      .on('GET /items/AC-1', itemJson());
    const { user } = await renderApp(board, '/exchange?code=old&item=AC-1', null);
    await user.click(await screen.findByRole('button', { name: 'Continue' }));
    await user.type(await screen.findByTestId('signin.email'), 'kim@example.com');
    await user.type(screen.getByTestId('signin.password'), 'pw');
    await user.click(screen.getByTestId('signin.submit'));
    expect(await screen.findByText('Statement totals overflow')).toBeInTheDocument();
  });

  it('a plain link to an item returns to it after both steps of signing in', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { mfa_required: true, ticket: 'tick', methods: ['totp'] })
      .on('POST /auth/mfa', { user: userJson() })
      .on('GET /orgs', [orgJson(), orgJson('AD', 'Agency', 'staff')])
      .on('GET /items/AD-1', itemJson({ key: 'AD-1' }));
    const { user, session } = await renderApp(board, '/items/AD-1', null);
    await user.type(screen.getByTestId('signin.email'), 'kim@example.com');
    await user.type(screen.getByTestId('signin.password'), 'pw');
    await user.click(screen.getByTestId('signin.submit'));
    await user.type(await screen.findByTestId('signin.code'), '123456');
    await user.click(screen.getByTestId('signin.verify'));
    expect(await screen.findByText('Statement totals overflow')).toBeInTheDocument();
    expect(window.location.hash).toBe('#/items/AD-1');
    expect(session.org?.key).toBe('AD');
  });

  it('several orgs and none chosen: the org list', async () => {
    const board = new FakeBoard().on('GET /orgs', [orgJson(), orgJson('AD', 'Agency', 'reporter')]);
    await renderApp(board);
    expect(await screen.findByText('Organizations')).toBeInTheDocument();
    expect(screen.getByTestId('org.AD')).toHaveTextContent('AD · Reporter');
  });
});

describe('watching for a person', () => {
  it('counts input anywhere in the app, so an idle session wakes on the next touch', async () => {
    const board = boardWith([summaryJson({ key: 'AC-1' })]);
    await renderApp(board);
    await screen.findByTestId('card.AC-1');
    const now = Date.now();
    const spy = vi.spyOn(Date, 'now');
    try {
      spy.mockReturnValue(now + idleAfterMs + 1000);
      expect(isIdle()).toBe(true);
      fireEvent.keyDown(document.body, { key: 'a' });
      expect(isIdle()).toBe(false);
    } finally {
      spy.mockRestore();
    }
  });

  it('stops listening when the app goes', async () => {
    const board = boardWith([summaryJson({ key: 'AC-1' })]);
    const { unmount } = await renderApp(board);
    await screen.findByTestId('card.AC-1');
    // The clock is module state, and the test before this one left it ahead.
    fireEvent.keyDown(document.body, { key: 'a' });
    unmount();
    const now = Date.now();
    const spy = vi.spyOn(Date, 'now');
    try {
      spy.mockReturnValue(now + idleAfterMs + 1000);
      window.dispatchEvent(new Event('keydown'));
      expect(isIdle()).toBe(true);
    } finally {
      spy.mockRestore();
    }
  });
});

describe('the board', () => {
  it('puts each card in its column, with what it waits for and its parts', async () => {
    const board = boardWith([
      summaryJson({ key: 'AC-1', state: 'plan', waiting: { kind: 'approval', station: 'plan' } }),
      summaryJson({
        key: 'AC-2',
        state: 'build',
        parts: [
          partRowJson('AC-2.1', 1, 'api', 'test', 'core', { pullRequest: 5 }),
          partRowJson('AC-2.2', 2, 'api', 'build', 'ui', {
            stack: { index: 2, size: 2 },
            blocked: true,
            waits: [{ key: 'AC-2.1', until: 'stack', reached: false }],
          }),
        ],
      }),
      summaryJson({ key: 'AC-3', state: 'close', outcome: 'wont_do', internal: true }),
    ]);
    await renderApp(board);
    const plan = await screen.findByTestId('column.plan');
    expect(within(plan).getByTestId('card.AC-1')).toBeInTheDocument();
    expect(screen.getByTestId('card.waiting.AC-1')).toHaveTextContent('Plan to approve');
    const build = screen.getByTestId('column.build');
    expect(within(build).getByTestId('card.parts.AC-2')).toHaveTextContent('1/2 parts merged');
    expect(screen.getByTestId('card.part.AC-2.2.tag')).toHaveTextContent('2/2 api');
    expect(screen.getByTestId('card.part.place.AC-2.2')).toHaveTextContent('2/2 api');
    expect(screen.getByTestId('card.part.pr.AC-2.1')).toHaveTextContent('#5');
    expect(screen.getByTestId('card.part.state.AC-2.1')).toHaveTextContent('Test');
    expect(screen.getByTestId('card.part.waits.AC-2.2')).toHaveTextContent('waits for AC-2.1');
    expect(screen.getByTestId('card.outcome.AC-3')).toHaveTextContent("Won't do");
    expect(within(screen.getByTestId('card.AC-3')).getByText('Internal')).toBeInTheDocument();
    expect(screen.getByTestId('column.empty.ship')).toBeInTheDocument();
  });

  it("says what waits for staff's merge: on the card, a part's row and the item page with its pull request", async () => {
    const parts = [
      {
        ...partRowJson('AC-8.1', 1, 'api', 'review', 'core', { pullRequest: 5 }),
        waiting: { kind: 'merge', on: 'staff' },
        needs_you: true,
      },
    ];
    const board = boardWith([
      summaryJson({ key: 'AC-7', state: 'review', waiting: { kind: 'merge' } }),
      summaryJson({ key: 'AC-8', state: 'build', parts, needs_you: true }),
    ]).on('GET /items/AC-7', itemJson({ key: 'AC-7', state: 'review', waiting: { kind: 'merge' }, moves: [] }));
    const { user } = await renderApp(board);
    const card = await screen.findByTestId('card.AC-7');
    expect(screen.getByTestId('card.waiting.AC-7')).toHaveTextContent('Waits for you to merge');
    expect(screen.getByTestId('card.part.waiting.AC-8.1')).toHaveTextContent('waits for you to merge');
    await user.click(card);
    expect(await screen.findByTestId('item.waiting')).toHaveTextContent('Waits for you to merge');
    expect(screen.getByTestId('item.merge.#320')).toHaveAttribute(
      'href',
      'https://github.com/acme/acme-api/pull/320',
    );
  });

  it('says on a card and a part row that CI failed again on the pull request waiting for the merge', async () => {
    const parts = [
      {
        ...partRowJson('AC-8.1', 1, 'api', 'review', 'core', { pullRequest: 5 }),
        waiting: { kind: 'merge', on: 'staff', ci_failed: ['lint'] },
        needs_you: true,
      },
    ];
    const board = boardWith([
      summaryJson({ key: 'AC-7', state: 'review', waiting: { kind: 'merge', ci_failed: ['test (ubuntu)'] } }),
      summaryJson({ key: 'AC-8', state: 'build', parts, needs_you: true }),
    ]);
    await renderApp(board);
    expect(await screen.findByTestId('card.waiting.AC-7')).toHaveTextContent(
      'Waits for you to merge · CI failed again: test (ubuntu)',
    );
    expect(screen.getByTestId('card.part.waiting.AC-8.1')).toHaveTextContent('waits for you to merge · CI failed again: lint');
  });

  it("a part row says its stack place and short repository in a tag, and its own title without the [repo i/n] prefix", async () => {
    const parts = [
      partRowJson('AC-6.1', 1, 'acme-api', 'review', '[api 1/2] api: accept a discount code', {
        stack: { index: 1, size: 2 },
        pullRequest: 318,
      }),
      partRowJson('AC-6.2', 2, 'acme-api', 'build', '[api 2/2] api: price the discount', {
        stack: { index: 2, size: 2 },
        blocked: true,
        waits: [{ key: 'AC-6.1', until: 'stack', reached: false }],
      }),
      partRowJson('AC-6.3', 3, 'acme-web', 'plan', 'Show the discount'),
    ];
    const board = boardWith([summaryJson({ key: 'AC-6', state: 'build', parts })]).on(
      'GET /items/AC-6',
      itemJson({ key: 'AC-6', state: 'build', parts, moves: [] }),
    );
    const { user } = await renderApp(board);
    const card = await screen.findByTestId('card.AC-6');
    expect(screen.getByTestId('card.part.AC-6.1.tag')).toHaveTextContent('1/2 api');
    expect(screen.getByTestId('card.part.AC-6.3.tag')).toHaveTextContent('web');
    expect(screen.getByTestId('card.part.AC-6.1')).toHaveTextContent('api: accept a discount code');
    expect(card).not.toHaveTextContent('[api 1/2]');
    expect(card).not.toHaveTextContent('acme-api');
    expect(screen.getByTestId('card.part.AC-6.1')).toHaveTextContent('#318 · Review');
    await user.click(card);
    expect(await screen.findByTestId('part.AC-6.2.tag')).toHaveTextContent('2/2 api');
    expect(screen.getByTestId('part.AC-6.2')).toHaveTextContent('api: price the discount');
    expect(screen.getByTestId('part.AC-6.2')).not.toHaveTextContent('[api 2/2]');
    expect(screen.getByTestId('part.pr.AC-6.1')).toHaveTextContent('#318');
    expect(screen.getByTestId('part.state.AC-6.1')).toHaveTextContent('Review');
  });

  it('reads the change count before the cards', async () => {
    const board = boardWith([]);
    await renderApp(board);
    await screen.findByTestId('board');
    await waitFor(() => expect(board.sent('GET /orgs/AC/items')).toHaveLength(1));
    const first = board.requests.findIndex((r) => r.path === '/orgs/AC/changes');
    const items = board.requests.findIndex((r) => r.path === '/orgs/AC/items');
    expect(first).toBeLessThan(items);
  });

  it('staff switch to the list and filter it by state', async () => {
    const board = boardWith([summaryJson({ key: 'AC-1' })]);
    const { user } = await renderApp(board);
    await screen.findByTestId('board');
    await user.click(screen.getByTestId('items.toggle'));
    await pick(user, 'state', 'build');
    await waitFor(() =>
      expect(board.sent('GET /orgs/AC/items').some((r) => r.query.get('state') === 'build')).toBe(true),
    );
  });

  it('shows the project filter when the org has several, and reads the chosen one', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson(), projectJson('gym', 'Gym')])
      .on('GET /orgs/AC/items', [summaryJson({ key: 'AC-1' })]);
    const { user } = await renderApp(board);
    await screen.findByTestId('filter.project');
    await pick(user, 'project', 'gym');
    await waitFor(() =>
      expect(board.sent('GET /orgs/AC/items').some((r) => r.query.get('project') === 'gym')).toBe(true),
    );
    expect(screen.getByTestId('card.project.AC-1')).toHaveTextContent('Main');
  });

  it('a reporter sees their issues on the board, without the staff sections', async () => {
    const board = boardWith([summaryJson({ key: 'AC-1' })]);
    const { user } = await renderApp(board, '/', 'reporter');
    expect(await screen.findByText('My issues')).toBeInTheDocument();
    expect(screen.queryByTestId('nav.insights')).toBeNull();
    // The board first, like staff; the card sits in its state's column.
    expect(await screen.findByTestId('board')).toBeInTheDocument();
    expect(within(screen.getByTestId('column.plan')).getByTestId('card.AC-1')).toBeInTheDocument();
    // A reporter's items are their space's.
    await waitFor(() => expect(screen.getByTestId('page-where')).toHaveTextContent('acme · Acme Travel'));
    // The list is one click away, with its state filter.
    await user.click(screen.getByTestId('items.toggle'));
    expect(await screen.findByTestId('filter.state')).toBeInTheDocument();
    expect(screen.queryByTestId('board')).toBeNull();
  });
});

describe('priority and labels', () => {
  it('marks every card with its priority as Jira does, shows the labels, and narrows to a pressed label', async () => {
    const board = boardWith([
      summaryJson({ key: 'AC-1', priority: 'urgent', labels: ['money', 'refunds'] }),
      summaryJson({ key: 'AC-2', priority: 'normal' }),
    ]);
    const { user } = await renderApp(board, '/');
    const card = await screen.findByTestId('card.AC-1');
    expect(within(card).getByRole('img', { name: 'Priority: urgent' })).toHaveAttribute('data-priority', 'urgent');
    expect(within(card).getByTestId('card.labels.AC-1')).toHaveTextContent('moneyrefunds');
    // Normal is marked too, with Jira's equals sign.
    expect(within(screen.getByTestId('card.AC-2')).getByRole('img', { name: 'Priority: normal' })).toBeInTheDocument();
    await user.click(within(card).getByText('money'));
    await waitFor(() => expect(board.sent('GET /orgs/AC/items').at(-1)!.query.get('label')).toBe('money'));
    expect(screen.getByTestId('filter.label')).toHaveTextContent('money');
    // The card did not open.
    expect(screen.queryByTestId('item.marks')).not.toBeInTheDocument();
  });

  it('searches, filters by priority, kind and several labels, and sorts', async () => {
    const board = boardWith([
      summaryJson({ key: 'AC-1', priority: 'urgent', labels: ['error', 'mod-payments'] }),
      summaryJson({ key: 'AC-2', priority: 'low', labels: ['feature'] }),
    ]);
    const { user } = await renderApp(board, '/');
    await screen.findByTestId('card.AC-1');
    const last = () => board.sent('GET /orgs/AC/items').at(-1)!.query;

    await user.type(screen.getByTestId('items.search'), 'refund tax{Enter}');
    await waitFor(() => expect(last().get('q')).toBe('refund tax'));
    // A filter that takes several stays open while choosing.
    await pick(user, 'priority', 'urgent');
    await user.click(screen.getByTestId('filter.priority.high'));
    await waitFor(() => expect(last().get('priority')).toBe('urgent,high'));
    expect(screen.getByTestId('filter.priority')).toHaveTextContent('Urgent +1');
    await pick(user, 'kind', 'bug');
    await waitFor(() => expect(last().get('kind')).toBe('bug'));
    await pick(user, 'label', 'error');
    await user.click(screen.getByTestId('filter.label.mod-payments'));
    await waitFor(() => expect(last().get('label')).toBe('error,mod-payments'));
    await pick(user, 'sort', 'updated');
    await waitFor(() => expect(last().get('sort')).toBe('updated'));
    // Choosing a chosen priority again drops it; one press clears every filter, not the order.
    await pick(user, 'priority', 'high');
    await waitFor(() => expect(last().get('priority')).toBe('urgent'));
    await user.click(screen.getByTestId('filter.clear'));
    await waitFor(() => {
      const query = last();
      expect(['q', 'priority', 'kind', 'label'].map((k) => query.get(k))).toEqual([null, null, null, null]);
      expect(query.get('sort')).toBe('updated');
    });
    expect(screen.getByTestId('items.search')).toHaveValue('');
  });

  it('gives a reporter the search, the kinds and the order, never staff\'s priority', async () => {
    const board = boardWith([summaryJson({ key: 'AC-1', priority: null, labels: [] })]);
    const { user } = await renderApp(board, '/', 'reporter');
    await screen.findByTestId('card.AC-1');
    expect(screen.queryByTestId('filter.priority')).toBeNull();
    expect(screen.queryByRole('img', { name: /Priority/ })).toBeNull();
    const sort = screen.getByTestId('filter.sort');
    expect(sort).toHaveTextContent('Newest');
    await user.click(sort);
    expect(await screen.findByTestId('filter.sort.newest')).toBeInTheDocument();
    expect(screen.queryByTestId('filter.sort.priority')).toBeNull();
    await user.keyboard('{Escape}');
    await pick(user, 'kind', 'feature');
    await waitFor(() => expect(board.sent('GET /orgs/AC/items').at(-1)!.query.get('kind')).toBe('feature'));
  });

  it('lets staff set the priority and edit the labels of an item', async () => {
    const item = itemJson({ key: 'AC-1' });
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /items/AC-1', { ...item, priority: 'normal', labels: ['money'] })
      .on('PUT /items/AC-1/priority', { ...item, priority: 'urgent', labels: ['money'] })
      .on('POST /items/AC-1/labels', { ...item, priority: 'urgent', labels: ['gdpr'] });
    const { user } = await renderApp(board, '/items/AC-1');
    expect(await screen.findByTestId('item.marks')).toHaveTextContent('Normal');
    await user.click(screen.getByTestId('item.priority'));
    await user.click(await screen.findByTestId('priorityTo.urgent'));
    await waitFor(() => expect(board.sent('PUT /items/AC-1/priority')[0].body).toEqual({ priority: 'urgent' }));
    await user.click(screen.getByTestId('item.labels'));
    const field = await screen.findByTestId('labels.field');
    await user.clear(field);
    await user.type(field, 'GDPR');
    await user.click(screen.getByTestId('labels.submit'));
    await waitFor(() =>
      expect(board.sent('POST /items/AC-1/labels')[0].body).toEqual({ add: ['gdpr'], remove: ['money'] }),
    );
    expect(await screen.findByTestId('item.marks')).toHaveTextContent('gdpr');
  });
});

describe('an item', () => {
  it('shows its header, contract and timeline', async () => {
    const board = new FakeBoard().on(
      'GET /items/AC-1',
      itemJson({
        contract: { directive: 'Keep the totals in the box', context: '', verification: 'At 360 px' },
        timeline: [
          entryJson(1, 'filed', { state: 'plan' }, 'reporter', 'Ana'),
          entryJson(2, 'artifact', {
            artifact_id: triageArtifactId,
            station: 'triage',
            verdict: 'pass',
            summary: 'Defined.',
            cost_usd_micros: 310000,
            flags: [],
          }),
        ],
      }),
    );
    await renderApp(board, '/items/AC-1');
    expect(await screen.findByText('Statement totals overflow')).toBeInTheDocument();
    expect(screen.getByTestId('item.state')).toHaveTextContent('Plan');
    expect(screen.getByTestId('item.space')).toHaveTextContent('Acme Travel');
    expect(screen.getByText('Keep the totals in the box')).toBeInTheDocument();
    expect(screen.getByText('Ana filed this item in Plan')).toBeInTheDocument();
    expect(screen.getByTestId(`artifact.${triageArtifactId}`)).toHaveTextContent('$0.31');
    expect(screen.getByTestId('step.triage')).toHaveTextContent('Triage · next');
  });

  it('approves a plan that passed', async () => {
    const plan = {
      station: 'plan',
      artifact_id: 'art-plan',
      verdict: 'pass',
      summary: 'Three steps.',
      at: '2026-10-17T09:00:00Z',
      approved: false,
    };
    const board = new FakeBoard()
      .on(
        'GET /items/AC-1',
        itemJson({
          waiting: { kind: 'approval', station: 'plan' },
          stations: [plan],
          reruns: ['plan'],
          moves: [{ to: 'spec', requires: ['plan'], ready: true, reason: false }],
        }),
      )
      .on('POST /items/AC-1/moves', itemJson({ state: 'spec', moves: [] }));
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('review.plan.approve'));
    await waitFor(() => expect(board.sent('POST /items/AC-1/moves')[0]?.body).toEqual({ to: 'spec' }));
    await waitFor(() => expect(screen.getByTestId('item.state')).toHaveTextContent('Spec'));
  });

  it('a plan that did not pass cannot be approved; it is sent back with feedback', async () => {
    const board = new FakeBoard()
      .on(
        'GET /items/AC-1',
        itemJson({
          stations: [
            { station: 'plan', artifact_id: 'art-plan', verdict: 'fail', summary: 'Unclear.', at: '2026-10-17T09:00:00Z' },
          ],
          reruns: ['plan'],
          moves: [{ to: 'spec', requires: ['plan'], ready: false, reason: false }],
        }),
      )
      .on('POST /items/AC-1/rerun', itemJson());
    const { user } = await renderApp(board, '/items/AC-1');
    expect(await screen.findByTestId('review.plan.approve')).toBeDisabled();
    expect(screen.getByText('Only a plan that passed can be approved; send it back.')).toBeInTheDocument();
    await user.click(screen.getByTestId('review.plan.sendBack'));
    await user.click(screen.getByTestId('reason.submit'));
    expect(screen.getByText('A reason is required.')).toBeInTheDocument();
    await user.type(screen.getByTestId('reason.field'), 'Name the files');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() =>
      expect(board.sent('POST /items/AC-1/rerun')[0]?.body).toEqual({ station: 'plan', feedback: 'Name the files' }),
    );
  });

  it('closing as won’t do asks why; a refusal with details shows them', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson())
      .on(
        'POST /items/AC-1/moves',
        new Reply(422, { error: 'invalid', message: 'The move was refused.', details: ['A reason is required.'] }),
      );
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('item.more'));
    await user.click(screen.getByTestId('move.close'));
    expect(screen.getByText('Close AC-1')).toBeInTheDocument();
    await user.type(screen.getByTestId('reason.field'), 'Duplicate of AC-2');
    await user.click(screen.getByTestId('reason.submit'));
    expect(await screen.findByText('Refused')).toBeInTheDocument();
    expect(screen.getByText('The move was refused.')).toBeInTheDocument();
    expect(board.sent('POST /items/AC-1/moves')[0].body).toEqual({ to: 'close', reason: 'Duplicate of AC-2' });
  });

  it('staff act on a held station: run it again, send it back or skip it', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'review', waiting: { kind: 'held', station: 'check', verdict: 'fail' }, moves: [] }))
      .on('POST /items/AC-1/rerun', itemJson({ state: 'review', moves: [] }))
      .on('POST /items/AC-1/skip', itemJson({ state: 'review', moves: [] }));
    const { user } = await renderApp(board, '/items/AC-1');
    expect(await screen.findByTestId('step.check')).toHaveTextContent('Check · fail');
    await user.click(screen.getByTestId('held.skip'));
    await user.type(screen.getByTestId('reason.field'), 'Flaky test');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() =>
      expect(board.sent('POST /items/AC-1/skip')[0]?.body).toEqual({ station: 'check', reason: 'Flaky test' }),
    );
  });

  it('staff copy the command that takes the held station into their own Claude Code session', async () => {
    const board = new FakeBoard().on(
      'GET /items/AC-1',
      itemJson({ state: 'review', waiting: { kind: 'held', station: 'check', verdict: 'fail' }, moves: [] }),
    );
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('item.sessionCommand'));
    expect(await navigator.clipboard.readText()).toBe('/thrum:station AC-1 check');
  });

  it('a reporter sees no staff actions', async () => {
    const board = new FakeBoard().on(
      'GET /items/AC-1',
      itemJson({ state: 'review', waiting: { kind: 'held', station: 'check', verdict: 'fail' }, moves: [] }),
    );
    await renderApp(board, '/items/AC-1', 'reporter');
    await screen.findByTestId('step.check');
    expect(screen.queryByTestId('held.runAgain')).toBeNull();
    expect(screen.queryByTestId('item.sessionCommand')).toBeNull();
    expect(screen.queryByTestId('item.more')).toBeNull();
  });

  it('staff clear their thinking override with nulls', async () => {
    const thinking = [
      {
        station: 'plan',
        model: 'opus',
        effort: 'high',
        chosen_by: 'staff',
        capped: false,
        ask: { model: 'sonnet' },
        artifact_id: 'a-1',
        staff: { model: 'opus', effort: 'high' },
      },
    ];
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ thinking }))
      .on('PUT /items/AC-1/thinking', itemJson());
    const { user } = await renderApp(board, '/items/AC-1');
    expect(await screen.findByTestId('thinking.value.plan')).toHaveTextContent('opus · high');
    expect(screen.getByTestId('thinking.by.plan')).toHaveTextContent("set by staff · asked sonnet · the step's");
    await user.click(screen.getByTestId('thinking.clear.plan'));
    await waitFor(() =>
      expect(board.sent('PUT /items/AC-1/thinking')[0]?.body).toEqual({ station: 'plan', model: null, effort: null }),
    );
  });

  it('a part shows its stack and its family as rows and a graph', async () => {
    const family = [
      partRowJson('AC-2.1', 1, 'api', 'test', 'core', { stack: { index: 1, size: 2 } }),
      partRowJson('AC-2.2', 2, 'api', 'build', 'ui', {
        stack: { index: 2, size: 2 },
        waits: [{ key: 'AC-2.1', until: 'stack', reached: true }],
      }),
    ];
    const part = itemJson({
      key: 'AC-2.2',
      state: 'build',
      moves: [],
      part_of: { key: 'AC-2', title: 'Profit report', number: 2, repository: 'api', tasks: '', stack: { index: 2, size: 2 }, behind: true, base: 'thrum/ac-2.1' },
    });
    const board = new FakeBoard()
      .on('GET /items/AC-2.2', part)
      .on('GET /items/AC-2', itemJson({ key: 'AC-2', state: 'build', parts: family, moves: [] }));
    await renderApp(board, '/items/AC-2.2');
    expect(await screen.findByTestId('item.partOf')).toHaveTextContent('Part 2 of AC-2: Profit report');
    expect(screen.getByTestId('item.stack')).toHaveTextContent('api 2/2');
    expect(screen.getByTestId('item.base')).toHaveTextContent('builds on thrum/ac-2.1');
    expect(screen.getByTestId('item.behind')).toBeInTheDocument();
    expect(await screen.findByTestId('graph.node.AC-2.1')).toBeInTheDocument();
    const edge = screen.getByTestId('edge.AC-2.1>AC-2.2');
    expect(edge.getAttribute('data-stack')).toBe('true');
    expect(edge.getAttribute('data-met')).toBe('true');
  });

  it('opens an artifact', async () => {
    const board = new FakeBoard().on(`GET /artifacts/${triageArtifactId}`, triageArtifactJson());
    await renderApp(board, `/artifacts/${triageArtifactId}`);
    expect(await screen.findByText('Triage station')).toBeInTheDocument();
    expect(screen.getByText('claude-opus-5-5')).toBeInTheDocument();
    expect(screen.getByText('18 400 in · 1 200 out')).toBeInTheDocument();
    expect(screen.queryByTestId('artifact.cause')).toBeNull();
  });

  it("says why an error run ended, when its runner could tell", async () => {
    const board = new FakeBoard().on(`GET /artifacts/${triageArtifactId}`, {
      ...triageArtifactJson(),
      schema: 'artifact/v3',
      verdict: 'error',
      cause: 'repository_access',
    });
    await renderApp(board, `/artifacts/${triageArtifactId}`);
    expect(await screen.findByTestId('artifact.cause')).toHaveTextContent('The runner could not reach the repository');
  });

  it('shows the evidence in place: pictures open full size, recordings play', async () => {
    const id = triageArtifactId;
    const file = (name: string, media_type: string, bytes: number) => ({ name, media_type, sha256: 'a'.repeat(64), bytes });
    const board = new FakeBoard()
      .on(`GET /artifacts/${id}`, {
        ...triageArtifactJson(),
        files: [
          file('01-invoice-saved.png', 'image/png', 2048),
          file('02-refund-flow.webm', 'video/webm', 3_000_000),
          file('console.log', 'text/plain', 120),
        ],
      })
      .on(`GET /artifacts/${id}/files/01-invoice-saved.png`, 'png bytes')
      .on(`GET /artifacts/${id}/files/02-refund-flow.webm`, 'webm bytes');
    let made = 0;
    const create = vi.spyOn(URL, 'createObjectURL').mockImplementation(() => `blob:evidence-${++made}`);
    const revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
    try {
      const { user } = await renderApp(board, `/artifacts/${id}`);
      const picture = await screen.findByTestId('evidence.01-invoice-saved.png');
      await waitFor(() => expect(within(picture).getByRole('img')).toHaveAttribute('src', expect.stringMatching(/^blob:/)));
      expect(within(screen.getByTestId('artifact.pictures')).getByText('01-invoice-saved.png')).toBeInTheDocument();
      const recording = screen.getByTestId('evidence.02-refund-flow.webm');
      await waitFor(() => expect(recording.querySelector('video')).not.toBeNull());
      const video = recording.querySelector('video')!;
      expect(video).toHaveAttribute('controls');
      expect(video.getAttribute('src')).toMatch(/^blob:/);
      // Only the pictures and the recording are fetched; any other file stays a download.
      expect(screen.getByTestId('file.console.log')).toHaveTextContent('text/plain');
      expect(board.requests.filter((r) => r.path.includes('/files/')).map((r) => decodeURIComponent(r.path)).sort()).toEqual(
        [`/artifacts/${id}/files/01-invoice-saved.png`, `/artifacts/${id}/files/02-refund-flow.webm`],
      );
      // Each was fetched with the session, never by a URL a page could reuse.
      for (const r of board.requests.filter((r) => r.path.includes('/files/'))) expect(r.credentials).toBe('same-origin');

      await user.click(picture);
      const viewer = await screen.findByTestId('evidence.viewer');
      expect(within(viewer).getByRole('img')).toHaveAttribute('alt', '01-invoice-saved.png');
      await user.click(within(viewer).getByText('Close'));
      await waitFor(() => expect(screen.queryByTestId('evidence.viewer')).toBeNull());

      // Leaving the page gives every object URL back.
      const shown = create.mock.results.map((r) => r.value as string);
      cleanup();
      for (const url of shown) expect(revoke).toHaveBeenCalledWith(url);
    } finally {
      create.mockRestore();
      revoke.mockRestore();
    }
  });
});

describe('the item page', () => {
  it('shows the life cycle with the current column marked', async () => {
    const board = new FakeBoard().on('GET /items/AC-1', itemJson({ state: 'build', moves: [] }));
    await renderApp(board, '/items/AC-1');
    const steps = within(await screen.findByTestId('item.lifeCycle')).getAllByRole('listitem');
    expect(steps.map((s) => s.textContent)).toEqual(['Plan', 'Spec', 'Build', 'Review', 'Test', 'Ship', 'Close']);
    expect(steps[2]).toHaveAttribute('aria-current', 'step');
    expect(steps[1]).toHaveClass('done');
    expect(steps[3]).toHaveClass('ahead');
  });

  it('opens on the overview, and a tab is kept in the address', async () => {
    const board = new FakeBoard().on('GET /items/AC-1', itemJson({ state: 'spec' }));
    const { user } = await renderApp(board, '/items/AC-1');
    const overview = await screen.findByRole('tab', { name: 'Overview' });
    expect(overview).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('item.description')).toBeVisible();
    await user.click(screen.getByTestId('item.tab.activity'));
    expect(screen.getByTestId('item.tab.activity')).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('item.description')).not.toBeVisible();
    expect(window.location.hash).toContain('tab=activity');
  });

  it('has three tabs, and an address naming a former one opens where its content went', async () => {
    const board = new FakeBoard().on('GET /items/AC-1', { ...itemJson(), decisions: [decisionJson({ id: 'd-1', status: 'superseded' })] });
    await renderApp(board, '/items/AC-1?tab=timeline');
    const tabs = within(await screen.findByRole('tablist')).getAllByRole('tab');
    expect(tabs.map((t) => t.textContent?.replace(/\d+$/, ''))).toEqual(['Overview', 'Conversation', 'Activity']);
    expect(screen.getByTestId('item.tab.activity')).toHaveAttribute('aria-selected', 'true');
  });

  it('moves between tabs with the arrow keys', async () => {
    const board = new FakeBoard().on('GET /items/AC-1', itemJson());
    const { user } = await renderApp(board, '/items/AC-1');
    (await screen.findByTestId('item.tab.overview')).focus();
    await user.keyboard('{ArrowRight}');
    expect(screen.getByTestId('item.tab.conversation')).toHaveFocus();
    expect(screen.getByTestId('item.tab.conversation')).toHaveAttribute('aria-selected', 'true');
    await user.keyboard('{ArrowLeft}{ArrowLeft}');
    expect(screen.getByTestId('item.tab.activity')).toHaveFocus();
  });

  it('opens on the overview with the open decisions first while one waits, and counts them', async () => {
    const board = new FakeBoard().on('GET /items/AC-1', { ...itemJson(), decisions: [decisionJson({ id: 'd-1' }), decisionJson({ id: 'd-2', status: 'superseded' })] });
    await renderApp(board, '/items/AC-1');
    const tab = await screen.findByTestId('item.tab.overview');
    expect(tab).toHaveAttribute('aria-selected', 'true');
    expect(tab).toHaveTextContent('Overview1');
    const decisions = screen.getByTestId('item.decisions');
    expect(decisions).toBeVisible();
    expect(decisions.compareDocumentPosition(screen.getByTestId('item.description'))).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    expect(screen.queryByTestId('item.nextStep.decisions')).toBeNull();
  });

  it('Next step leads to the decisions from another tab', async () => {
    const board = new FakeBoard().on('GET /items/AC-1', { ...itemJson(), decisions: [decisionJson({ id: 'd-1' })] });
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('item.tab.activity'));
    await user.click(await screen.findByTestId('item.nextStep.decisions'));
    expect(screen.getByTestId('item.tab.overview')).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByTestId('item.decisions')).toBeVisible();
  });

  it('offers no Next step when there is nothing to do', async () => {
    const board = new FakeBoard().on('GET /items/AC-1', itemJson({ moves: [] }));
    await renderApp(board, '/items/AC-1');
    await screen.findByTestId('item.state');
    expect(screen.queryByTestId('item.nextStep')).toBeNull();
  });

  it('keeps closing as won’t do out of Next step, and closing in Ship in it', async () => {
    const close = { to: 'close', requires: [], ready: true, reason: true };
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'build', moves: [close] }))
      .on('GET /items/AC-2', itemJson({ key: 'AC-2', state: 'ship', moves: [close] }));
    const { unmount } = await renderApp(board, '/items/AC-1');
    await screen.findByTestId('item.state');
    expect(screen.queryByTestId('item.nextStep')).toBeNull();
    unmount();
    await renderApp(board, '/items/AC-2');
    expect(within(await screen.findByTestId('item.nextStep')).getByTestId('move.close')).toHaveTextContent('Close as done…');
  });

  it('staff send work built elsewhere to Review from the menu, naming its pull requests, never from Next step', async () => {
    const review = { to: 'review', requires: [], ready: true, reason: true };
    const ship = { to: 'ship', requires: [], ready: true, reason: true };
    const close = { to: 'close', requires: [], ready: true, reason: true };
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'plan', moves: [close, review, ship] }))
      .on('POST /items/AC-1/moves', itemJson({ state: 'review', moves: [] }));
    const { user } = await renderApp(board, '/items/AC-1');
    await screen.findByTestId('item.state');
    expect(screen.queryByTestId('item.nextStep')).toBeNull();
    await user.click(screen.getByTestId('item.more'));
    expect(screen.getByTestId('move.shippedElsewhere')).toBeInTheDocument();
    await user.click(screen.getByTestId('move.builtElsewhere'));
    expect(screen.getByText('AC-1 built elsewhere')).toBeInTheDocument();
    await user.type(screen.getByTestId('reason.field'), 'Built in a session: api#344, web#240');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() =>
      expect(board.sent('POST /items/AC-1/moves')[0]?.body).toEqual({
        to: 'review',
        reason: 'Built in a session: api#344, web#240',
      }),
    );
  });

  it('offers built elsewhere in Plan and Spec only: Build to Review stays a next step', async () => {
    const review = { to: 'review', requires: [], ready: true, reason: false };
    const board = new FakeBoard().on('GET /items/AC-1', itemJson({ state: 'build', moves: [review] }));
    const { user } = await renderApp(board, '/items/AC-1');
    expect(within(await screen.findByTestId('item.nextStep')).getByTestId('move.review')).toBeInTheDocument();
    await user.click(screen.getByTestId('item.more'));
    expect(screen.queryByTestId('move.builtElsewhere')).toBeNull();
  });

  it('staff ship work done elsewhere from the menu, naming its pull requests, never from Next step', async () => {
    const ship = { to: 'ship', requires: [], ready: true, reason: true };
    const close = { to: 'close', requires: [], ready: true, reason: true };
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'build', moves: [ship, close] }))
      .on('POST /items/AC-1/moves', itemJson({ state: 'ship', moves: [] }));
    const { user } = await renderApp(board, '/items/AC-1');
    await screen.findByTestId('item.state');
    expect(screen.queryByTestId('item.nextStep')).toBeNull();
    await user.click(screen.getByTestId('item.more'));
    await user.click(screen.getByTestId('move.shippedElsewhere'));
    expect(screen.getByText('AC-1 shipped elsewhere')).toBeInTheDocument();
    await user.type(screen.getByTestId('reason.field'), 'Built in a session: api#344, web#240');
    await user.click(screen.getByTestId('reason.submit'));
    await waitFor(() =>
      expect(board.sent('POST /items/AC-1/moves')[0]?.body).toEqual({
        to: 'ship',
        reason: 'Built in a session: api#344, web#240',
      }),
    );
  });

  it('keeps passing the test in Next step and offers shipping elsewhere beside it', async () => {
    const pass = { to: 'ship', requires: [], ready: true, reason: false };
    const board = new FakeBoard().on('GET /items/AC-1', itemJson({ state: 'test', moves: [pass] }));
    const { user } = await renderApp(board, '/items/AC-1');
    expect(within(await screen.findByTestId('item.nextStep')).getByTestId('move.ship')).toHaveTextContent('Pass the test');
    await user.click(screen.getByTestId('item.more'));
    expect(screen.getByTestId('move.shippedElsewhere')).toBeInTheDocument();
  });

  it('edits a property from its row in the details', async () => {
    const board = new FakeBoard().on('GET /items/AC-1', itemJson());
    await renderApp(board, '/items/AC-1');
    const details = await screen.findByTestId('item.meta');
    for (const id of ['item.moveProject', 'item.moveSpace', 'item.priority', 'item.labels']) {
      expect(within(details).getByTestId(id)).toBeInTheDocument();
    }
  });

  it('makes the side column a tab on a narrow screen', async () => {
    const wide = window.matchMedia;
    window.matchMedia = ((query: string) => ({
      matches: false,
      media: query,
      addEventListener: () => {},
      removeEventListener: () => {},
    })) as unknown as typeof window.matchMedia;
    try {
      const board = new FakeBoard().on('GET /items/AC-1', itemJson());
      const { user } = await renderApp(board, '/items/AC-1');
      await user.click(await screen.findByTestId('item.tab.details'));
      expect(screen.getByTestId('item.meta')).toBeVisible();
      expect(screen.queryByRole('complementary')).toBeNull();
    } finally {
      window.matchMedia = wide;
    }
  });
});

describe('the settings', () => {
  it('groups the pages, and says what the open one is for', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/members', []);
    const { user } = await renderApp(board, '/settings/members');
    const nav = await screen.findByRole('navigation', { name: 'Settings' });
    for (const group of ['Organization', 'Automation', 'Assistants', 'Connections']) {
      expect(within(nav).getByText(group)).toBeInTheDocument();
    }
    expect(screen.getByRole('heading', { name: 'Members', level: 2 })).toBeInTheDocument();
    expect(screen.getByText('Who uses this board, and in what role.')).toBeInTheDocument();
    expect(screen.getByTestId('tab.members')).toHaveClass('active');
    await user.click(screen.getByTestId('tab.workflow'));
    expect(await screen.findByRole('heading', { name: 'Workflow', level: 2 })).toBeInTheDocument();
    expect(screen.getByTestId('tab.workflow')).toHaveClass('active');
  });

  it('keeps what a page explains folded until asked', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/stations', []);
    const { user } = await renderApp(board, '/settings/stations');
    const fold = await screen.findByRole('button', { name: 'How lessons work' });
    expect(fold).toHaveAttribute('aria-expanded', 'false');
    await user.click(fold);
    expect(fold).toHaveAttribute('aria-expanded', 'true');
  });
});

describe('filing', () => {
  it('files an item in the chosen project, for a space', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson(), projectJson('gym', 'Gym')])
      .on('GET /orgs/AC/spaces', [spaceJson()])
      .on('POST /orgs/AC/items', itemJson({ key: 'AC-9' }))
      .on('GET /items/AC-9', itemJson({ key: 'AC-9' }));
    const { user } = await renderApp(board, '/items/new');
    await user.click(await screen.findByTestId('newitem.submit'));
    expect(screen.getByText('A title is required.')).toBeInTheDocument();
    expect(screen.getByText('Pick the project.')).toBeInTheDocument();
    await user.type(screen.getByTestId('newitem.title'), 'Totals overflow');
    await user.selectOptions(screen.getByTestId('newitem.project'), 'gym');
    await user.selectOptions(screen.getByTestId('newitem.space'), 'space-1');
    await user.click(screen.getByTestId('newitem.submit'));
    await waitFor(() =>
      expect(board.sent('POST /orgs/AC/items')[0]?.body).toEqual({
        title: 'Totals overflow',
        body: '',
        kind: 'bug',
        project: 'gym',
        space_id: 'space-1',
      }),
    );
  });
});

describe('staff screens', () => {
  it('enrols a runner and shows its token once', async () => {
    let runners = [runnerJson()];
    const board = new FakeBoard()
      .on('GET /orgs/AC/runners', () => runners)
      .on('POST /orgs/AC/runners', () => {
        runners = [...runners, runnerJson('run-2', 'ci')];
        return { runner: runnerJson('run-2', 'ci'), token: 'secret-token' };
      });
    const { user } = await renderApp(board, '/runners');
    expect(await screen.findByTestId('runner.run-1')).toHaveTextContent('Device · build · active');
    await user.click(screen.getByTestId('runners.new'));
    await user.type(screen.getByTestId('runner.name'), 'ci');
    await user.type(screen.getByTestId('runner.labels'), 'build, push');
    await user.click(screen.getByTestId('runner.create'));
    expect(await screen.findByTestId('secret.Token')).toHaveTextContent('secret-token');
    expect(board.sent('POST /orgs/AC/runners')[0].body).toEqual({ name: 'ci', kind: 'device', labels: ['build', 'push'] });
  });

  it('adds a project, refusing a slug the board would', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('POST /orgs/AC/projects', projectJson('gym', 'Gym'));
    const { user } = await renderApp(board, '/settings/projects');
    await user.click(await screen.findByText('Add project'));
    await user.type(screen.getByTestId('form.slug'), 'Gym App');
    await user.type(screen.getByTestId('form.name'), 'Gym');
    await user.click(screen.getByTestId('form.submit'));
    expect(screen.getByText('Lowercase letters, digits and single hyphens, at most 40 characters.')).toBeInTheDocument();
    await user.clear(screen.getByTestId('form.slug'));
    await user.type(screen.getByTestId('form.slug'), 'gym');
    await user.click(screen.getByTestId('form.submit'));
    await waitFor(() => expect(board.sent('POST /orgs/AC/projects')[0]?.body).toEqual({ slug: 'gym', name: 'Gym' }));
    // The only project cannot be removed.
    expect(screen.getByTestId('project.remove.main')).toBeDisabled();
  });

  it('sets how long the triage waits, and returns to the board default', async () => {
    let idle: number | null = null;
    const board = new FakeBoard()
      .on('GET /orgs/AC/spaces', [])
      .on('GET /orgs/AC', () => ({ ...orgDetailJson(), triage_idle_seconds: idle }))
      .on('PATCH /orgs/AC', (req: Recorded) => {
        idle = (req.body as { triage_idle_seconds: number | null }).triage_idle_seconds;
        return orgDetailJson();
      });
    const { user } = await renderApp(board, '/settings/spaces');
    expect(await screen.findByTestId('org.triageIdle')).toHaveTextContent('Triage waits 10 min 0 s (the board default)');
    await user.click(screen.getByTestId('org.triageIdle.edit'));
    await user.type(screen.getByTestId('form.seconds'), '30');
    await user.click(screen.getByTestId('form.submit'));
    expect(screen.getByText('A whole number of seconds from 60 to 86400.')).toBeInTheDocument();
    await user.clear(screen.getByTestId('form.seconds'));
    await user.type(screen.getByTestId('form.seconds'), '900');
    await user.click(screen.getByTestId('form.submit'));
    await waitFor(() => expect(board.sent('PATCH /orgs/AC')[0]?.body).toEqual({ triage_idle_seconds: 900 }));
    await waitFor(() => expect(screen.getByTestId('org.triageIdle')).toHaveTextContent('Triage waits 15 min 0 s'));
    expect(screen.getByTestId('org.triageIdle')).not.toHaveTextContent('board default');
    await user.click(screen.getByTestId('org.triageIdle.edit'));
    await user.clear(screen.getByTestId('form.seconds'));
    await user.click(screen.getByTestId('form.submit'));
    await waitFor(() => expect(board.sent('PATCH /orgs/AC')[1]?.body).toEqual({ triage_idle_seconds: null }));
  });

  it('shows the workflow and resets it to the standard one', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC', orgDetailJson())
      .on('GET /workflows/standard', orgDetailJson()['workflow'])
      .on('PUT /orgs/AC/workflow', orgDetailJson());
    const { user } = await renderApp(board, '/settings/workflow');
    expect(await screen.findByTestId('workflow.spent')).toHaveTextContent('$1.25');
    expect(screen.getByTestId('workflow.cap')).toHaveTextContent('$50.00');
    expect(screen.getByTestId('column.stations.plan')).toHaveTextContent('Triage');
    await user.click(screen.getByTestId('workflow.reset'));
    await user.click(screen.getByText('Use it'));
    await waitFor(() => expect(board.sent('PUT /orgs/AC/workflow')).toHaveLength(1));
  });

  it('shows insights, and says GitHub is not connected for commits', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/projects', [projectJson()]).on('GET /orgs/AC/insights', insightsJson());
    await renderApp(board, '/insights');
    expect(await screen.findByTestId('tile.features')).toHaveTextContent('4');
    expect(screen.getByTestId('tile.commits')).toHaveTextContent('not connected to GitHub');
    expect(screen.getByTestId('commits.notConnected')).toBeInTheDocument();
    expect(screen.getByTestId('pr.board')).toHaveTextContent('3 of 4');
    expect(screen.getByTestId('stats.triage')).toHaveTextContent('75% passed');
  });

  it('shows how reviews do: runs, first-round passes, noise rates and findings by severity', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/projects', [projectJson()]).on('GET /orgs/AC/insights', insightsJson());
    await renderApp(board, '/insights');
    expect(await screen.findByTestId('reviews.runs')).toHaveTextContent('3');
    expect(screen.getByTestId('reviews.firstRound')).toHaveTextContent('1 / 2 · 50%');
    expect(screen.getByTestId('reviews.wrongRate')).toHaveTextContent('20%');
    expect(screen.getByTestId('reviews.fixedShare')).toHaveTextContent('67%');
    expect(screen.getByTestId('reviews.outcome.fixed')).toHaveTextContent('fixed · 2');
    expect(screen.getByTestId('reviews.outcome.unknown')).toHaveTextContent('unknown · 0');
    const cells = (severity: string) =>
      [...screen.getByTestId(`reviews.severity.${severity}`).querySelectorAll('td')].map((td) => td.textContent);
    expect(cells('blocking')).toEqual(['blocking', '1', '0.33', '1', '0', '0', '0', '0', '0']);
    expect(cells('major')).toEqual(['major', '3', '1.00', '1', '1', '1', '0', '0', '0']);
    expect(cells('nit')).toEqual(['nit', '0', '—', '0', '0', '0', '0', '0', '0']);
  });

  it('shows dashes where reviews have nothing to divide', async () => {
    const empty = insightsJson();
    empty['reviews'] = {
      runs: 0,
      first_round: { items: 0, passed: 0 },
      by_severity: [],
      outcomes: { fixed: 0, ignored: 0, wrong: 0, dropped: 0, open: 0, unknown: 0 },
      wrong_rate: null,
      fixed_share: null,
    };
    const board = new FakeBoard().on('GET /orgs/AC/projects', [projectJson()]).on('GET /orgs/AC/insights', empty);
    await renderApp(board, '/insights');
    expect(await screen.findByTestId('reviews.firstRound')).toHaveTextContent('—');
    expect(screen.getByTestId('reviews.wrongRate')).toHaveTextContent('—');
    expect(screen.getByTestId('reviews.fixedShare')).toHaveTextContent('—');
  });

  it('a reporter cannot open a staff page', async () => {
    const board = boardWith([]);
    await renderApp(board, '/runners', 'reporter');
    expect(await screen.findByText('My issues')).toBeInTheDocument();
    expect(board.sent('GET /orgs/AC/runners')).toHaveLength(0);
  });
});

describe('follow-ups', () => {
  const released = (extra: Record<string, unknown> = {}) => ({
    ...itemJson({ state: 'close', moves: [] }),
    outcome: 'done',
    can_follow_up: true,
    follow_ups: [],
    ...extra,
  });

  it('shows "Report a problem with this" only where the board allows it', async () => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', released())
      .on('GET /items/AC-2', { ...itemJson({ key: 'AC-2', state: 'test', moves: [] }), can_follow_up: false });
    await renderApp(board, '/items/AC-1', 'reporter');
    expect(await screen.findByTestId('item.reportProblem')).toHaveTextContent('Report a problem with this');
    cleanup();
    await renderApp(board, '/items/AC-2', 'reporter');
    await screen.findByTestId('item.state');
    expect(screen.queryByTestId('item.reportProblem')).toBeNull();
    expect(screen.queryByTestId('item.followUps')).toBeNull();
  });

  it('files a follow-up from the item, prefilled, and opens it linked', async () => {
    const followUp = {
      ...itemJson({ key: 'AC-9' }),
      title: 'Problem after release: Statement totals overflow',
      follows_up: {
        key: 'AC-1',
        title: 'Statement totals overflow',
        state: 'close',
        outcome: 'done',
        released_version: 'v1.5.0',
      },
    };
    const board = new FakeBoard()
      .on('GET /items/AC-1', released())
      .on('POST /items/AC-1/follow-ups', followUp)
      .on('GET /items/AC-9', followUp);
    const { user } = await renderApp(board, '/items/AC-1', 'reporter');
    await user.click(await screen.findByTestId('item.reportProblem'));
    const title = await screen.findByTestId('followup.title');
    expect(title).toHaveValue('Problem after release: Statement totals overflow');
    expect(screen.getByTestId('followup.attach')).toBeInTheDocument();
    await user.type(screen.getByTestId('followup.body'), 'The closing total is cut off.');
    await user.click(screen.getByTestId('followup.submit'));
    await waitFor(() =>
      expect(board.sent('POST /items/AC-1/follow-ups')[0]?.body).toEqual({
        title: 'Problem after release: Statement totals overflow',
        body: 'The closing total is cut off.',
      }),
    );
    expect(await screen.findByTestId('item.followsUp')).toHaveTextContent(
      'Follow-up of AC-1 Statement totals overflow',
    );
    expect(screen.getByTestId('item.followsUp')).toHaveTextContent('released in v1.5.0');
    expect(screen.queryByTestId('item.reportProblem')).toBeNull();
  });

  it('lists the follow-ups on the item they follow up', async () => {
    const board = new FakeBoard().on(
      'GET /items/AC-1',
      released({
        follow_ups: [
          { key: 'AC-9', title: 'Problem after release: totals', state: 'plan', outcome: null, released_version: null },
        ],
      }),
    );
    await renderApp(board, '/items/AC-1', 'reporter');
    expect(await screen.findByTestId('item.followUp.AC-9')).toHaveTextContent('AC-9 Problem after release: totals · Plan');
  });
});

describe('duplicates', () => {
  const closed = (extra: Record<string, unknown> = {}) => ({
    ...itemJson({ key: 'AC-9', state: 'close', moves: [] }),
    outcome: 'wont_do',
    ...extra,
  });

  it('badges a duplicate and links to an original the caller sees', async () => {
    const board = new FakeBoard()
      .on(
        'GET /items/AC-9',
        closed({
          duplicate_of: { key: 'AC-4', title: 'Statement totals overflow', state: 'build', outcome: null, released_version: null },
        }),
      )
      .on('GET /items/AC-4', itemJson({ key: 'AC-4', state: 'build' }));
    const { user } = await renderApp(board, '/items/AC-9', 'reporter');
    expect(await screen.findByTestId('item.duplicateBadge')).toHaveTextContent('Duplicate');
    const link = screen.getByTestId('item.duplicateOf');
    expect(link).toHaveTextContent('Duplicate of AC-4: Statement totals overflow');
    expect(link).toHaveTextContent('In Build');
    await user.click(link);
    await waitFor(() => expect(board.sent('GET /items/AC-4')).not.toHaveLength(0));
  });

  it('names an original the caller cannot see without its key', async () => {
    const board = new FakeBoard().on(
      'GET /items/AC-9',
      closed({ duplicate_of: { key: null, title: null, state: 'close', outcome: 'done', released_version: 'v1.5.0' } }),
    );
    await renderApp(board, '/items/AC-9', 'reporter');
    const original = await screen.findByTestId('item.duplicateOf');
    expect(original).toHaveTextContent('Duplicate of an item our team tracks');
    expect(original).toHaveTextContent('Released in v1.5.0');
    expect(original.tagName).not.toBe('BUTTON');
    expect(within(original).queryByRole('button')).toBeNull();
    expect(screen.getByTestId('item.duplicateBadge')).toBeInTheDocument();
  });

  it('lists who also reported it', async () => {
    const board = new FakeBoard().on('GET /items/AC-4', {
      ...itemJson({ key: 'AC-4', state: 'build' }),
      duplicates: [
        { key: 'AC-9', title: 'Totals cut off', reporter: 'Ana', space: 'Acme', at: '2026-10-28T10:00:00Z' },
        { key: 'AC-12', title: 'Closing total missing', reporter: null, space: null, at: '2026-10-28T11:00:00Z' },
      ],
    });
    await renderApp(board, '/items/AC-4');
    expect(await screen.findByTestId('item.alsoReported')).toHaveTextContent('Also reported by 2');
    expect(screen.getByTestId('item.alsoReported.AC-9')).toHaveTextContent('AC-9 Totals cut off · Ana · Acme');
    expect(screen.getByTestId('item.alsoReported.AC-12')).toHaveTextContent('AC-12 Closing total missing · Unknown reporter · Internal');
    expect(screen.queryByTestId('item.duplicateBadge')).toBeNull();
  });

  it('lets staff mark an open item a duplicate, and only an open one', async () => {
    const item = itemJson({ key: 'AC-9' });
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /items/AC-9', item)
      .on(
        'PUT /items/AC-9/duplicate-of',
        closed({ duplicate_of: { key: 'AC-4', title: 'Statement totals overflow', state: 'build', outcome: null, released_version: null } }),
      );
    const { user } = await renderApp(board, '/items/AC-9');
    await user.click(await screen.findByTestId('item.more'));
    await user.click(screen.getByTestId('item.markDuplicate'));
    await user.type(await screen.findByTestId('form.of'), 'ac-4');
    await user.click(screen.getByTestId('form.submit'));
    await waitFor(() => expect(board.sent('PUT /items/AC-9/duplicate-of')[0]?.body).toEqual({ of: 'AC-4' }));
    expect(await screen.findByTestId('item.duplicateOf')).toHaveTextContent('Duplicate of AC-4: Statement totals overflow');
    await user.click(screen.getByTestId('item.more'));
    expect(screen.getByTestId('item.editContract')).toBeInTheDocument();
    expect(screen.queryByTestId('item.markDuplicate')).toBeNull();
  });

  it('does not offer a reporter to mark a duplicate', async () => {
    const board = new FakeBoard().on('GET /items/AC-9', itemJson({ key: 'AC-9' }));
    const { user } = await renderApp(board, '/items/AC-9', 'reporter');
    await user.click(await screen.findByTestId('item.more'));
    expect(screen.getByTestId('move.close')).toBeInTheDocument();
    expect(screen.queryByTestId('item.markDuplicate')).toBeNull();
    expect(screen.queryByTestId('item.editContract')).toBeNull();
  });
});
