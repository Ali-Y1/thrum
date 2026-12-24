import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { FakeBoard, type Recorded } from '../../test/fake-board';
import { projectJson, spaceJson, summaryJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { sameFilter } from './saved-views';

afterEach(() => cleanup());

const viewJson = (id: string, name: string, filter: Record<string, string>, shared = false, position = 0) => ({
  id,
  name,
  filter,
  shared,
  position,
  updated_at: '2026-11-29T10:00:00Z',
});

/** A staff board with two spaces, a shared view and one of the reader's own. */
function board(views = [
  viewJson('v-1', 'Triage', { space: 'all', state: 'plan', view: 'list' }, true),
  viewJson('v-2', 'Acme', { space: 'space-1', needs: 'you' }),
]) {
  const held = [...views];
  return new FakeBoard()
    .on('GET /orgs/AC/projects', [projectJson()])
    .on('GET /orgs/AC/spaces', [spaceJson('space-1', 'Acme Travel'), spaceJson('space-2', 'Globex')])
    .on('GET /orgs/AC/items', [summaryJson({ key: 'AC-1', title: 'Refund rounding', state: 'plan', jobs: [] })])
    .on('GET /orgs/AC/views', () => held)
    .on('POST /orgs/AC/views', (r: Recorded) => {
      const body = r.body as { name: string; filter: Record<string, string>; shared?: boolean };
      const made = viewJson(`v-${held.length + 1}`, body.name, body.filter, body.shared ?? false, held.length);
      held.push(made);
      return made;
    })
    .on('PATCH /orgs/AC/views/v-2', (r: Recorded) => {
      const at = held.findIndex((v) => v.id === 'v-2');
      held[at] = { ...held[at], ...(r.body as object) };
      return held[at];
    });
}

const itemsAsked = (b: FakeBoard) => b.sent('GET /orgs/AC/items').map((r) => r.query.get('space_id'));

describe('saved views', () => {
  it('lists the shared views first, then the reader own, beside Everything', async () => {
    await renderApp(board());
    const tabs = await screen.findByTestId('views');
    await waitFor(() => expect(within(tabs).getAllByRole('tab').map((t) => t.textContent?.trim())).toEqual(['Everything', 'Triage', 'Acme']));
    expect(screen.getByTestId('views.tab.Triage')).toHaveAttribute('title', 'Shared with staff');
    // A fresh board, every space: Everything is the tab shown.
    expect(screen.getByTestId('views.everything')).toHaveAttribute('aria-selected', 'true');
  });

  it("a tab puts its filters in the address and reads that space's items", async () => {
    const b = board();
    const { user } = await renderApp(b);
    await user.click(await screen.findByTestId('views.tab.Acme'));
    await waitFor(() => expect(window.location.hash).toContain('tab=v-2'));
    expect(window.location.hash).toContain('space=space-1');
    expect(window.location.hash).toContain('needs=you');
    await waitFor(() => expect(itemsAsked(b)).toContain('space-1'));
    expect(screen.getByTestId('views.tab.Acme')).toHaveAttribute('aria-selected', 'true');
    // The tab names the space, so no space filter stands beside it.
    expect(screen.queryByTestId('filter.space')).toBeNull();
    expect(screen.getByTestId('filter.needsYou')).toHaveAttribute('aria-pressed', 'true');
    // Everything shows every space again.
    await user.click(screen.getByTestId('views.everything'));
    await waitFor(() => expect(window.location.hash).toContain('space=all'));
    expect(window.location.hash).not.toContain('tab=');
    expect(screen.getByTestId('filter.space')).toHaveTextContent('Space');
    expect(screen.queryByTestId('filter.space.clear')).toBeNull();
  });

  it('a filter changed under a tab marks it, and its menu saves the change', async () => {
    const b = board();
    const { user } = await renderApp(b, '/?space=space-1&needs=you&tab=v-2');
    expect(await screen.findByTestId('views.tab.Acme')).toHaveAttribute('aria-selected', 'true');
    expect(screen.queryByTestId('views.changed')).toBeNull();
    await user.click(screen.getByTestId('filter.kind'));
    await user.click(await screen.findByTestId('filter.kind.bug'));
    expect(await screen.findByTestId('views.changed')).toBeInTheDocument();
    await user.click(screen.getByTestId('views.menu'));
    await user.click(await screen.findByTestId('views.update'));
    await waitFor(() => expect(b.sent('PATCH /orgs/AC/views/v-2')).toHaveLength(1));
    expect(b.sent('PATCH /orgs/AC/views/v-2')[0].body).toEqual({
      filter: { space: 'space-1', needs: 'you', kind: 'bug' },
    });
    await waitFor(() => expect(screen.queryByTestId('views.changed')).toBeNull());
  });

  it('saves the board as it stands under a name, shared when asked', async () => {
    const b = board([]);
    const { user } = await renderApp(b);
    await user.click(await screen.findByTestId('filter.space'));
    await user.click(await screen.findByTestId('filter.space.space-2'));
    await waitFor(() => expect(window.location.hash).toContain('space=space-2'));
    await user.click(screen.getByTestId('views.save'));
    await user.type(await screen.findByTestId('views.dialog.name'), '  Globex  ');
    await user.click(screen.getByTestId('views.dialog.shared'));
    await user.click(screen.getByTestId('views.dialog.submit'));
    await waitFor(() => expect(b.sent('POST /orgs/AC/views')).toHaveLength(1));
    expect(b.sent('POST /orgs/AC/views')[0].body).toEqual({ name: 'Globex', filter: { space: 'space-2' }, shared: true });
    expect(await screen.findByTestId('views.tab.Globex')).toHaveAttribute('aria-selected', 'true');
    expect(window.location.hash).toContain('tab=v-1');
  });

  it('a name is required', async () => {
    const b = board([]);
    const { user } = await renderApp(b);
    await user.click(await screen.findByTestId('views.save'));
    await user.click(await screen.findByTestId('views.dialog.submit'));
    expect(await screen.findByText('A view needs a name.')).toBeInTheDocument();
    expect(b.sent('POST /orgs/AC/views')).toHaveLength(0);
  });

  it('a reporter keeps views without a space and is offered no space or sharing', async () => {
    const b = board([]);
    const { user } = await renderApp(b, '/', 'reporter');
    await user.click(await screen.findByTestId('filter.needsYou'));
    expect(screen.queryByTestId('filter.space')).toBeNull();
    await user.click(screen.getByTestId('views.save'));
    expect(screen.queryByTestId('views.dialog.shared')).toBeNull();
    await user.type(await screen.findByTestId('views.dialog.name'), 'Mine');
    await user.click(screen.getByTestId('views.dialog.submit'));
    await waitFor(() => expect(b.sent('POST /orgs/AC/views')).toHaveLength(1));
    expect(b.sent('POST /orgs/AC/views')[0].body).toEqual({ name: 'Mine', filter: { needs: 'you' } });
    expect(b.sent('GET /orgs/AC/spaces')).toHaveLength(0);
  });
});

describe('the space filter', () => {
  it('lives on the board, offers Internal, and reads the items in no space', async () => {
    const b = board([]);
    const { user } = await renderApp(b);
    await user.click(await screen.findByTestId('filter.space'));
    const panel = await screen.findByTestId('filter.space.panel');
    expect(within(panel).getAllByRole('option').map((o) => o.textContent?.trim())).toEqual([
      'Every space',
      'Internal',
      'Acme Travel',
      'Globex',
    ]);
    await user.click(screen.getByTestId('filter.space.internal'));
    await waitFor(() => expect(itemsAsked(b)).toContain('internal'));
    expect(window.location.hash).toContain('space=internal');
    expect(screen.getByTestId('filter.space')).toHaveTextContent('Space:Internal');
    expect(screen.getByTestId('page-where')).toHaveTextContent('Internal');
    // Not in the account menu any more.
    await user.click(screen.getByTestId('account.menu'));
    expect(screen.queryByTestId('account.space')).toBeNull();
  });
});

describe('sameFilter', () => {
  it('ignores the order of the keys, not their values', () => {
    expect(sameFilter({ a: '1', b: '2' }, { b: '2', a: '1' })).toBe(true);
    expect(sameFilter({ a: '1' }, { a: '1', b: '2' })).toBe(false);
    expect(sameFilter({ a: '1' }, { a: '2' })).toBe(false);
  });
});
