import { describe, expect, it } from 'vitest';
import { ApiError, ThrumApi } from './client';
import { FakeBoard, Reply } from '../test/fake-board';
import { accountSessionJson, authEventJson, deviceRequestJson, deviceSessionJson, itemJson, mfaStatusJson, orgDecisionJson, orgJson, passkeyJson, userJson } from '../test/fixtures';

const apiOf = (board: FakeBoard, token: string | null = 'tok') =>
  new ThrumApi({ baseUrl: 'http://board.test/', token, fetch: board.fetch });

/** A client on the board's own origin: the browser holds the session in a cookie. */
const cookieApi = (board: FakeBoard) => new ThrumApi({ baseUrl: window.location.origin, fetch: board.fetch });

describe('ThrumApi', () => {
  it('signs in without a token and sends it afterwards', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { token: 't-1', user: userJson() })
      .on('GET /orgs', [orgJson()]);
    const result = await apiOf(board, null).login('kim@example.com', 'secret');
    expect(result).toMatchObject({ token: 't-1' });
    expect(board.requests[0].headers['Authorization']).toBeUndefined();
    expect(board.requests[0].body).toEqual({ email: 'kim@example.com', password: 'secret' });
    await apiOf(board, 't-1').listOrgs();
    expect(board.requests[1].headers['Authorization']).toBe('Bearer t-1');
  });

  it('builds paths under /api/v1 with encoded segments and only the query it has', async () => {
    const board = new FakeBoard().on('GET /orgs/AC/items', []);
    await apiOf(board).listItems('AC', { state: 'build', spaceId: null, project: 'main' });
    const r = board.requests[0];
    expect(r.path).toBe('/orgs/AC/items');
    expect(Object.fromEntries(r.query)).toEqual({ state: 'build', project: 'main' });
    expect(apiOf(board).url('/items/AC 1')).toBe('http://board.test/api/v1/items/AC 1');
  });

  it("sets the caller's board choice per epic and reads the stored values", async () => {
    const board = new FakeBoard().on('PUT /me/epic-board', { in_columns: { 'AC-25': false, 'AC-60': true } });
    const stored = await apiOf(board).setEpicBoard({ 'AC-25': false, 'AC-60': true });
    expect(board.sent('PUT /me/epic-board').map((r) => r.body)).toEqual([{ in_columns: { 'AC-25': false, 'AC-60': true } }]);
    expect(stored).toEqual({ 'AC-25': false, 'AC-60': true });
  });

  it('sends a move with its reason only when there is one', async () => {
    const board = new FakeBoard().on('POST /items/AC-1/moves', itemJson());
    await apiOf(board).move('AC-1', 'spec');
    await apiOf(board).move('AC-1', 'close', 'duplicate');
    expect(board.sent('POST /items/AC-1/moves').map((r) => r.body)).toEqual([
      { to: 'spec' },
      { to: 'close', reason: 'duplicate' },
    ]);
  });

  it('rules an item a duplicate with the original key', async () => {
    const board = new FakeBoard().on('PUT /items/AC-9/duplicate-of', itemJson({ key: 'AC-9' }));
    const item = await apiOf(board).markDuplicate('AC-9', 'AC-4');
    expect(item.key).toBe('AC-9');
    expect(board.sent('PUT /items/AC-9/duplicate-of').map((r) => r.body)).toEqual([{ of: 'AC-4' }]);
  });

  it('sets, clears or leaves each half of a station thinking', async () => {
    const board = new FakeBoard().on('PUT /items/AC-1/thinking', itemJson());
    await apiOf(board).setThinking('AC-1', 'plan', { to: 'opus' });
    await apiOf(board).setThinking('AC-1', 'plan', { to: null }, { to: null });
    expect(board.sent('PUT /items/AC-1/thinking').map((r) => r.body)).toEqual([
      { station: 'plan', model: 'opus' },
      { station: 'plan', model: null, effort: null },
    ]);
  });

  it('reads the board error with every detail', async () => {
    const board = new FakeBoard().on(
      'PUT /orgs/AC/workflow',
      new Reply(422, { error: 'invalid', message: 'refused', details: ['one', 'two'] }),
    );
    const error = await apiOf(board)
      .putWorkflow('AC', {})
      .catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect(error).toMatchObject({ status: 422, error: 'invalid', message: 'refused', details: ['one', 'two'] });
  });

  it('says a 401 is unauthenticated, and a lost network status 0', async () => {
    const board = new FakeBoard().on('GET /me', new Reply(401, { error: 'unauthenticated', message: 'no' }));
    const e = (await apiOf(board).me().catch((x: unknown) => x)) as ApiError;
    expect(e.isUnauthenticated).toBe(true);
    const down = new ThrumApi({
      baseUrl: 'http://board.test',
      fetch: () => Promise.reject(new TypeError('Failed to fetch')),
    });
    const n = (await down.me().catch((x: unknown) => x)) as ApiError;
    expect(n.isNetwork).toBe(true);
    expect(n.message).toBe('Cannot reach http://board.test: Failed to fetch');
  });

  it('refuses a list it cannot read', async () => {
    const board = new FakeBoard().on('GET /orgs', [{ key: 'AC' }]);
    const e = (await apiOf(board).listOrgs().catch((x: unknown) => x)) as ApiError;
    expect(e.error).toBe('bad_response');
  });

  it('uploads raw bytes with the name and media type in the query', async () => {
    const board = new FakeBoard().on('POST /orgs/AC/files', {
      name: 'a.png',
      media_type: 'image/png',
      sha256: 'ab',
      bytes: 3,
    });
    const ref = await apiOf(board).upload('AC', 'a.png', 'image/png', new Blob(['abc']));
    expect(ref).toEqual({ name: 'a.png', mediaType: 'image/png', sha256: 'ab', bytes: 3 });
    const r = board.requests[0];
    expect(Object.fromEntries(r.query)).toEqual({ name: 'a.png', media_type: 'image/png' });
    expect(r.headers['Content-Type']).toBe('application/octet-stream');
  });

  it('lists decisions of a status and answers one with only what was given', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/AC/decisions', [orgDecisionJson()])
      .on('POST /items/AC-1/decisions/d-1/answer', itemJson());
    const list = await apiOf(board).listDecisions('AC');
    expect(list[0].item.key).toBe('AC-1');
    await apiOf(board).listDecisions('AC', 'answered');
    expect(board.sent('GET /orgs/AC/decisions').map((r) => r.query.get('status'))).toEqual(['open', 'answered']);
    await apiOf(board).answerDecision('AC-1', 'd-1', { choice: 0, note: '  ', lesson: false });
    await apiOf(board).answerDecision('AC-1', 'd-1', { other: 'ADR-0041', note: ' Free ', lesson: true });
    expect(board.sent('POST /items/AC-1/decisions/d-1/answer').map((r) => r.body)).toEqual([
      { choice: 0 },
      { other: 'ADR-0041', note: 'Free', lesson: true },
    ]);
  });
});

describe('ThrumApi on the board\'s own origin', () => {
  it('asks for a cookie when signing in or trading a code, and carries no token', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { user: userJson() })
      .on('POST /auth/exchange', { user: userJson() });
    const api = cookieApi(board);
    expect(api.usesCookie).toBe(true);
    expect(await api.login('a@b.c', 'pw')).toMatchObject({ token: null });
    await api.exchange('code');
    expect(board.sent('POST /auth/login')[0].body).toEqual({ email: 'a@b.c', password: 'pw', cookie: true });
    expect(board.sent('POST /auth/exchange')[0].body).toEqual({ code: 'code', cookie: true });
    for (const r of board.requests) expect(r.headers['Authorization']).toBeUndefined();
  });

  it('sends the cookie on every request and the CSRF header on every one but GET', async () => {
    const board = new FakeBoard()
      .on('GET /orgs', [orgJson()])
      .on('POST /items/AC-1/moves', itemJson())
      .on('PUT /me/epic-board', { in_columns: {} })
      .on('DELETE /me/sessions/s-1', null)
      .on('POST /auth/logout', null);
    const api = cookieApi(board);
    await api.listOrgs();
    await api.move('AC-1', 'spec');
    await api.setEpicBoard({ 'AC-2': true });
    await api.endSession('s-1');
    await api.logout();
    expect(board.requests.map((r) => [r.method, r.headers['X-Thrum-CSRF'], r.credentials])).toEqual([
      ['GET', undefined, 'same-origin'],
      ['POST', '1', 'same-origin'],
      ['PUT', '1', 'same-origin'],
      ['DELETE', '1', 'same-origin'],
      ['POST', '1', 'same-origin'],
    ]);
  });

  it('reads pictures and files with the cookie, and uploads with the CSRF header', async () => {
    const board = new FakeBoard()
      .on('POST /orgs/AC/files', { name: 'a.png', media_type: 'image/png', sha256: 'ab', bytes: 3 })
      .on('GET /artifacts/a-1/files/a.png', { any: 'bytes' })
      .on('GET /items/AC-1/messages/7/files/0', { any: 'bytes' });
    const api = cookieApi(board);
    await api.upload('AC', 'a.png', 'image/png', new Blob(['abc']));
    await api.downloadArtifactFile('a-1', 'a.png');
    await api.downloadMessageFile('AC-1', 7, 0);
    const [upload, artifact, message] = board.requests;
    expect(upload.headers['X-Thrum-CSRF']).toBe('1');
    for (const r of [upload, artifact, message]) {
      expect(r.credentials).toBe('same-origin');
      expect(r.headers['Authorization']).toBeUndefined();
    }
    expect(artifact.headers['X-Thrum-CSRF']).toBeUndefined();
    expect(message.headers['X-Thrum-CSRF']).toBeUndefined();
  });

  it('against another origin sends the bearer token and never the CSRF header, which CORS refuses', async () => {
    const board = new FakeBoard().on('POST /items/AC-1/moves', itemJson());
    const api = apiOf(board);
    expect(api.usesCookie).toBe(false);
    await api.move('AC-1', 'spec');
    const r = board.requests[0];
    expect(r.headers['Authorization']).toBe('Bearer tok');
    expect(r.headers['X-Thrum-CSRF']).toBeUndefined();
    expect(apiOf(board, null).usesCookie).toBe(false);
  });
});

describe('ThrumApi sign-in and account security', () => {
  it('reads a second step, and answers it with a code or a passkey', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', { mfa_required: true, ticket: 'tick', methods: ['passkey', 'totp'] })
      .on('POST /auth/mfa/passkey', { options: { publicKey: { challenge: 'AQ' } } })
      .on('POST /auth/mfa', { token: 't-2', user: userJson() });
    const api = apiOf(board, null);
    expect(await api.login('a@b.c', 'pw')).toEqual({ mfaRequired: true, ticket: 'tick', methods: ['passkey', 'totp'] });
    expect(await api.passkeyChallenge('tick')).toEqual({ publicKey: { challenge: 'AQ' } });
    await api.answerMfa('tick', { code: '123456' });
    await api.answerMfa('tick', { passkey: { id: 'x' } });
    expect(board.sent('POST /auth/mfa/passkey')[0].body).toEqual({ ticket: 'tick' });
    expect(board.sent('POST /auth/mfa').map((r) => r.body)).toEqual([
      { ticket: 'tick', code: '123456' },
      { ticket: 'tick', passkey: { id: 'x' } },
    ]);
  });

  it('reads how long a 429 waits, and tells apart the refusals of a security change', async () => {
    const board = new FakeBoard()
      .on('POST /auth/login', new Reply(429, { error: 'too_many_attempts', message: 'wait' }, { 'Retry-After': '120' }))
      .on('POST /me/password', new Reply(403, { error: 'factor_required', message: 'a code' }))
      .on('GET /orgs/AC', new Reply(403, { error: 'enrol_required', message: 'enrol' }))
      .on('GET /orgs/AD', new Reply(429, { error: 'too_many_attempts', message: 'stopped' }));
    const api = apiOf(board);
    const waited = (await api.login('a', 'b').catch((e: unknown) => e)) as ApiError;
    expect(waited.retryAfter).toBe(120);
    const factor = (await api.changePassword('a', 'b').catch((e: unknown) => e)) as ApiError;
    expect(factor.isFactorRequired).toBe(true);
    expect(factor.isEnrolRequired).toBe(false);
    const enrol = (await api.getOrg('AC').catch((e: unknown) => e)) as ApiError;
    expect(enrol.isEnrolRequired).toBe(true);
    const stopped = (await api.getOrg('AD').catch((e: unknown) => e)) as ApiError;
    expect(stopped.retryAfter).toBeNull();
  });

  it('sends a code only when there is one', async () => {
    const board = new FakeBoard()
      .on('POST /me/password', {})
      .on('POST /me/mfa/totp/remove', null)
      .on('POST /me/mfa/passkeys/pk 1/remove', null);
    const api = apiOf(board);
    await api.changePassword('old', 'new');
    await api.changePassword('old', 'new', '123456');
    await api.removeTotp({ password: 'pw' });
    await api.removePasskey('pk 1', { password: 'pw', code: '123456' });
    expect(board.sent('POST /me/password').map((r) => r.body)).toEqual([
      { current_password: 'old', new_password: 'new' },
      { current_password: 'old', new_password: 'new', code: '123456' },
    ]);
    expect(board.sent('POST /me/mfa/totp/remove')[0].body).toEqual({ password: 'pw' });
    expect(board.sent('POST /me/mfa/passkeys/pk 1/remove')[0].body).toEqual({ password: 'pw', code: '123456' });
  });

  it('enrols TOTP and a passkey, and renews recovery codes', async () => {
    const board = new FakeBoard()
      .on('POST /me/mfa/totp', { secret: 'ABC', uri: 'otpauth://totp/x', qr: ['101', '010'] })
      .on('POST /me/mfa/totp/confirm', { recovery_codes: ['AAAA-BBBB'] })
      .on('POST /me/mfa/recovery-codes', { recovery_codes: ['CCCC-DDDD'] })
      .on('POST /me/mfa/passkeys/options', { options: { publicKey: {} } })
      .on('POST /me/mfa/passkeys', { id: 'pk-1', name: 'Laptop', recovery_codes: null });
    const api = apiOf(board);
    expect(await api.beginTotp({ password: 'pw' })).toEqual({ secret: 'ABC', uri: 'otpauth://totp/x', qr: ['101', '010'] });
    expect(await api.confirmTotp('123456')).toEqual({ recoveryCodes: ['AAAA-BBBB'] });
    expect(await api.renewRecoveryCodes({ password: 'pw' })).toEqual(['CCCC-DDDD']);
    expect(await api.passkeyOptions({ password: 'pw' })).toEqual({ publicKey: {} });
    expect(await api.addPasskey('Laptop', { id: 'x' })).toEqual({ id: 'pk-1', name: 'Laptop', recoveryCodes: null });
    expect(board.sent('POST /me/mfa/passkeys')[0].body).toEqual({ name: 'Laptop', credential: { id: 'x' } });
  });

  it('reads the status, the sessions and the events of an account', async () => {
    const board = new FakeBoard()
      .on('GET /me/mfa', mfaStatusJson({ totp: true, passkeys: [passkeyJson()], recovery_codes: 7 }))
      .on('GET /me/sessions', [accountSessionJson()])
      .on('GET /me/auth-events', [authEventJson()])
      .on('DELETE /me/sessions', null);
    const api = apiOf(board);
    const status = await api.mfaStatus();
    expect(status).toMatchObject({ totp: true, recoveryCodes: 7, totpAvailable: true, passkeysAvailable: true });
    expect(status.passkeys[0]).toMatchObject({ id: 'pk-1', name: 'Laptop', lastUsedAt: null });
    const [session] = await api.listSessions();
    expect(session).toMatchObject({ id: 's-1', ip: '203.0.113.7', userAgent: 'Firefox on Linux', current: true });
    expect((await api.listAuthEvents())[0].kind).toBe('signed_in');
    await api.endOtherSessions();
    expect(board.sent('DELETE /me/sessions')).toHaveLength(1);
  });

  it('reads, approves and denies a terminal asking to sign in', async () => {
    const board = new FakeBoard()
      .on('GET /me/sessions', [deviceSessionJson()])
      .on('GET /auth/device/BCDF-GHJK', deviceRequestJson())
      .on('POST /auth/device/BCDF-GHJK/approve', null)
      .on('POST /auth/device/BCDF-GHJK/deny', null);
    const api = apiOf(board);
    expect((await api.listSessions())[0]).toMatchObject({ kind: 'device', name: 'thrumctl on laptop' });
    const request = await api.deviceRequest('BCDF-GHJK');
    expect(request).toMatchObject({ userCode: 'BCDF-GHJK', name: 'thrumctl on laptop', ip: '203.0.113.7' });
    expect(request.expiresAt).toEqual(new Date('2026-11-04T08:10:00Z'));
    await api.approveDevice('BCDF-GHJK', { password: 'pw', code: '123456' });
    await api.denyDevice('BCDF-GHJK');
    expect(board.sent('POST /auth/device/BCDF-GHJK/approve')[0].body).toEqual({ password: 'pw', code: '123456' });
    expect(board.sent('POST /auth/device/BCDF-GHJK/deny')).toHaveLength(1);
  });
});

describe('a session with nobody at it', () => {
  const quiet = (board: FakeBoard, idle: boolean, baseUrl = 'http://board.test') =>
    new ThrumApi({ baseUrl, token: 'tok', fetch: board.fetch, idle: () => idle });

  it('says so on every request: reads, long polls, writes, uploads and downloads', async () => {
    const board = new FakeBoard()
      .on('GET /orgs', [orgJson()])
      .on('POST /items/AC-1/moves', itemJson())
      .on('POST /orgs/AC/files', { name: 'a.png', media_type: 'image/png', sha256: 'ab', bytes: 3 })
      .on('GET /artifacts/a-1/files/a.png', { any: 'bytes' });
    const api = quiet(board, true);
    await api.listOrgs();
    await api.orgChanges('AC', null, 0);
    await api.move('AC-1', 'spec');
    await api.upload('AC', 'a.png', 'image/png', new Blob(['abc']));
    await api.downloadArtifactFile('a-1', 'a.png');
    expect(board.requests).toHaveLength(5);
    for (const r of board.requests) expect(r.headers['X-Thrum-Idle']).toBe('1');
  });

  it('says nothing while someone is there', async () => {
    const board = new FakeBoard().on('GET /orgs', [orgJson()]);
    await quiet(board, false).listOrgs();
    expect(board.requests[0].headers['X-Thrum-Idle']).toBeUndefined();
  });

  it('applies on the board\'s own origin too, beside the cookie', async () => {
    const board = new FakeBoard().on('GET /orgs', [orgJson()]);
    await new ThrumApi({ baseUrl: window.location.origin, fetch: board.fetch, idle: () => true }).listOrgs();
    expect(board.requests[0].headers['X-Thrum-Idle']).toBe('1');
  });
});

describe('removing a member', () => {
  it('deletes by user id, with the segments encoded', async () => {
    const board = new FakeBoard().on('DELETE /orgs/AC/members/u 1', null);
    await apiOf(board).removeMember('AC', 'u 1');
    expect(board.sent('DELETE /orgs/AC/members/u 1')).toHaveLength(1);
  });
});
