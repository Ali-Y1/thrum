import { cleanup, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { FakeBoard } from '../../test/fake-board';
import { itemJson, triageArtifactId, triageArtifactJson } from '../../test/fixtures';
import { renderApp } from '../../test/harness';

// Pictures as a slideshow.

beforeEach(() => {
  let made = 0;
  vi.spyOn(URL, 'createObjectURL').mockImplementation(() => `blob:picture-${++made}`);
  vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const file = (name: string, media_type = 'image/png') => ({ name, media_type, sha256: 'a'.repeat(64), bytes: 2048 });

const pictures = ['01-invoice-form.png', '02-refund-saved.png', '03-statement.png'];

const fetched = (board: FakeBoard, id: string) =>
  board.requests.filter((r) => r.path.startsWith(`/artifacts/${id}/files/`)).map((r) => decodeURIComponent(r.path.split('/files/')[1]!));

describe('an artifact’s pictures', () => {
  const id = triageArtifactId;
  const artifactBoard = () => {
    const board = new FakeBoard().on(`GET /artifacts/${id}`, {
      ...triageArtifactJson(),
      files: [...pictures.map((p) => file(p)), file('feature-map.json', 'application/json')],
    });
    for (const p of pictures) board.on(`GET /artifacts/${id}/files/${p}`, `bytes of ${p}`);
    return board;
  };

  it('open as a slideshow at the one clicked, and the buttons, the keys and the thumbnails lead to the others', async () => {
    const board = artifactBoard();
    const { user } = await renderApp(board, `/artifacts/${id}`);
    await user.click(await screen.findByTestId('evidence.02-refund-saved.png'));
    const viewer = await screen.findByTestId('evidence.viewer');
    const count = within(viewer).getByTestId('evidence.viewer.count');
    const title = within(viewer).getByTestId('evidence.viewer.title');
    const shown = () => within(viewer).getByAltText(/\.png$/).getAttribute('alt');
    expect(count).toHaveTextContent('2 of 3');
    expect(title).toHaveTextContent('Step 2 · Refund saved');
    await waitFor(() => expect(shown()).toBe('02-refund-saved.png'));

    await user.click(within(viewer).getByTestId('evidence.viewer.next'));
    expect(count).toHaveTextContent('3 of 3');
    await waitFor(() => expect(shown()).toBe('03-statement.png'));
    // At the last one the button says so and keeps the focus, so the keys still work.
    expect(within(viewer).getByTestId('evidence.viewer.next')).toHaveAttribute('aria-disabled', 'true');
    expect(within(viewer).getByTestId('evidence.viewer.next')).toHaveFocus();

    await user.keyboard('{ArrowLeft}');
    expect(count).toHaveTextContent('2 of 3');
    await user.keyboard('{Home}');
    expect(count).toHaveTextContent('1 of 3');
    expect(title).toHaveTextContent('Step 1 · Invoice form');
    expect(within(viewer).getByTestId('evidence.viewer.previous')).toHaveAttribute('aria-disabled', 'true');
    // Past the first there is nothing.
    await user.keyboard('{ArrowLeft}');
    expect(count).toHaveTextContent('1 of 3');
    await user.keyboard('{End}');
    expect(count).toHaveTextContent('3 of 3');

    const strip = within(viewer).getByTestId('evidence.viewer.strip');
    expect(within(strip).getAllByRole('button')).toHaveLength(3);
    await user.click(within(viewer).getByTestId('evidence.viewer.strip.1'));
    expect(count).toHaveTextContent('2 of 3');
    expect(within(viewer).getByTestId('evidence.viewer.strip.1')).toHaveAttribute('aria-current', 'true');
    expect(within(viewer).getByTestId('evidence.viewer.strip.0')).not.toHaveAttribute('aria-current');

    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByTestId('evidence.viewer')).toBeNull());
    // The page, the dialog and its thumbnails showed each picture; each was fetched once, and
    // no other file was.
    expect(fetched(board, id).sort()).toEqual(pictures);
  });

  it('gives every object URL back when the page goes', async () => {
    const board = artifactBoard();
    const { user } = await renderApp(board, `/artifacts/${id}`);
    await user.click(await screen.findByTestId('evidence.01-invoice-form.png'));
    const viewer = await screen.findByTestId('evidence.viewer');
    // The picture and its three thumbnails.
    await waitFor(() => expect(viewer.querySelectorAll('img')).toHaveLength(4));
    const made = vi.mocked(URL.createObjectURL).mock.results.map((r) => r.value as string);
    expect(made.length).toBeGreaterThanOrEqual(7);
    cleanup();
    for (const url of made) expect(URL.revokeObjectURL).toHaveBeenCalledWith(url);
  });
});

describe('an item’s evidence', () => {
  const verify = { station: 'verify', artifact_id: 'art-v', verdict: 'pass', summary: 'All steps pass.', at: '2026-11-25T09:00:00Z', approved: false };
  const itemBoard = (files: unknown[]) => {
    const board = new FakeBoard()
      .on('GET /items/AC-1', itemJson({ state: 'test', stations: [verify] }))
      .on('GET /artifacts/art-v', { ...triageArtifactJson(), id: 'art-v', files });
    for (const p of pictures) board.on(`GET /artifacts/art-v/files/${p}`, `bytes of ${p}`);
    return board;
  };

  it('shows the last verify’s pictures on the item, one fetched at a time, and opens them larger', async () => {
    const board = itemBoard([...pictures.map((p) => file(p)), file('feature-results.json', 'application/json')]);
    const { user } = await renderApp(board, '/items/AC-1');
    const panel = await screen.findByTestId('item.evidence');
    expect(panel).toHaveTextContent('What the last verify saved');
    expect(within(panel).getByTestId('item.evidence.run')).toHaveAttribute('href', '#/artifacts/art-v');
    const count = within(panel).getByTestId('item.evidence.slides.count');
    expect(count).toHaveTextContent('1 of 3');
    await waitFor(() => expect(within(panel).getByAltText('01-invoice-form.png')).toBeInTheDocument());
    // Only the picture shown was fetched.
    expect(fetched(board, 'art-v')).toEqual(['01-invoice-form.png']);

    await user.click(within(panel).getByTestId('item.evidence.slides.next'));
    expect(count).toHaveTextContent('2 of 3');
    await waitFor(() => expect(within(panel).getByAltText('02-refund-saved.png')).toBeInTheDocument());
    expect(fetched(board, 'art-v')).toEqual(['01-invoice-form.png', '02-refund-saved.png']);

    // Larger: the dialog opens at the same picture, with every one as a thumbnail.
    await user.click(within(panel).getByTestId('item.evidence.slides.larger'));
    const viewer = await screen.findByTestId('evidence.viewer');
    expect(within(viewer).getByTestId('evidence.viewer.count')).toHaveTextContent('2 of 3');
    await waitFor(() => expect(fetched(board, 'art-v').sort()).toEqual(pictures));
  });

  it('says nothing when the verify saved no picture, or none ran', async () => {
    const board = itemBoard([file('feature-map.json', 'application/json')]);
    await renderApp(board, '/items/AC-1');
    expect(await screen.findByTestId('item.description')).toBeInTheDocument();
    await waitFor(() => expect(board.sent('GET /artifacts/art-v')).toHaveLength(1));
    expect(screen.queryByTestId('item.evidence')).toBeNull();

    cleanup();
    const none = new FakeBoard().on('GET /items/AC-1', itemJson({ state: 'build' }));
    await renderApp(none, '/items/AC-1');
    expect(await screen.findByTestId('item.description')).toBeInTheDocument();
    expect(screen.queryByTestId('item.evidence')).toBeNull();
    expect(none.requests.some((r) => r.path.startsWith('/artifacts/'))).toBe(false);
  });
});
