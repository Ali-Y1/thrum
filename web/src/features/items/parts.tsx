// A split item's parts as rows and as a graph.

import { ChevronRight, FolderGit2, GitMerge, Hourglass, Layers, RefreshCw, Clock, History } from 'lucide-react';
import { Fragment, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import {
  isMerged,
  isRunning,
  outcomeLabel,
  waitingLabel,
  partEdges,
  partHolding,
  partTag,
  partTitle,
  stateLabel,
  workingJob,
  type PartLine,
} from '../../api/models';
import { pullRequestLabel } from '../../shared/lib/format';
import { OutcomeTag, StateTag, Tag, WaitingTag, stateTone, toneColor } from '../../shared/ui/common';
import { workingShort, workingText } from '../../shared/ui/working';

/** [text] with its first letter small, the rest as it is: `CI` stays in capitals. */
const lowerFirst = (text: string) => (text ? text[0].toLowerCase() + text.slice(1) : text);

/** What holds a part's build, as a sentence: `Waits for AC-1.1 to be merged`. */
export function partWaitsText(part: PartLine): string {
  const holding = partHolding(part);
  if (holding.length === 0) return 'Its build waits';
  return `Waits for ${holding
    .map((w) => (w.until === 'stack' ? `${w.key} to pass its build` : `${w.key} to be ${w.until}`))
    .join(', ')}`;
}

/** Separates a row's facts: `#318 · Review · waits for AC-6.1`. */
function Facts({ children, className = '' }: { children: ReactNode[]; className?: string }) {
  const shown = children.filter(Boolean);
  return (
    <span className={`facts ${className}`}>
      {shown.map((c, i) => (
        <Fragment key={i}>
          {i > 0 && <span aria-hidden> · </span>}
          {c}
        </Fragment>
      ))}
    </span>
  );
}

/**
 * One part of a split item as a row: a tag with its stack place and
 * repository (`1/2 api`), its own title (a leading `[api 1/2]` left out, the tag
 * says it), and its pull request, state and waits in words. [dense] on a board
 * card, where the card opens the item; otherwise the row opens the part
 * ([onOpen]) and its pull request opens. [siblings] are the item's parts, which
 * shorten the repository names they share.
 */
export function PartRow({
  part,
  siblings = [],
  dense = false,
  highlighted = false,
  onOpen,
}: {
  part: PartLine;
  siblings?: PartLine[];
  dense?: boolean;
  highlighted?: boolean;
  onOpen?: () => void;
}) {
  const prefix = dense ? 'card.part' : 'part';
  const k = part.key;
  const pr = part.pullRequest;
  const job = workingJob(part.jobs);
  const working = job != null || part.working;
  const title = partTitle(part);
  const tag = (
    <span className="part-tag" data-testid={`${prefix}.place.${k}`}>
      <Tag icon={dense ? undefined : Layers} tone="secondary" testId={`${prefix}.${k}.tag`}>
        {partTag(part, siblings)}
      </Tag>
    </span>
  );
  const state = (
    <span key="state" className="strong" style={{ color: toneColor(part.outcome == null ? stateTone(part.state) : 'outline') }} data-testid={`${prefix}.state.${k}`}>
      {part.outcome == null ? stateLabel(part.state) : outcomeLabel(part.outcome)}
    </span>
  );

  if (dense) {
    const holding = partHolding(part);
    return (
      <div className="part-row dense" data-testid={`${prefix}.${k}`}>
        <div className="part-row-head">
          {tag}
          <span className="small ellipsis part-title" title={title}>
            {title}
          </span>
        </div>
        <Facts className="small muted">
          {[
            pr && (
              <span key="pr" className="strong" data-testid={`${prefix}.pr.${k}`}>
                {pullRequestLabel(pr.url)}
              </span>
            ),
            state,
            part.blocked && (
              <span key="waits" style={{ color: 'var(--tertiary)' }} data-testid={`${prefix}.waits.${k}`}>
                {holding.length > 0 ? `waits for ${holding.map((w) => w.key).join(', ')}` : 'waits'}
              </span>
            ),
            part.behind && (
              <span key="behind" style={{ color: 'var(--error)' }} data-testid={`${prefix}.behind.${k}`}>
                behind
              </span>
            ),
            !working && part.waiting && waitingLabel(part.waiting, part.needsYou) && (
              <span
                key="waiting"
                style={{ color: part.needsYou ? 'var(--primary)' : undefined }}
                data-testid={`${prefix}.waiting.${k}`}
              >
                {lowerFirst(waitingLabel(part.waiting, part.needsYou) ?? '')}
              </span>
            ),
            working && (
              <span key="working" style={{ color: 'var(--primary)' }} data-testid={`${prefix}.working.${k}`}>
                {job == null ? 'a station works on it' : workingShort(job)}
              </span>
            ),
          ]}
        </Facts>
      </div>
    );
  }
  const markers = [
    part.blocked && (
      <Tag key="waits" tone="tertiary" icon={Hourglass} testId={`${prefix}.waits.${k}`}>
        {partWaitsText(part)}
      </Tag>
    ),
    !working && part.waiting && (
      <span key="waiting" data-testid={`${prefix}.waiting.${k}`}>
        <WaitingTag waiting={part.waiting} needsYou={part.needsYou} />
      </span>
    ),
    part.behind && (
      <Tag key="behind" tone="error" icon={History} testId={`${prefix}.behind.${k}`}>
        Behind: the part below it got new commits; its next build merges them in
      </Tag>
    ),
    working && (
      <Tag
        key="working"
        tone="primary"
        icon={job == null || isRunning(job) ? RefreshCw : Clock}
        testId={`${prefix}.working.${k}`}
      >
        {job == null ? 'A station works on it' : workingText(job)}
      </Tag>
    ),
  ].filter(Boolean);
  const where = [part.branch && `on ${part.branch}`, part.base && `builds on ${part.base}`].filter(Boolean).join(' · ');
  const body = (
    <>
      <div className="part-row-body">
        <div className="part-row-head">
          {tag}
          <span className="mono muted small strong">{k}</span>
          <span className="spacer" />
          <Facts className="small">
            {[
              pr && (
                <a
                  key="pr"
                  href={pr.url}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="strong"
                  onClick={(e) => e.stopPropagation()}
                  data-testid={`${prefix}.pr.${k}`}
                >
                  <GitMerge size={13} aria-hidden /> {pullRequestLabel(pr.url)}
                </a>
              ),
              state,
            ]}
          </Facts>
        </div>
        <div>{title}</div>
        {(markers.length > 0 || where) && (
          <div className="wrap">
            {markers}
            {where && (
              <span className="mono muted small" data-testid={`${prefix}.branch.${k}`}>
                {where}
              </span>
            )}
          </div>
        )}
      </div>
      {onOpen && <ChevronRight size={20} aria-hidden />}
    </>
  );
  const className = `card part-row${highlighted ? ' highlighted' : ''}`;
  return onOpen ? (
    <div
      role="button"
      tabIndex={0}
      className={`${className} clickable`}
      onClick={onOpen}
      onKeyDown={(e) => {
        if (e.key === 'Enter') onOpen();
      }}
      data-testid={`${prefix}.${k}`}
    >
      {body}
    </div>
  ) : (
    <div className={className} data-testid={`${prefix}.${k}`}>
      {body}
    </div>
  );
}

/**
 * Where each part sits in the graph: its layer is the longest chain of
 * parts it waits for (a part that waits for none is in layer 0), and its row is its
 * place in the layer, by number. A link to a part that is not in [parts], or a
 * circle, counts as none.
 */
export function layoutParts(parts: PartLine[]): Map<string, [number, number]> {
  const byKey = new Map(parts.map((p) => [p.key, p]));
  const layer = new Map<string, number>();
  const depth = (key: string, path: Set<string>): number => {
    const known = layer.get(key);
    if (known != null) return known;
    if (path.has(key)) return 0;
    path.add(key);
    let d = 0;
    const part = byKey.get(key);
    for (const w of part ? partEdges(part) : []) {
      if (byKey.has(w.key)) d = Math.max(d, depth(w.key, path) + 1);
    }
    path.delete(key);
    layer.set(key, d);
    return d;
  };
  for (const p of parts) depth(p.key, new Set());
  const ordered = [...parts].sort((a, b) => a.number - b.number);
  const rows = new Map<number, number>();
  const places = new Map<string, [number, number]>();
  for (const p of ordered) {
    const l = layer.get(p.key)!;
    const r = rows.has(l) ? rows.get(l)! + 1 : 0;
    rows.set(l, r);
    places.set(p.key, [l, r]);
  }
  return places;
}

const nodeWidth = 200;
const nodeHeight = 104;
const gapAcross = 56;
const gapAlong = 16;
/** Below this width the graph runs top to bottom. */
const narrow = 600;

interface Point {
  x: number;
  y: number;
}

/**
 * The parts as a graph: one card per part, an arrow from a part to each part that
 * waits for it, solid for a merge, dashed for a stack. Left to right on
 * a wide screen, top to bottom on a narrow one; it scrolls sideways when wider than
 * the screen. An epic's members have their own order view (epics.tsx).
 */
export function PartsGraph({
  parts,
  onOpen,
  highlight,
  testId = 'parts.graph',
}: {
  parts: PartLine[];
  onOpen: (key: string) => void;
  highlight?: string | null;
  testId?: string;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(800);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    setWidth(el.clientWidth || 800);
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const vertical = width < narrow;
  const places = layoutParts(parts);
  const at = (key: string): Point => {
    const [l, r] = places.get(key)!;
    return vertical
      ? { x: r * (nodeWidth + gapAlong), y: l * (nodeHeight + gapAcross) }
      : { x: l * (nodeWidth + gapAcross), y: r * (nodeHeight + gapAlong) };
  };
  let w = 0;
  let h = 0;
  for (const p of parts) {
    const o = at(p.key);
    w = Math.max(w, o.x + nodeWidth);
    h = Math.max(h, o.y + nodeHeight);
  }
  const merged = new Set(parts.filter(isMerged).map((p) => p.key));
  const edges = parts.flatMap((p) =>
    partEdges(p)
      .filter((e) => places.has(e.key))
      .map((e) => {
        const from = at(e.key);
        const to = at(p.key);
        return {
          key: `${e.key}>${p.key}`,
          from: vertical ? { x: from.x + nodeWidth / 2, y: from.y + nodeHeight } : { x: from.x + nodeWidth, y: from.y + nodeHeight / 2 },
          to: vertical ? { x: to.x + nodeWidth / 2, y: to.y } : { x: to.x, y: to.y + nodeHeight / 2 },
          met: e.reached || merged.has(e.key),
          stack: e.until === 'stack',
          until: e.until,
        };
      }),
  );
  return (
    <div ref={box} className="parts-graph-box">
      <div className="parts-graph-scroll" data-testid={vertical ? `${testId}.vertical` : `${testId}.across`}>
        <div className="parts-graph" style={{ width: w, height: h }} data-testid={testId}>
          <svg width={w} height={h} className="parts-graph-edges" aria-hidden>
            {edges.map((e) => {
              const bend = vertical ? { x: 0, y: (e.to.y - e.from.y) / 2 } : { x: (e.to.x - e.from.x) / 2, y: 0 };
              const d =
                `M ${e.from.x} ${e.from.y} C ${e.from.x + bend.x} ${e.from.y + bend.y}, ` +
                `${e.to.x - bend.x} ${e.to.y - bend.y}, ${e.to.x} ${e.to.y}`;
              const head = 8;
              const back = vertical ? { x: 0, y: -head } : { x: -head, y: 0 };
              const side = vertical ? { x: head / 2, y: 0 } : { x: 0, y: head / 2 };
              const arrow =
                `M ${e.to.x} ${e.to.y} L ${e.to.x + back.x + side.x} ${e.to.y + back.y + side.y} ` +
                `L ${e.to.x + back.x - side.x} ${e.to.y + back.y - side.y} Z`;
              const color = e.met ? 'var(--primary)' : 'var(--tertiary)';
              return (
                <g key={e.key} data-testid={`edge.${e.key}`} data-met={e.met} data-stack={e.stack} data-until={e.until}>
                  <path d={d} fill="none" stroke={color} strokeWidth={2} strokeDasharray={e.stack ? '6 4' : undefined} />
                  <path d={arrow} fill={color} />
                </g>
              );
            })}
          </svg>
          {parts.map((p) => {
            const o = at(p.key);
            return (
              <GraphNode
                key={p.key}
                part={p}
                highlighted={p.key === highlight}
                siblings={parts}
                onOpen={() => onOpen(p.key)}
                style={{ left: o.x, top: o.y, width: nodeWidth, height: nodeHeight }}
              />
            );
          })}
        </div>
      </div>
      <p className="muted small" data-testid={`${testId}.legend`}>
        {edges.some((e) => e.stack)
          ? 'A solid arrow runs from a part to one that waits for it to be merged; a dashed one to a part that builds on its branch (a stack).'
          : 'An arrow runs from a part to the one that waits for it to be merged.'}
      </p>
    </div>
  );
}

function GraphNode({
  part,
  highlighted,
  siblings,
  onOpen,
  style,
}: {
  part: PartLine;
  highlighted: boolean;
  siblings: PartLine[];
  onOpen: () => void;
  style: CSSProperties;
}) {
  const job = workingJob(part.jobs);
  return (
    <button
      type="button"
      className={`card graph-node${highlighted ? ' highlighted' : ''}`}
      style={style}
      onClick={onOpen}
      data-testid={`graph.node.${part.key}`}
    >
      <span className="graph-node-head">
        <span className="avatar small">{part.number}</span>
        <span className="mono muted small strong ellipsis">{part.key}</span>
        {part.outcome ? <OutcomeTag outcome={part.outcome} /> : <StateTag state={part.state} />}
      </span>
      <span className="graph-node-title" title={partTitle(part)}>
        {partTitle(part)}
      </span>
      <span className="graph-node-foot muted small">
        <FolderGit2 size={14} aria-hidden />
        <span className="ellipsis">{partTag(part, siblings)}</span>
        {part.blocked && (
          <span title="Its build waits" style={{ color: 'var(--tertiary)' }} data-testid={`graph.waits.${part.key}`}>
            <Hourglass size={16} aria-label="Its build waits" />
          </span>
        )}
        {(part.working || job != null) && (
          <span
            className={`pulse${job != null && !isRunning(job) ? ' still' : ''}`}
            title="A station works on it"
            data-testid={`graph.working.${part.key}`}
          />
        )}
      </span>
    </button>
  );
}
