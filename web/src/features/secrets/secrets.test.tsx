import { cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard, Reply } from '../../test/fake-board';
import { projectJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';

afterEach(() => cleanup());

const secretJson = (over: Record<string, unknown> = {}) => ({
  name: 'STAGE_TOKEN',
  project: null,
  stations: ['verify'],
  sessions: false,
  board_own: false,
  key_matches: true,
  opens: true,
  set_by: 'Sam',
  set_at: '2026-10-23T09:00:00Z',
  created_at: '2026-10-23T09:00:00Z',
  ...over,
});

const deliveredJson = {
  id: 2,
  kind: 'secrets_delivered',
  actor_kind: 'system',
  actor: null,
  data: { item: 'SB-11', station: 'verify', names: ['STAGE_TOKEN'], to: { runner: 'ec2' } },
  created_at: '2026-10-23T09:05:00Z',
};

describe('secrets', () => {
  it('lists names and scope, sets one write-only, and logs who received it', async () => {
    let secrets = [secretJson()];
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/secrets', () => secrets)
      .on('GET /orgs/SB/events', [deliveredJson])
      .on('PUT /orgs/SB/secrets/BUILD_TOKEN', () => {
        secrets = [...secrets, secretJson({ name: 'BUILD_TOKEN', project: 'main', stations: ['build'] })];
        return secrets[1];
      });
    const { user } = await renderApp(board, '/secrets');
    expect(await screen.findByTestId('secret.org.STAGE_TOKEN')).toHaveTextContent(
      'every project · Verify · set by Sam',
    );
    expect(screen.getByTestId('secrets.log')).toHaveTextContent('SB-11 verify received STAGE_TOKEN (runner ec2)');

    await user.click(screen.getByTestId('secrets.new'));
    await user.type(screen.getByTestId('secret.name'), 'build_token');
    await user.click(screen.getByTestId('secret.save'));
    expect(screen.getByText('A new secret needs a value.')).toBeInTheDocument();
    expect(screen.getByText('Choose the stations whose jobs receive it, or let connections name it.')).toBeInTheDocument();
    await user.selectOptions(screen.getByTestId('secret.project'), 'main');
    await user.type(screen.getByTestId('secret.value'), 's3cret');
    await user.click(screen.getByTestId('secret.station.build'));
    await user.click(screen.getByTestId('secret.save'));
    await waitFor(() => expect(board.sent('PUT /orgs/SB/secrets/BUILD_TOKEN')).toHaveLength(1));
    const sent = board.sent('PUT /orgs/SB/secrets/BUILD_TOKEN')[0];
    expect(sent.body).toEqual({ stations: ['build'], sessions: false, connections: false, value: 's3cret' });
    expect(sent.query.get('project')).toBe('main');
    expect(await screen.findByTestId('secret.main.BUILD_TOKEN')).toBeInTheDocument();
    expect(document.body).not.toHaveTextContent('s3cret');
  });

  it('changes who receives a secret without sending a value', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/secrets', [secretJson()])
      .on('GET /orgs/SB/events', [])
      .on('PUT /orgs/SB/secrets/STAGE_TOKEN', secretJson({ sessions: true }));
    const { user } = await renderApp(board, '/secrets');
    await user.click(await screen.findByTestId('secret.menu.org.STAGE_TOKEN'));
    await user.click(screen.getByTestId('secret.edit'));
    await user.click(screen.getByTestId('secret.sessions'));
    await user.click(screen.getByTestId('secret.save'));
    await waitFor(() =>
      expect(board.sent('PUT /orgs/SB/secrets/STAGE_TOKEN')[0]?.body).toEqual({ stations: ['verify'], sessions: true, connections: false }),
    );
  });

  it('says so when the board has no key, and still rotates the webhook secret', async () => {
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on(
        'GET /orgs/SB/secrets',
        new Reply(409, { error: 'conflict', message: 'the board keeps no secrets', details: [] }),
      )
      .on('GET /orgs/SB/events', [])
      .on('POST /orgs/SB/webhook-secret/rotate', { webhook_secret: 'new-hook-secret' });
    const { user } = await renderApp(board, '/secrets');
    expect(await screen.findByTestId('secrets.noKey')).toHaveTextContent('THRUM_SECRETS_KEY is not set');
    expect(screen.queryByTestId('secrets.new')).toBeNull();
    await user.click(screen.getByTestId('webhook.rotate'));
    await user.click(screen.getByText('New secret'));
    expect(await screen.findByTestId('secret.Webhook secret')).toHaveTextContent('new-hook-secret');
  });

  it('seals what the previous key holds under the new one, and rotates the handoff secret', async () => {
    let secrets = [secretJson({ key_matches: false }), secretJson({ name: 'LOST', key_matches: false, opens: false })];
    const board = new FakeBoard()
      .on('GET /orgs/SB/projects', [projectJson()])
      .on('GET /orgs/SB/secrets', () => secrets)
      .on('GET /orgs/SB/events', [])
      .on('POST /orgs/SB/secrets/rekey', () => {
        secrets = [secretJson(), secrets[1]];
        return { rekeyed: ['STAGE_TOKEN'], skipped: 0, unreadable: ['LOST'] };
      })
      .on('POST /orgs/SB/handoff-secret/rotate', { handoff_secret: 'new-handoff' });
    const { user } = await renderApp(board, '/secrets');
    expect(await screen.findByTestId('secret.org.STAGE_TOKEN')).toHaveTextContent('under the previous key');
    expect(screen.getByTestId('secret.org.LOST')).toHaveTextContent('a key the board does not have');
    expect(screen.getByTestId('secrets.stale')).toHaveTextContent('One secret is still sealed');
    await user.click(screen.getByTestId('secrets.rekey'));
    expect(await screen.findByTestId('rekey.result')).toHaveTextContent(
      '1 sealed again, 0 already under it. Under a key the board no longer has: LOST. Set each again.',
    );
    await user.click(screen.getByTestId('rekey.done'));
    await waitFor(() => expect(screen.queryByTestId('secrets.stale')).toBeNull());

    await user.click(screen.getByTestId('handoff.rotate'));
    await user.click(screen.getByTestId('handoff.confirm'));
    expect(await screen.findByTestId('secret.Handoff secret')).toHaveTextContent('new-handoff');
  });

  it('is staff only', async () => {
    const board = new FakeBoard().on('GET /orgs/SB/projects', [projectJson()]).on('GET /orgs/SB/items', []);
    await renderApp(board, '/secrets', 'reporter');
    expect(await screen.findByText('My issues')).toBeInTheDocument();
    expect(board.sent('GET /orgs/SB/secrets')).toHaveLength(0);
  });
});
