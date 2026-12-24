import { describe, expect, it } from 'vitest';
import { decodeFeatureMap, decodeMapEntry } from '../../api/models';
import { flowMapJson, mapActionJson, mapEntryJson } from '../../test/fixtures';
import { BOX, edgePath, flowOnDiagram, layoutDiagram } from './map-diagram';

const entry = (slug: string, over: Record<string, unknown> = {}) =>
  decodeMapEntry(mapEntryJson({ slug, title: slug, actions: [], ...over }));

describe('the diagram of a part of the map', () => {
  it('puts a screen a step right of the one that leads to it, and joins them by the action or the step', () => {
    const list = entry('invoices', {
      actions: [mapActionJson('+ Travel Invoice', { to: 'invoices-new' }), mapActionJson('Open', { kind: 'row', to: 'invoice' }), mapActionJson('Help', { to: 'help' })],
    });
    const form = entry('invoices-new', {
      actions: [
        mapActionJson('Ticket', { kind: 'tile', to: 'ticket' }),
        mapActionJson('Save as Draft', { changes_data: true, to: 'invoice', status: 'stale' }),
        mapActionJson('Save and new', { changes_data: true, to: 'invoice' }),
        mapActionJson('Print', { to: 'invoices-new' }),
        mapActionJson('Gone', { to: 'no-such-screen' }),
      ],
    });
    const ticket = entry('ticket', { kind: 'form', parent: 'invoices-new', step: 'click the Ticket tile', actions: [mapActionJson('Add', { to: 'invoices-new' })] });
    const record = entry('invoice', { kind: 'record', parent: 'invoices', step: 'open a row' });
    const tab = entry('invoice-notes', { kind: 'tab', parent: 'invoice', step: 'the Notes tab' });
    const help = entry('help', { area: 'Other' });
    const shown = [list, form, ticket, record, tab];
    const d = layoutDiagram(shown, [...shown, help]);
    expect(d.nodes.map((n) => [n.slug, n.column, n.row, n.outside])).toEqual([
      ['invoices', 0, 0, false],
      ['invoices-new', 1, 0, false],
      ['invoice', 1, 1, false],
      ['help', 1, 2, true],
      ['ticket', 2, 0, false],
      ['invoice-notes', 2, 1, false],
    ]);
    const edge = (from: string, to: string) => d.edges.find((e) => e.from === from && e.to === to);
    // An action names the arrow; the step names a screen that only lives there.
    expect(edge('invoices', 'invoices-new')).toMatchObject({ kind: 'action', labels: ['+ Travel Invoice'], changesData: false });
    expect(edge('invoices', 'invoice')).toMatchObject({ kind: 'action', labels: ['Open'] });
    expect(edge('invoice', 'invoice-notes')).toMatchObject({ kind: 'inside', labels: ['the Notes tab'] });
    expect(edge('invoices-new', 'ticket')).toMatchObject({ kind: 'action', labels: ['Ticket'] });
    // Two actions to one screen share an arrow; one that changes data is marked in its label.
    expect(edge('invoices-new', 'invoice')).toMatchObject({ labels: ['Save as Draft !', 'Save and new !'], changesData: true, stale: true });
    expect(edge('ticket', 'invoices-new')).toMatchObject({ kind: 'action', labels: ['Add'] });
    // An action that stays on its screen, or leads to no screen of the map, draws nothing.
    expect(edge('invoices-new', 'invoices-new')).toBeUndefined();
    expect(d.edges).toHaveLength(7);
    expect(d.width).toBe(BOX.pad * 2 + 3 * BOX.width + 2 * BOX.gapX);
    expect(d.height).toBe(BOX.pad * 2 + 3 * BOX.height + 2 * BOX.gapY);
    // Forward, down the same column, and back: each a curve between the boxes' sides.
    const at = (slug: string) => d.nodes.find((n) => n.slug === slug)!;
    expect(edgePath(at('invoices'), at('invoices-new')).d.startsWith(`M ${BOX.pad + BOX.width} `)).toBe(true);
    expect(edgePath(at('invoices-new'), at('invoice')).labelX).toBeGreaterThan(at('invoice').x + BOX.width);
    expect(edgePath(at('ticket'), at('invoices-new')).d.startsWith(`M ${at('ticket').x} `)).toBe(true);
  });

  it('stands every screen somewhere, also those that only live in each other', () => {
    const a = entry('a', { parent: 'b' });
    const b = entry('b', { parent: 'a' });
    const d = layoutDiagram([a, b], [a, b]);
    expect(d.nodes.map((n) => n.slug).sort()).toEqual(['a', 'b']);
    expect(layoutDiagram([], []).nodes).toEqual([]);
  });

  it('numbers the screens a flow walks and names the arrows it takes', () => {
    const map = decodeFeatureMap(flowMapJson());
    const { steps, taken } = flowOnDiagram(map.flows[0]!, map.entries);
    expect([...steps.entries()]).toEqual([
      ['invoice-list', [1]],
      ['invoice-new', [2, 3]],
    ]);
    // The first step's action leads to the form; the last one's leads nowhere known.
    expect([...taken]).toEqual(['invoice-list\ninvoice-new']);
    expect(flowOnDiagram(null, map.entries).steps.size).toBe(0);
  });
});
