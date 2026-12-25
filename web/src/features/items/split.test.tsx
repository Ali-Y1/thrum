import { cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { decodePartLine } from '../../api/models';
import { FakeBoard, Reply } from '../../test/fake-board';
import { itemJson, partRowJson, projectJson, repositoryJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';
import { emptyDraft, splitParts } from './split';

afterEach(cleanup);

const draft = (title: string, repository: string, waits = {}) => ({
  ...emptyDraft(repository),
  title,
  tasks: `- [ ] ${title}`,
  waits,
});

describe('splitting into parts', () => {
  it('numbers the parts after the existing ones and says every problem at once', () => {
    expect(splitParts([draft('Api', 'api'), draft('Web', 'web', { 1: 'merged' })], [])).toEqual({
      parts: [
        { title: 'Api', repository: 'api', tasks: '- [ ] Api', after: [] },
        { title: 'Web', repository: 'web', tasks: '- [ ] Web', after: [1] },
      ],
      problems: [],
    });
    const existing = [decodePartLine(partRowJson('AC-1.1', 1, 'api', 'build', 'Api'))];
    expect(splitParts([draft('More api', 'api', { 1: 'stack' })], existing)).toEqual({
      parts: [{ title: 'More api', repository: 'api', tasks: '- [ ] More api', after: [{ part: 1, wait: 'stack' }] }],
      problems: [],
    });
    expect(
      splitParts([{ ...emptyDraft('api'), waits: {} }, draft('Web', 'web', { 1: 'stack' })], []).problems,
    ).toEqual([
      'Part 1: a title is needed.',
      'Part 1: say what it does.',
      'Part 2: it stacks on part 1, which is in another repository.',
    ]);
    expect(splitParts([draft('Only', 'api')], []).problems).toEqual(['A first split needs two parts at least.']);
  });

  it('staff split an item in Build from its page', async () => {
    const repositories = [
      { ...repositoryJson(), id: 'r-1', name: 'api' },
      { ...repositoryJson(), id: 'r-2', name: 'web' },
    ];
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'build', moves: [] }))
      .on('GET /orgs/AC/projects', [projectJson('main', 'Main', repositories)])
      .on('POST /items/AC-1/parts', itemJson({ state: 'build', moves: [] }));
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('item.more'));
    await user.click(screen.getByTestId('item.split'));
    await user.click(await screen.findByTestId('split.submit'));
    expect(screen.getByTestId('split.problems')).toHaveTextContent('Part 1: a title is needed.');
    expect(board.sent('POST /items/AC-1/parts')).toHaveLength(0);

    await user.type(screen.getByTestId('split.title.1'), 'The totals box');
    await user.type(screen.getByTestId('split.tasks.1'), 'Grow the box');
    await user.type(screen.getByTestId('split.title.2'), 'The statement page');
    await user.selectOptions(screen.getByTestId('split.repository.2'), 'web');
    await user.type(screen.getByTestId('split.tasks.2'), 'Use the new box');
    await user.selectOptions(screen.getByTestId('split.wait.2.1'), 'merged');
    await user.selectOptions(
      screen.getByTestId('split.pullRequest.1'),
      'https://github.com/acme/acme-api/pull/320',
    );
    await user.click(screen.getByTestId('split.submit'));
    await waitFor(() =>
      expect(board.sent('POST /items/AC-1/parts')[0]?.body).toEqual({
        parts: [
          {
            title: 'The totals box',
            repository: 'api',
            tasks: 'Grow the box',
            after: [],
            pull_request: 'https://github.com/acme/acme-api/pull/320',
          },
          { title: 'The statement page', repository: 'web', tasks: 'Use the new box', after: [1] },
        ],
      }),
    );
  });

  it('offers no split outside Build, and shows what the board refuses', async () => {
    const board = new FakeBoard().on('GET /items/AC-1', itemJson({ state: 'spec' }));
    const { user } = await renderApp(board, '/items/AC-1');
    await user.click(await screen.findByTestId('item.more'));
    expect(screen.queryByTestId('item.split')).toBeNull();
    cleanup();

    const refusing = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'build', moves: [] }))
      .on('GET /orgs/AC/projects', [projectJson()])
      .on(
        'POST /items/AC-1/parts',
        new Reply(422, {
          error: 'invalid',
          message: 'the parts were refused',
          details: ['part 2: an unknown repository'],
        }),
      );
    const again = await renderApp(refusing, '/items/AC-1');
    await again.user.click(await screen.findByTestId('item.more'));
    await again.user.click(screen.getByTestId('item.split'));
    for (const n of [1, 2]) {
      await again.user.type(screen.getByTestId(`split.title.${n}`), `Part ${n}`);
      await again.user.type(screen.getByTestId(`split.tasks.${n}`), 'Do it');
    }
    await again.user.click(screen.getByTestId('split.submit'));
    expect(await screen.findByText(/part 2: an unknown repository/)).toBeInTheDocument();
  });
});
