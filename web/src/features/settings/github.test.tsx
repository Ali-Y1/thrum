import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { FakeBoard, Reply } from '../../test/fake-board';
import { githubJson, installationJson, orgDetailJson, orgJson, projectJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { browser } from './github';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const boardWith = (github: unknown) =>
  new FakeBoard().on('GET /orgs/AC/projects', [projectJson()]).on('GET /orgs/AC/github', github);

describe('settings, GitHub', () => {
  it('shows the app, each installation and how each repository is read', async () => {
    const board = boardWith(
      githubJson({
        installations: [
          installationJson(),
          installationJson({
            installation_id: 42,
            account_login: 'kim',
            account_type: 'User',
            repository_selection: 'all',
            repositories: [],
            suspended_at: '2026-10-26T10:00:00Z',
            connected_by: null,
          }),
        ],
      }),
    );
    await renderApp(board, '/settings/github');
    expect(await screen.findByTestId('github.app')).toHaveTextContent('Set up as thrum-board');
    expect(screen.getByTestId('github.token')).toHaveTextContent('Not held');
    expect(screen.queryByTestId('github.warning')).toBeNull();
    const org = screen.getByTestId('github.installation.41');
    expect(org).toHaveTextContent('acme');
    expect(org).toHaveTextContent('organization');
    expect(org).toHaveTextContent('acme/acme-api');
    expect(org).toHaveTextContent('Connected by Kim');
    expect(within(org).queryByText('SUSPENDED')).toBeNull();
    const person = screen.getByTestId('github.installation.42');
    expect(person).toHaveTextContent('person');
    expect(person).toHaveTextContent('all repositories');
    expect(screen.getByTestId('github.suspended.42')).toHaveTextContent('SUSPENDED');
    expect(screen.getByTestId('github.repository.acme-api')).toHaveTextContent('acme/acme-apimainthe app');
    const notRead = screen.getByTestId('github.repository.acme-web');
    expect(notRead).toHaveTextContent('nothing: not read');
    expect(notRead).toHaveTextContent('never');
    expect(notRead).toHaveTextContent('GitHub answered 404');
  });

  it('shows the warning, and why Connect is off when the board has no app', async () => {
    const board = boardWith(
      githubJson({
        app: { configured: false, slug: null, problems: ['THRUM_GITHUB_APP_ID is not set'] },
        installations: [],
        warning: 'Neither a GitHub App installation nor THRUM_GITHUB_TOKEN: no repository is read.',
      }),
    );
    await renderApp(board, '/settings/github');
    expect(await screen.findByTestId('github.warning')).toHaveTextContent('no repository is read');
    expect(screen.getByTestId('github.app')).toHaveTextContent('Not set up on this board');
    expect(screen.getByTestId('github.problems')).toHaveTextContent('THRUM_GITHUB_APP_ID is not set');
    expect(screen.getByTestId('github.connect')).toBeDisabled();
    expect(screen.getByTestId('github.connect.reason')).toHaveTextContent("needs the board's GitHub App");
  });

  it('connects: asks the board for the install page and goes there', async () => {
    const assign = vi.spyOn(browser, 'assign').mockImplementation(() => {});
    const board = boardWith(githubJson()).on('POST /orgs/AC/github/connect', {
      url: 'https://github.com/apps/thrum-board/installations/new?state=s1',
      expires_at: '2026-10-26T09:15:00Z',
    });
    const { user } = await renderApp(board, '/settings/github');
    await user.click(await screen.findByTestId('github.connect'));
    await waitFor(() => expect(assign).toHaveBeenCalledWith('https://github.com/apps/thrum-board/installations/new?state=s1'));
    expect(board.sent('POST /orgs/AC/github/connect')).toHaveLength(1);
  });

  it('says why when the board refuses to connect, and stays', async () => {
    const assign = vi.spyOn(browser, 'assign').mockImplementation(() => {});
    const board = boardWith(githubJson()).on(
      'POST /orgs/AC/github/connect',
      new Reply(409, { error: 'conflict', message: 'THRUM_PUBLIC_URL is not set', details: [] }),
    );
    const { user } = await renderApp(board, '/settings/github');
    await user.click(await screen.findByTestId('github.connect'));
    expect(await screen.findByText('THRUM_PUBLIC_URL is not set')).toBeInTheDocument();
    expect(assign).not.toHaveBeenCalled();
  });

  it('disconnects after asking, and says to uninstall the app on GitHub too', async () => {
    let installations = [installationJson()];
    const board = new FakeBoard()
      .on('GET /orgs/AC/projects', [projectJson()])
      .on('GET /orgs/AC/github', () => githubJson({ installations }))
      .on('DELETE /orgs/AC/github/installations/41', () => {
        installations = [];
        return {
          installation_id: 41,
          account_login: 'acme',
          uninstall_url: 'https://github.com/organizations/acme/settings/installations/41',
          message: 'The board forgot the installation on acme.',
        };
      });
    const { user } = await renderApp(board, '/settings/github');
    await user.click(await screen.findByTestId('github.disconnect.41'));
    await user.click(screen.getByTestId('github.disconnect.confirm'));
    expect(await screen.findByTestId('github.disconnected.message')).toHaveTextContent(
      'The board forgot the installation on acme.',
    );
    expect(screen.getByTestId('github.uninstall')).toHaveAttribute(
      'href',
      'https://github.com/organizations/acme/settings/installations/41',
    );
    expect(board.sent('DELETE /orgs/AC/github/installations/41')).toHaveLength(1);
    await user.click(screen.getByTestId('github.disconnected.done'));
    await waitFor(() => expect(screen.queryByTestId('github.installation.41')).toBeNull());
  });

  it('reads the repositories now, says what came of it, and shows the view again', async () => {
    const board = boardWith(githubJson()).on('POST /orgs/AC/history/sync', {
      repositories: 1,
      failed: [{ repository: 'acme/acme-web', error: 'GitHub answered 404' }],
      without_credentials: ['kim/notes'],
    });
    const { user } = await renderApp(board, '/settings/github');
    await user.click(await screen.findByTestId('github.readNow'));
    expect(await screen.findByTestId('github.synced.count')).toHaveTextContent('1 repository read.');
    expect(screen.getByTestId('github.synced.failed')).toHaveTextContent('acme/acme-web: GitHub answered 404');
    expect(screen.getByTestId('github.synced.withoutCredentials')).toHaveTextContent('kim/notes');
    expect(board.sent('POST /orgs/AC/history/sync')).toHaveLength(1);
    await waitFor(() => expect(board.sent('GET /orgs/AC/github')).toHaveLength(2));
  });

  it('says why when nothing can be read', async () => {
    const board = boardWith(githubJson()).on(
      'POST /orgs/AC/history/sync',
      new Reply(409, { error: 'conflict', message: 'No repository can be read', details: [] }),
    );
    const { user } = await renderApp(board, '/settings/github');
    await user.click(await screen.findByTestId('github.readNow'));
    expect(await screen.findByText('No repository can be read')).toBeInTheDocument();
    expect(screen.queryByTestId('github.synced.count')).toBeNull();
  });

  it("says GitHub is connected on GitHub's return, in the org it names, then drops the query", async () => {
    const board = new FakeBoard()
      .on('GET /orgs', [orgJson('AC'), orgJson('AD', 'ledgerly')])
      .on('GET /orgs/AD/projects', [projectJson()])
      .on('GET /orgs/AD/github', githubJson());
    const { session } = await renderApp(board, '/settings/github?org=AD&github=connected');
    expect(await screen.findByTestId('github.connected')).toHaveTextContent('GitHub is connected');
    expect(session.org?.key).toBe('AD');
    await waitFor(() => expect(window.location.hash).toBe('#/settings/github'));
    expect(await screen.findByTestId('github.app')).toBeInTheDocument();
    expect(board.sent('GET /orgs/AC/github')).toHaveLength(0);
  });

  it("says it failed on a refusal's back link", async () => {
    const board = boardWith(githubJson());
    await renderApp(board, '/settings/github?org=AC&github=failed');
    expect(await screen.findByTestId('github.failed')).toHaveTextContent('GitHub was not connected');
    expect(screen.queryByTestId('github.connected')).toBeNull();
  });
});

describe('settings, GitHub, stations in GitHub Actions', () => {
  const withDispatch = (dispatch: unknown) =>
    boardWith(githubJson()).on('GET /orgs/AC', { ...orgDetailJson(), dispatch });

  it('starts the workflow for github jobs, and stops it', async () => {
    const board = withDispatch(null).on('PUT /orgs/AC/dispatch', {
      repo: 'acme/acme-ci',
      workflow: 'thrum-station.yml',
      ref: 'main',
      token_env: 'THRUM_GITHUB_TOKEN',
    });
    const { user } = await renderApp(board, '/settings/github');
    expect(await screen.findByTestId('dispatch.status')).toHaveTextContent('Off: jobs labelled github wait');
    await user.type(screen.getByTestId('dispatch.repo'), ' acme/acme-ci ');
    await user.click(screen.getByTestId('dispatch.save'));
    await waitFor(() =>
      expect(board.sent('PUT /orgs/AC/dispatch')[0]?.body).toEqual({
        repo: 'acme/acme-ci',
        workflow: 'thrum-station.yml',
        ref: 'main',
        token_env: 'THRUM_GITHUB_TOKEN',
      }),
    );
  });

  it('shows the one in use, and stopping it sends null', async () => {
    const board = withDispatch({
      repo: 'acme/acme-ci',
      workflow: 'stations.yml',
      ref: 'release',
      token_env: 'CI_TOKEN',
    }).on('PUT /orgs/AC/dispatch', new Reply(200, null));
    const { user } = await renderApp(board, '/settings/github');
    expect(await screen.findByTestId('dispatch.status')).toHaveTextContent(
      'Each job labelled github starts stations.yml on acme/acme-ci at release',
    );
    expect(screen.getByTestId('dispatch.tokenEnv')).toHaveValue('CI_TOKEN');
    await user.click(screen.getByTestId('dispatch.stop'));
    await user.click(await screen.findByTestId('dispatch.stop.confirm'));
    await waitFor(() => expect(board.sent('PUT /orgs/AC/dispatch')).toHaveLength(1));
    expect(board.sent('PUT /orgs/AC/dispatch')[0]?.body).toBeNull();
  });

  it('says what the board refuses', async () => {
    const board = withDispatch(null).on(
      'PUT /orgs/AC/dispatch',
      new Reply(422, { error: 'invalid', message: 'the dispatch is refused', details: ['repo "x" is not owner/name'] }),
    );
    const { user } = await renderApp(board, '/settings/github');
    await user.type(await screen.findByTestId('dispatch.repo'), 'x');
    await user.click(screen.getByTestId('dispatch.save'));
    expect(await screen.findByText(/repo "x" is not owner\/name/)).toBeInTheDocument();
  });
});
