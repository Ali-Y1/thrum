import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import type { Json } from '../../api/models';
import { FakeBoard, Reply, type Recorded } from '../../test/fake-board';
import { projectJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';

afterEach(() => cleanup());

/** A project as the board lists it, with its switches. */
const withSwitches = (slug: string, name: string, over: Json = {}): Json => ({
  ...projectJson(slug, name),
  ship_on_verify: false,
  auto_fix: false,
  auto_fix_max_rounds: 3,
  approve_plans: true,
  ready_after_build: false,
  agent_resolves_conflicts: false,
  merge_after_review: false,
  ...over,
});

/** A board that keeps what `PATCH …/projects/{slug}` sets and answers with the project. */
function boardWith(projects: Json[]) {
  const board = new FakeBoard().on('GET /orgs/AC/projects', () => projects);
  for (const p of projects) {
    board.on(`PATCH /orgs/AC/projects/${String(p['slug'])}`, (r: Recorded) => Object.assign(p, r.body));
  }
  return board;
}

describe("a project's settings", () => {
  it('shows each switch with what it does, as thrumctl project show does', async () => {
    const board = boardWith([
      withSwitches('main', 'Main', { auto_fix: true, auto_fix_max_rounds: 5 }),
      withSwitches('gym', 'Gym', { approve_plans: false, ship_on_verify: true }),
    ]);
    await renderApp(board, '/settings/projects');
    const main = await screen.findByTestId('project.settings.main');
    const labels = [...main.querySelectorAll('.toggle-text > span:first-child')].map((e) => e.textContent);
    expect(labels).toEqual([
      'Approve plans',
      'Ready after build',
      'Auto fix',
      'Ship on verify',
      'Agent resolves conflicts',
      'Merge after review',
    ]);
    expect(main).toHaveTextContent(
      'Staff approve each plan; off, a plan that passes with no open decision moves on to Spec by itself.',
    );
    expect(main).toHaveTextContent("The board marks a passing build's draft pull requests ready for review.");
    expect(main).toHaveTextContent('A failing review sends the item back to Build, at most 5 rounds.');
    expect(main).toHaveTextContent('A passing verification moves the item to Ship.');
    expect(main).toHaveTextContent(
      "The build's agent resolves a merge conflict that touches no contract file; off, a person resolves every one.",
    );
    expect(main).toHaveTextContent(
      'The board merges a pull request whose check and review passed on its head and that touches no contract file; off, a person merges every one.',
    );
    const on = (slug: string) =>
      ['approvePlans', 'readyAfterBuild', 'autoFix', 'shipOnVerify', 'agentResolvesConflicts', 'mergeAfterReview'].filter(
        (f) => (screen.getByTestId(`project.${slug}.${f}`) as HTMLInputElement).checked,
      );
    expect(on('main')).toEqual(['approvePlans', 'autoFix']);
    expect(on('gym')).toEqual(['shipOnVerify']);
    expect(screen.getByTestId('project.settings.gym')).toHaveTextContent('at most 3 rounds');
  });

  it('a switch is saved at once, alone, through the project endpoint', async () => {
    const board = boardWith([withSwitches('main', 'Main'), withSwitches('gym', 'Gym')]);
    const { user } = await renderApp(board, '/settings/projects');
    await user.click(await screen.findByTestId('project.main.approvePlans'));
    await waitFor(() => expect(board.sent('PATCH /orgs/AC/projects/main')[0]?.body).toEqual({ approve_plans: false }));
    await waitFor(() => expect(screen.getByTestId('project.main.approvePlans')).not.toBeChecked());
    // The other project, and the other switches, are as they were.
    expect(screen.getByTestId('project.gym.approvePlans')).toBeChecked();
    expect(board.sent('PATCH /orgs/AC/projects/gym')).toHaveLength(0);

    await waitFor(() => expect(screen.getByTestId('project.gym.agentResolvesConflicts')).toBeEnabled());
    await user.click(screen.getByTestId('project.gym.agentResolvesConflicts'));
    await waitFor(() =>
      expect(board.sent('PATCH /orgs/AC/projects/gym')[0]?.body).toEqual({ agent_resolves_conflicts: true }),
    );
    await waitFor(() => expect(screen.getByTestId('project.gym.agentResolvesConflicts')).toBeChecked());
    await waitFor(() => expect(screen.getByTestId('project.main.readyAfterBuild')).toBeEnabled());
    for (const [field, wire] of [
      ['readyAfterBuild', 'ready_after_build'],
      ['autoFix', 'auto_fix'],
      ['shipOnVerify', 'ship_on_verify'],
      ['mergeAfterReview', 'merge_after_review'],
    ]) {
      const before = board.sent('PATCH /orgs/AC/projects/main').length;
      await user.click(screen.getByTestId(`project.main.${field}`));
      await waitFor(() => expect(board.sent('PATCH /orgs/AC/projects/main')).toHaveLength(before + 1));
      expect(board.sent('PATCH /orgs/AC/projects/main')[before]?.body).toEqual({ [wire!]: true });
      await waitFor(() => expect(screen.getByTestId(`project.main.${field}`)).toBeChecked());
      await waitFor(() => expect(screen.getByTestId(`project.main.${field}`)).toBeEnabled());
    }
    // The rest of the card is still there.
    expect(within(screen.getByTestId('project.main')).getByTestId('project.addRepository.main')).toBeInTheDocument();
  });

  it('a refusal is shown and the switch stays where the board has it', async () => {
    const board = boardWith([withSwitches('main', 'Main')]).on(
      'PATCH /orgs/AC/projects/main',
      new Reply(403, { error: 'forbidden', message: 'Only staff change a project.', details: [] }),
    );
    const { user } = await renderApp(board, '/settings/projects');
    await user.click(await screen.findByTestId('project.main.shipOnVerify'));
    expect(await screen.findByText('Only staff change a project.')).toBeInTheDocument();
    expect(screen.getByTestId('project.main.shipOnVerify')).not.toBeChecked();
  });
});
