import { waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';
import { ApiError, ThrumApi } from '../api/client';
import { kOrg, kTheme, orgOf, parseServer, Session } from './session';
import { FakeBoard, Reply, type Recorded } from '../test/fake-board';
import { meJson, orgJson, runnerJson, userJson } from '../test/fixtures';

/** A session on [board], served from this page's origin unless [server] names another. */
function sessionOf(board: FakeBoard, server?: string) {
  return new Session(localStorage, (baseUrl, token) => new ThrumApi({ baseUrl, token, fetch: board.fetch }), server);
}

const unauthenticated = new Reply(401, { error: 'unauthenticated', message: 'sign in first' });
const here = () => window.location.origin;

describe('Session', () => {
  beforeEach(() => localStorage.clear());

  it("remembers the epics lane's fold on this device, and reads none from storage that throws", () => {
    const session = new Session(localStorage);
    expect(session.epicsFolded).toBeNull();
    session.setEpicsFolded(true);
    expect(localStorage.getItem('thrum.epics-folded')).toBe('true');
    expect(new Session(localStorage).epicsFolded).toBe(true);
    const broken = {
      getItem: () => {
        throw new Error('blocked');
      },
      setItem: () => {
        throw new Error('blocked');
      },
    } as unknown as Storage;
    const blocked = new Session(broken);
    expect(blocked.epicsFolded).toBeNull();
    expect(() => blocked.setEpicsFolded(false)).not.toThrow();
  });

  it('against another origin, keeps the token in memory only and picks the only org', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { token: 't-1', user: userJson() })
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson()]);
    const session = sessionOf(board, 'board.test/');
    expect(await session.signIn('kim@example.com', 'pw')).toBeNull();
    expect(session.isSignedIn).toBe(true);
    expect(session.org?.key).toBe('AC');
    expect(session.isStaff).toBe(true);
    expect(board.sent('GET /orgs')[0].headers['Authorization']).toBe('Bearer t-1');
    expect(board.sent('POST /auth/login')[0].body).toEqual({ email: 'kim@example.com', password: 'pw' });
    expect(session.serverUrl).toBe('https://board.test');
    expect(localStorage.getItem('thrum.server')).toBeNull();
    expect(JSON.stringify({ ...localStorage })).not.toContain('t-1');
  });

  it("on the board's origin, asks for the cookie and holds no token, whatever the board sends", async () => {
    const board = new FakeBoard()
      // It stays out of the body; a stray one must still go nowhere.
      .on('POST /auth/login', { token: 'stray', user: userJson() })
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson()]);
    const session = sessionOf(board);
    await session.signIn('kim@example.com', 'pw');
    expect(session.isSignedIn).toBe(true);
    expect(board.sent('POST /auth/login')[0].body).toEqual({ email: 'kim@example.com', password: 'pw', cookie: true });
    expect(session.api.token).toBeNull();
    expect(session.api.usesCookie).toBe(true);
    expect(board.sent('GET /orgs')[0].headers['Authorization']).toBeUndefined();
    expect(JSON.stringify({ ...localStorage })).not.toContain('stray');
  });

  it('keeps the choices that are not secrets, and ignores a server an older build saved', () => {
    localStorage.setItem('thrum.server', 'http://elsewhere.test');
    localStorage.setItem(kOrg, 'DM');
    localStorage.setItem(kTheme, 'dark');
    const session = new Session(localStorage);
    expect(session.serverUrl).not.toBe('http://elsewhere.test');
    expect(localStorage.getItem(kOrg)).toBe('DM');
    expect(session.themeMode).toBe('dark');
  });


  it('restores a session from its cookie, with the last org and the spaces of /me', async () => {
    localStorage.setItem(kOrg, 'AD');
    const board = new FakeBoard()
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson(), orgJson('AD', 'Agency', 'reporter')]);
    const session = sessionOf(board);
    await session.restore();
    expect(session.isSignedIn).toBe(true);
    expect(session.checked).toBe(true);
    expect(session.org?.key).toBe('AD');
    expect(session.isStaff).toBe(false);
    expect(session.space?.name).toBe('Acme Travel');
    expect(board.sent('GET /me')[0].headers['Authorization']).toBeUndefined();
    expect(board.sent('GET /me')[0].credentials).toBe('same-origin');
  });

  it('a 401 at start-up is someone signed out: it says nothing', async () => {
    const board = new FakeBoard().on('GET /me', unauthenticated);
    const session = sessionOf(board);
    await session.restore();
    expect(session.isSignedIn).toBe(false);
    expect(session.checked).toBe(true);
    expect(session.notice).toBeNull();
  });

  it('any other failure at start-up says why', async () => {
    const board = new FakeBoard().on('GET /me', new Reply(503, { error: 'unavailable', message: 'Down for a moment.' }));
    const session = sessionOf(board);
    await session.restore();
    expect(session.isSignedIn).toBe(false);
    expect(session.notice).toBe('Down for a moment.');
  });

  it('against another origin nothing survives a reload, so start-up asks nobody', async () => {
    const board = new FakeBoard();
    const session = sessionOf(board, 'http://board.test');
    await session.restore();
    expect(session.isSignedIn).toBe(false);
    expect(session.checked).toBe(true);
    expect(board.requests).toEqual([]);
  });

  it('ignores a server an older build saved, and never saves one', async () => {
    localStorage.setItem('thrum.server', 'http://elsewhere.test');
    const board = new FakeBoard()
      .on('POST /auth/login', { user: userJson() })
      .on('GET /me', unauthenticated);
    const session = sessionOf(board);
    expect(session.serverUrl).toBe(here());
    await session.restore();
    // The cookie of this page's origin was asked for: the saved board was not.
    expect(board.sent('GET /me')[0].credentials).toBe('same-origin');
    await session.signIn('kim@example.com', 'pw').catch(() => {});
    expect(board.sent('POST /auth/login')[0].body).toEqual({ email: 'kim@example.com', password: 'pw', cookie: true });
    expect(localStorage.getItem('thrum.server')).toBe('http://elsewhere.test');
  });

  it('hands a second factor back to the caller and signs in with neither ticket nor code kept', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { mfa_required: true, ticket: 'tick', methods: ['totp', 'recovery_code'] })
      .on('POST /auth/mfa', { user: userJson() })
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson()]);
    const session = sessionOf(board);
    const pending = await session.signIn('kim@example.com', 'pw');
    expect(pending).toEqual({ server: here(), ticket: 'tick', methods: ['totp', 'recovery_code'] });
    expect(session.isSignedIn).toBe(false);
    await session.finishSignIn(pending!, { code: '123456' });
    expect(session.isSignedIn).toBe(true);
    expect(board.sent('POST /auth/mfa')[0].body).toEqual({ ticket: 'tick', code: '123456' });
    expect(board.sent('POST /auth/mfa')[0].headers['X-Thrum-CSRF']).toBe('1');
    expect(JSON.stringify({ ...localStorage })).not.toContain('tick');
  });

  it('a wrong code keeps the sign-in open, and signs nobody out', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { mfa_required: true, ticket: 'tick', methods: ['totp'] })
      .on('POST /auth/mfa', new Reply(401, { error: 'unauthenticated', message: 'that code is not right' }));
    const session = sessionOf(board);
    const pending = await session.signIn('a', 'b');
    await expect(session.finishSignIn(pending!, { code: '000000' })).rejects.toThrow('that code is not right');
    expect(session.notice).toBeNull();
  });

  it('learns from /me or a 403 that the board holds this person at enrolment', async () => {
    const held = new FakeBoard()
      .on('POST /auth/login', { user: userJson() })
      .on('GET /me', meJson(true))
      .on('GET /orgs', [orgJson()]);
    const first = sessionOf(held);
    await first.signIn('a', 'b');
    expect(first.mustEnrol).toBe(true);

    const board = new FakeBoard()
      .on('POST /auth/login', { user: userJson() })
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson()])
      .on('GET /orgs/AC/runners', new Reply(403, { error: 'enrol_required', message: 'set up a second factor' }));
    const session = sessionOf(board);
    await session.signIn('a', 'b');
    expect(session.mustEnrol).toBe(false);
    const error = await session.request((api) => api.listRunners('AC')).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect(session.mustEnrol).toBe(true);
    expect(session.isSignedIn).toBe(true);
    await session.refreshEnrolment();
    expect(session.mustEnrol).toBe(false);
  });

  describe('a session that gets a new token', () => {
    /** A board where only the latest token works, as after a rotation. */
    const rotating = () => {
      let live = 't-1';
      const auth = (r: Recorded, answer: unknown) =>
        r.headers['Authorization'] === `Bearer ${live}` ? answer : unauthenticated;
      const rotate = (r: Recorded, answer: Record<string, unknown>) => {
        const checked = auth(r, answer);
        if (checked !== answer) return checked;
        live = `t-${Number(live.slice(2)) + 1}`;
        return { ...answer, token: live };
      };
      const board = new FakeBoard()
        .on('POST /auth/login', { token: 't-1', user: userJson() })
        .on('GET /me', meJson())
        .on('GET /orgs', [orgJson()])
        .on('GET /me/sessions', (r: Recorded) => auth(r, []))
        .on('POST /me/password', (r: Recorded) => rotate(r, {}))
        .on('POST /me/mfa/totp/confirm', (r: Recorded) => rotate(r, { recovery_codes: null }))
        .on('POST /me/mfa/recovery-codes', (r: Recorded) => rotate(r, { recovery_codes: ['AAAA-BBBB'] }))
        .on('POST /me/mfa/passkeys', (r: Recorded) => rotate(r, { id: 'pk-1', name: 'Laptop', recovery_codes: null }));
      return board;
    };

    const changes: [string, (api: ThrumApi) => Promise<unknown>][] = [
      ['changing the password', (api) => api.changePassword('old', 'new')],
      ['confirming TOTP', (api) => api.confirmTotp('123456')],
      ['renewing recovery codes', (api) => api.renewRecoveryCodes({ password: 'pw' })],
      ['adding a passkey', (api) => api.addPasskey('Laptop', { id: 'x' })],
    ];

    it.each(changes)('in memory, %s moves to the new token, so the next request still works', async (_, change) => {
      const board = rotating();
      const session = sessionOf(board, 'http://board.test');
      await session.signIn('a', 'b');
      await session.request(change);
      expect(session.api.token).toBe('t-2');
      await expect(session.request((api) => api.listSessions())).resolves.toEqual([]);
      expect(session.isSignedIn).toBe(true);
      expect(JSON.stringify({ ...localStorage })).not.toContain('t-2');
    });

    it('follows one rotation after another', async () => {
      const session = sessionOf(rotating(), 'http://board.test');
      await session.signIn('a', 'b');
      await session.request((api) => api.changePassword('old', 'new'));
      await session.request((api) => api.renewRecoveryCodes({ password: 'pw' }));
      expect(session.api.token).toBe('t-3');
      await expect(session.request((api) => api.listSessions())).resolves.toEqual([]);
    });

    it('a late 401 for the old token signs nobody out', async () => {
      let answerLate: (r: Reply) => void = () => {};
      const late = new Promise<Reply>((resolve) => (answerLate = resolve));
      const board = rotating().on('GET /orgs/AC/runners', () => late);
      const session = sessionOf(board, 'http://board.test');
      await session.signIn('a', 'b');
      const stale = session.request((api) => api.listRunners('AC'));
      await waitFor(() => expect(board.sent('GET /orgs/AC/runners')).toHaveLength(1));
      await session.request((api) => api.changePassword('old', 'new'));
      answerLate(unauthenticated);
      await expect(stale).rejects.toThrow('sign in first');
      expect(session.isSignedIn).toBe(true);
      expect(session.notice).toBeNull();
    });

    it('in a cookie nothing moves: the browser holds the new one', async () => {
      const board = new FakeBoard()
        .on('POST /auth/login', { user: userJson() })
        .on('GET /me', meJson())
        .on('GET /orgs', [orgJson()])
        .on('POST /me/password', { token: 'stray' });
      const session = sessionOf(board);
      await session.signIn('a', 'b');
      const before = session.api;
      await session.request((api) => api.changePassword('old', 'new'));
      expect(session.api).toBe(before);
      expect(session.api.token).toBeNull();
    });

    it("never takes another token in an answer for the session's own: a runner's is not", async () => {
      const board = rotating().on('POST /orgs/AC/runners', { runner: runnerJson(), token: 'runner-token' });
      const session = sessionOf(board, 'http://board.test');
      await session.signIn('a', 'b');
      await session.request((api) => api.createRunner('AC', 'r', 'device', []));
      expect(session.api.token).toBe('t-1');
    });
  });

  it('says why when the browser drops the cookie the board just set', async () => {
    const board = new FakeBoard().on('POST /auth/login', { user: userJson() }).on('GET /me', unauthenticated);
    const session = sessionOf(board);
    await expect(session.signIn('a', 'b')).rejects.toThrow('did not keep its session cookie');
    expect(session.isSignedIn).toBe(false);
  });

  it('says when a sign-out may have left the cookie alive', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { user: userJson() })
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson()])
      .on('POST /auth/logout', new Reply(503, { error: 'unavailable', message: 'down' }));
    const session = sessionOf(board);
    await session.signIn('a', 'b');
    await session.signOut();
    expect(session.isSignedIn).toBe(false);
    expect(session.notice).toBe('The board could not be reached, so this session may still be open.');
  });

  it('a 401 on any call signs out and clears the cached reads', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { token: 't-1', user: userJson() })
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson()])
      .on('GET /orgs/AC/runners', new Reply(401, { error: 'unauthenticated', message: 'gone' }));
    const session = sessionOf(board, 'http://board.test');
    let cleared = false;
    session.onSignedOut = () => (cleared = true);
    await session.signIn('a', 'b');
    await expect(session.request((api) => api.listRunners('AC'))).rejects.toThrow('gone');
    expect(session.isSignedIn).toBe(false);
    expect(cleared).toBe(true);
    expect(session.notice).toBe('Your session ended. Sign in again.');
  });

  it('trades a handoff code and chooses the org of the item it names', async () => {
    const board = new FakeBoard()
      .on('POST /auth/exchange', { user: userJson() })
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson(), orgJson('AD', 'Agency', 'reporter')]);
    const session = sessionOf(board);
    expect(await session.exchange('code-1', 'AD-12')).toBe(true);
    expect(session.org?.key).toBe('AD');
    expect(board.sent('POST /auth/exchange')[0].body).toEqual({ code: 'code-1', cookie: true });
    expect(board.sent('POST /auth/exchange')[0].headers['X-Thrum-CSRF']).toBe('1');
  });

  it('counts a handoff as known, so signing out after one reaches the sign-in screen', async () => {
    const board = new FakeBoard()
      .on('POST /auth/exchange', { user: userJson() })
      .on('POST /auth/logout', new Reply(204))
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson()]);
    const session = sessionOf(board);
    await session.exchange('code-1');
    await session.signOut();
    expect(session.isSignedIn).toBe(false);
    expect(session.checked).toBe(true);
    expect(session.notice).toBeNull();
  });

  it('remembers staff choices of space and project per org', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { token: 't-1', user: userJson() })
      .on('GET /me', meJson())
      .on('GET /orgs', [orgJson()]);
    const session = sessionOf(board, 'http://board.test');
    await session.signIn('a', 'b');
    session.selectSpace({ id: 'space-1', name: 'Acme Travel', externalId: null });
    session.selectProjectFilter('main');
    expect(session.space?.name).toBe('Acme Travel');
    expect(session.projectFilter).toBe('main');
    session.selectSpace(null);
    expect(session.space).toBeNull();
  });
});

describe('helpers', () => {
  it('reads an org key from an item or part key', () => {
    expect(orgOf('AC-12')).toBe('AC');
    expect(orgOf('AC-12.1')).toBe('AC');
  });

  it('adds https to a bare host, and drops trailing slashes', () => {
    expect(parseServer(' thrum.example/ ')).toBe('https://thrum.example');
    expect(parseServer('thrum.example:8443/board')).toBe('https://thrum.example:8443/board');
    expect(parseServer('10.0.0.5:8080')).toBe('https://10.0.0.5:8080');
  });

  it('keeps plain http for this computer alone', () => {
    expect(parseServer(' localhost:8080/ ')).toBe('http://localhost:8080');
    expect(parseServer('localhost')).toBe('http://localhost');
    expect(parseServer('LocalHost:8080')).toBe('http://LocalHost:8080');
    expect(parseServer('127.0.0.1:8080')).toBe('http://127.0.0.1:8080');
    expect(parseServer('[::1]:8080')).toBe('http://[::1]:8080');
    expect(parseServer('[::1]')).toBe('http://[::1]');
  });

  it('is not fooled by a name that only starts like this computer', () => {
    expect(parseServer('localhost.evil.example')).toBe('https://localhost.evil.example');
    expect(parseServer('localhost@evil.example')).toBe('https://localhost@evil.example');
    expect(parseServer('127.0.0.1.evil.example')).toBe('https://127.0.0.1.evil.example');
  });

  it('keeps a scheme it is given', () => {
    expect(parseServer('https://thrum.example')).toBe('https://thrum.example');
    expect(parseServer('http://thrum.example/')).toBe('http://thrum.example');
    expect(parseServer('HTTPS://localhost:8080')).toBe('HTTPS://localhost:8080');
  });
});
