// A part of the feature map as a diagram: its screens as boxes and the actions that
// lead from one to the next as arrows, drawn in inline SVG from the map itself.
//
// - A column per step away from the screens that live in no other; a screen inside another
//   hangs from it by a dashed line (its step), an action is a solid arrow with its label.
// - An action that changes data is drawn in the error colour and its label ends in `!`, the
//   mark it has in the entry's own list; a stale one is dashed. Nothing is said by colour alone.
// - A box opens its entry. A flow shown on it numbers the boxes it walks and thickens the
//   arrows it takes; everything else steps back.
// - [MapLegend] says what the marks mean, once under all the diagrams of a page.

import { screenKindLabel, type MapEntry, type MapFlow } from '../../api/models';

export const BOX = { width: 176, height: 46, gapX: 104, gapY: 20, pad: 14 };

export interface DiagramNode {
  slug: string;
  title: string;
  kind: string;
  stale: boolean;
  /** A screen of another part of the map that an action here leads to. */
  outside: boolean;
  column: number;
  row: number;
  x: number;
  y: number;
}

export interface DiagramEdge {
  from: string;
  to: string;
  /** The actions that lead there, or the step of a screen that lives in `from`. */
  labels: string[];
  /** `inside`: `to` lives in `from` and no action leads there; `action` otherwise. */
  kind: 'inside' | 'action';
  changesData: boolean;
  stale: boolean;
}

export interface Diagram {
  nodes: DiagramNode[];
  edges: DiagramEdge[];
  width: number;
  height: number;
}

const actionKey = (label: string) => label.trim().toLowerCase();

/**
 * Where [shown] stand and what joins them: [all] is the whole map, read for the screens outside
 * [shown] that an action leads to. Columns go by the fewest steps from a screen that lives in no
 * other of [shown]; rows by the order the screens are met.
 */
export function layoutDiagram(shown: MapEntry[], all: MapEntry[]): Diagram {
  const inGroup = new Map(shown.map((e) => [e.slug, e]));
  const bySlug = new Map(all.map((e) => [e.slug, e]));
  const edges = new Map<string, DiagramEdge>();
  const edge = (from: string, to: string): DiagramEdge => {
    const key = `${from}\n${to}`;
    let found = edges.get(key);
    if (!found) {
      found = { from, to, labels: [], kind: 'inside', changesData: false, stale: false };
      edges.set(key, found);
    }
    return found;
  };
  for (const e of shown) {
    for (const a of e.actions) {
      if (!a.to || a.to === e.slug || !bySlug.has(a.to)) continue;
      const found = edge(e.slug, a.to);
      if (found.kind === 'inside') found.labels = [];
      found.kind = 'action';
      found.labels.push(a.changesData ? `${a.label} !` : a.label);
      found.changesData ||= a.changesData;
      found.stale ||= a.status === 'stale';
    }
  }
  for (const e of shown) {
    if (!e.parent || !inGroup.has(e.parent)) continue;
    const found = edge(e.parent, e.slug);
    if (found.kind === 'inside' && found.labels.length === 0 && e.step) found.labels.push(e.step);
  }
  // Columns: breadth first from the screens that live in no other screen shown.
  const next = new Map<string, string[]>();
  for (const e of edges.values()) next.set(e.from, [...(next.get(e.from) ?? []), e.to]);
  const column = new Map<string, number>();
  const order: string[] = [];
  const queue: string[] = [];
  const visit = (slug: string, at: number) => {
    if (column.has(slug)) return;
    column.set(slug, at);
    order.push(slug);
    queue.push(slug);
  };
  const walk = () => {
    while (queue.length > 0) {
      const slug = queue.shift()!;
      for (const to of next.get(slug) ?? []) visit(to, column.get(slug)! + 1);
    }
  };
  for (const e of shown) {
    if (!e.parent || !inGroup.has(e.parent)) visit(e.slug, 0);
    walk();
  }
  // A ring of screens that each live in another: start it somewhere.
  for (const e of shown) {
    visit(e.slug, 0);
    walk();
  }
  const rows = new Map<number, number>();
  const nodes: DiagramNode[] = order.map((slug) => {
    const e = bySlug.get(slug)!;
    const col = column.get(slug)!;
    const row = rows.get(col) ?? 0;
    rows.set(col, row + 1);
    return {
      slug,
      title: e.title,
      kind: e.kind,
      stale: e.status === 'stale',
      outside: !inGroup.has(slug),
      column: col,
      row,
      x: BOX.pad + col * (BOX.width + BOX.gapX),
      y: BOX.pad + row * (BOX.height + BOX.gapY),
    };
  });
  const columns = Math.max(1, ...nodes.map((n) => n.column + 1));
  const tallest = Math.max(1, ...rows.values());
  return {
    nodes,
    edges: [...edges.values()].filter((e) => column.has(e.from) && column.has(e.to)),
    width: BOX.pad * 2 + columns * BOX.width + (columns - 1) * BOX.gapX,
    height: BOX.pad * 2 + tallest * BOX.height + (tallest - 1) * BOX.gapY,
  };
}

/** The path of an arrow between two boxes, and where its label sits. */
export function edgePath(from: DiagramNode, to: DiagramNode): { d: string; labelX: number; labelY: number } {
  const midY = (n: DiagramNode) => n.y + BOX.height / 2;
  if (to.column > from.column) {
    const x1 = from.x + BOX.width;
    const x2 = to.x;
    const bend = Math.min(60, (x2 - x1) / 2);
    return {
      d: `M ${x1} ${midY(from)} C ${x1 + bend} ${midY(from)}, ${x2 - bend} ${midY(to)}, ${x2} ${midY(to)}`,
      labelX: (x1 + x2) / 2,
      labelY: (midY(from) + midY(to)) / 2,
    };
  }
  if (to.column === from.column) {
    // Down or up the same column: round the boxes' right side.
    const x = from.x + BOX.width;
    const out = 44;
    return {
      d: `M ${x} ${midY(from)} C ${x + out} ${midY(from)}, ${x + out} ${midY(to)}, ${x} ${midY(to)}`,
      labelX: x + out - 6,
      labelY: (midY(from) + midY(to)) / 2,
    };
  }
  // Back to an earlier column: under the boxes, from the left side to the right side.
  const x1 = from.x;
  const x2 = to.x + BOX.width;
  const dip = Math.max(midY(from), midY(to)) + BOX.height / 2 + BOX.gapY / 2;
  return {
    d: `M ${x1} ${midY(from)} C ${x1 - 40} ${dip}, ${x2 + 40} ${dip}, ${x2} ${midY(to)}`,
    labelX: (x1 + x2) / 2,
    labelY: dip - 6,
  };
}

const clip = (text: string, most: number) => (text.length > most ? `${text.slice(0, most - 1)}…` : text);

/** The steps of [flow] by screen (their numbers, from 1) and the arrows it takes. */
export function flowOnDiagram(flow: MapFlow | null, entries: MapEntry[]): { steps: Map<string, number[]>; taken: Set<string> } {
  const steps = new Map<string, number[]>();
  const taken = new Set<string>();
  if (!flow) return { steps, taken };
  const bySlug = new Map(entries.map((e) => [e.slug, e]));
  flow.steps.forEach((s, i) => {
    steps.set(s.entry, [...(steps.get(s.entry) ?? []), i + 1]);
    if (!s.action) return;
    const to = bySlug.get(s.entry)?.actions.find((a) => actionKey(a.label) === actionKey(s.action!))?.to;
    if (to) taken.add(`${s.entry}\n${to}`);
  });
  return { steps, taken };
}

/** What the diagram's marks mean, once under all of them. */
export function MapLegend() {
  return (
    <p className="small muted map-legend" data-testid="map.legend">
      <span>Box: a screen</span>
      <span>Arrow: an action</span>
      <span>
        <span className="map-key changes">Red, ending in !</span>: changes data
      </span>
      <span>
        <span className="map-key inside">Dashed</span>: lives inside
      </span>
    </p>
  );
}

export function MapDiagram({
  entries,
  all,
  flow,
  open,
  onOpen,
  testId,
}: {
  /** The screens drawn. */
  entries: MapEntry[];
  /** The whole map. */
  all: MapEntry[];
  /** The flow shown on it, if any. */
  flow: MapFlow | null;
  /** The entry open below it. */
  open: string | null;
  onOpen: (slug: string) => void;
  testId: string;
}) {
  const diagram = layoutDiagram(entries, all);
  const { steps, taken } = flowOnDiagram(flow, all);
  const byslug = new Map(diagram.nodes.map((n) => [n.slug, n]));
  const dimmed = flow != null;
  const marker = (name: string) => `${testId}.${name}`.replace(/[^a-zA-Z0-9_-]/g, '-');
  return (
    <div className="map-diagram" data-testid={testId}>
      <svg
        width={diagram.width}
        height={diagram.height + 16}
        viewBox={`0 0 ${diagram.width} ${diagram.height + 16}`}
        role="group"
        aria-label={`Diagram of ${entries.length} screen${entries.length === 1 ? '' : 's'} and the actions between them`}
      >
        <defs>
          {(['plain', 'changes', 'flow'] as const).map((tone) => (
            <marker
              key={tone}
              id={marker(tone)}
              className={`map-arrow ${tone}`}
              viewBox="0 0 10 10"
              refX="9"
              refY="5"
              markerWidth="7"
              markerHeight="7"
              orient="auto-start-reverse"
            >
              <path d="M 0 0 L 10 5 L 0 10 z" />
            </marker>
          ))}
        </defs>
        {diagram.edges.map((e) => {
          const from = byslug.get(e.from)!;
          const to = byslug.get(e.to)!;
          const path = edgePath(from, to);
          const onFlow = taken.has(`${e.from}\n${e.to}`);
          const tone = onFlow ? 'flow' : e.changesData ? 'changes' : 'plain';
          const label = e.labels.length > 2 ? `${e.labels.slice(0, 2).join(', ')} +${e.labels.length - 2}` : e.labels.join(', ');
          return (
            <g
              key={`${e.from}>${e.to}`}
              className={`map-edge ${e.kind}${e.changesData ? ' changes' : ''}${e.stale ? ' stale' : ''}${onFlow ? ' on-flow' : dimmed ? ' off-flow' : ''}`}
              data-testid={`${testId}.edge.${e.from}.${e.to}`}
            >
              <path d={path.d} markerEnd={e.kind === 'action' ? `url(#${marker(tone)})` : undefined} />
              {label && (
                <text x={path.labelX} y={path.labelY} textAnchor="middle" dominantBaseline="middle">
                  <title>{e.labels.join(', ')}</title>
                  {clip(label, 34)}
                </text>
              )}
            </g>
          );
        })}
        {diagram.nodes.map((n) => {
          const numbers = steps.get(n.slug);
          const state = [n.outside ? 'another part of the map' : null, n.stale ? 'stale' : null].filter(Boolean).join(', ');
          return (
            <g
              key={n.slug}
              className={`map-node${n.stale ? ' stale' : ''}${n.outside ? ' outside' : ''}${open === n.slug ? ' open' : ''}${numbers ? ' on-flow' : dimmed ? ' off-flow' : ''}`}
              transform={`translate(${n.x} ${n.y})`}
              role="button"
              tabIndex={0}
              aria-label={`${n.title}, ${screenKindLabel(n.kind).toLowerCase()}${state ? `, ${state}` : ''}${numbers ? `, step ${numbers.join(' and ')}` : ''}. Opens the entry.`}
              aria-pressed={open === n.slug}
              onClick={() => onOpen(n.slug)}
              onKeyDown={(ev) => {
                if (ev.key === 'Enter' || ev.key === ' ') {
                  ev.preventDefault();
                  onOpen(n.slug);
                }
              }}
              data-testid={`${testId}.node.${n.slug}`}
            >
              <title>{`${n.title} (${n.slug})`}</title>
              <rect width={BOX.width} height={BOX.height} rx={8} />
              <text className="map-node-title" x={12} y={19}>
                {clip(n.title, 23)}
              </text>
              <text className="map-node-kind" x={12} y={35}>
                {screenKindLabel(n.kind)}
                {n.stale ? ' · stale' : ''}
              </text>
              {numbers && (
                <g className="map-node-step" transform={`translate(${BOX.width - 4} -4)`}>
                  <rect x={-(numbers.join(',').length * 7 + 12)} y={-6} width={numbers.join(',').length * 7 + 12} height={18} rx={9} />
                  <text x={-(numbers.join(',').length * 7 + 12) / 2} y={3} textAnchor="middle" dominantBaseline="middle">
                    {numbers.join(',')}
                  </text>
                </g>
              )}
            </g>
          );
        })}
      </svg>
    </div>
  );
}
