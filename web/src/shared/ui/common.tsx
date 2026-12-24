// Small shared pieces.

import {
  ChevronDown,
  Ban,
  Bug,
  CircleAlert,
  CircleCheck,
  CircleDashed,
  CirclePlay,
  ClipboardCheck,
  ExternalLink,
  Folder,
  GitCommitHorizontal,
  GitMerge,
  Hand,
  Hourglass,
  Link as LinkIcon,
  MessageCircle,
  Sparkles,
  SquareCheck,
  Tag as TagIcon,
  Target,
  UserCheck,
  type LucideIcon,
} from 'lucide-react';
import { useEffect, useRef, useState, useSyncExternalStore, type CSSProperties, type ReactNode } from 'react';
import Markdown from 'react-markdown';
import remarkGfm from 'remark-gfm';
import {
  barSegments,
  epicClosed,
  epicSlot,
  epicStateLabel,
  humanize,
  outcomeLabel,
  stateLabel,
  verdictLabel,
  waitingLabel,
  type EpicProgress,
  type Link,
  type Project,
  type Waiting,
} from '../../api/models';
import { ErrorBody, useSession } from '../providers';

// ---- Tones ---------------------------------------------------------------------

/** The colour tokens of styles.css a tag or a mark takes. */
export type Tone =
  | 'muted'
  | 'primary'
  | 'secondary'
  | 'tertiary'
  | 'error'
  | 'outline'
  | `state-${string}`
  | `verdict-${string}`
  | `epic-${number}`;

const knownStates = new Set([
  'plan', 'spec', 'build', 'review', 'test', 'ship', 'close',
  'submitted', 'needs_info', 'validated', 'accepted', 'specified', 'in_progress',
  'in_review', 'on_stage', 'verified', 'failed', 'released',
]);

export const stateTone = (state: string): Tone => (knownStates.has(state) ? `state-${state}` : 'outline');

export const verdictTone = (verdict: string): Tone =>
  ['pass', 'fail', 'needs_human', 'error'].includes(verdict) ? `verdict-${verdict}` : 'outline';

/** An epic's colour: its slot's token, which flips with the theme. */
export const epicTone = (key: string): Tone => `epic-${epicSlot(key)}`;

/** The CSS colour of a tone, for marks drawn outside a tag. */
export const toneColor = (tone: Tone): string => `var(--${tone})`;

// ---- Tags -----------------------------------------------------------------------

/** A small rounded label in one colour; [filled] for a solid one (warnings). */
export function Tag({
  children,
  tone = 'muted',
  icon: Icon,
  filled = false,
  title,
  testId,
}: {
  children: ReactNode;
  tone?: Tone;
  icon?: LucideIcon;
  filled?: boolean;
  title?: string;
  testId?: string;
}) {
  return (
    <span
      className={`tag${filled ? ' filled' : ''}`}
      style={{ '--tone': toneColor(tone) } as CSSProperties}
      title={title}
      data-testid={testId}
    >
      {Icon && <Icon size={13} aria-hidden />}
      <span className="tag-text">{children}</span>
    </span>
  );
}

export const StateTag = ({ state }: { state: string }) => (
  <Tag tone={stateTone(state)}>{stateLabel(state)}</Tag>
);

/**
 * What an item waits for in its column; nothing for `blocked`. In colour when it
 * waits for the reader ([needsYou]); otherwise a quiet tag saying who it waits for.
 */
export function WaitingTag({ waiting, needsYou }: { waiting: Waiting; needsYou: boolean }) {
  const label = waitingLabel(waiting, needsYou);
  if (label == null) return null;
  if (!needsYou) {
    return (
      <Tag icon={Hourglass} title="It waits for someone else">
        {label}
      </Tag>
    );
  }
  switch (waiting.kind) {
    case 'held':
      return (
        <Tag tone="error" icon={Hand} filled>
          {label}
        </Tag>
      );
    case 'approval':
      return (
        <Tag tone="primary" icon={UserCheck}>
          {label}
        </Tag>
      );
    case 'reporter':
      return (
        <Tag tone="tertiary" icon={MessageCircle}>
          {label}
        </Tag>
      );
    case 'merge':
      // CI failed again on its head after the board's rerun: look before merging.
      return (
        <Tag tone={waiting.ciFailed?.length ? 'error' : 'primary'} icon={GitMerge}>
          {label}
        </Tag>
      );
    default:
      return (
        <Tag tone="secondary" icon={ClipboardCheck}>
          {label}
        </Tag>
      );
  }
}

/** How a closed item ended: "Done" or "Won't do". */
export function OutcomeTag({ outcome }: { outcome: string }) {
  const done = outcome === 'done';
  return (
    <Tag tone={done ? 'verdict-pass' : 'outline'} icon={done ? CircleCheck : Ban}>
      {outcomeLabel(outcome)}
    </Tag>
  );
}

/** An epic's own state: open, done or won't do; not a column. */
export function EpicStateTag({ state }: { state: string }) {
  if (state === 'done') {
    return (
      <Tag tone="verdict-pass" icon={CircleCheck}>
        {epicStateLabel(state)}
      </Tag>
    );
  }
  if (state === 'wont_do') {
    return (
      <Tag tone="outline" icon={Ban}>
        {epicStateLabel(state)}
      </Tag>
    );
  }
  return (
    <Tag tone="primary" icon={CircleDashed}>
      {epicStateLabel(state)}
    </Tag>
  );
}

/**
 * An epic's members as one stacked bar: a segment per column in its colour and one
 * for the closed members, furthest first; each segment names its count.
 */
export function EpicBar({ progress: p, testId, thick = false }: { progress: EpicProgress; testId?: string; thick?: boolean }) {
  const segments = barSegments(p);
  const share = (n: number) => (p.total === 0 ? 0 : (n * 100) / p.total);
  const text = segments.length === 0 ? 'No members' : segments.map((s) => `${s.count} ${s.label}`).join(', ');
  return (
    <div
      className={`epic-bar${thick ? ' thick' : ''}`}
      role="progressbar"
      aria-label={`Members: ${text}`}
      aria-valuemin={0}
      aria-valuemax={p.total}
      aria-valuenow={epicClosed(p)}
      title={text}
      data-testid={testId}
    >
      {segments.map((s) => (
        <span
          key={s.key}
          className="epic-bar-segment"
          style={{ width: `${share(s.count)}%`, background: toneColor(s.tone as Tone) }}
          data-segment={s.key}
          data-count={s.count}
        />
      ))}
    </div>
  );
}

/** The bar's key: a swatch, a count and its column for each segment. */
export function EpicBarLegend({ progress, testId }: { progress: EpicProgress; testId?: string }) {
  return (
    <div className="epic-bar-legend small muted" data-testid={testId}>
      {barSegments(progress).map((s) => (
        <span key={s.key} className="epic-bar-key">
          <span className="swatch" style={{ background: toneColor(s.tone as Tone) }} />
          {s.count} {s.label}
        </span>
      ))}
    </div>
  );
}

export const VerdictTag = ({ verdict }: { verdict: string }) => (
  <Tag tone={verdictTone(verdict)} filled>
    {verdictLabel(verdict)}
  </Tag>
);

export function kindIcon(kind: string): LucideIcon {
  switch (kind) {
    case 'bug':
      return Bug;
    case 'feature':
      return Sparkles;
    case 'task':
      return SquareCheck;
    case 'epic':
      return Target;
    default:
      return TagIcon;
  }
}

/** An icon and a short text in the muted colour: `🐞 Bug`. */
export function Meta({ icon: Icon, children, testId }: { icon: LucideIcon; children: ReactNode; testId?: string }) {
  return (
    <span className="meta" data-testid={testId}>
      <Icon size={14} aria-hidden />
      <span>{children}</span>
    </span>
  );
}

// ---- Layout ----------------------------------------------------------------------

/** A titled block on a detail page. */
export function Section({
  title,
  trailing,
  children,
  testId,
}: {
  title: string;
  trailing?: ReactNode;
  children: ReactNode;
  testId?: string;
}) {
  return (
    <section className="section" data-testid={testId}>
      <div className="section-head">
        <h3>{title}</h3>
        {trailing}
      </div>
      {children}
    </section>
  );
}

/**
 * A bordered block with a header strip: on a detail page it says where one thing ends and the
 * next begins. [tone] `attention` marks what waits for the reader.
 */
export function Panel({
  title,
  icon: Icon,
  count,
  trailing,
  tone,
  flush,
  children,
  testId,
}: {
  title: string;
  icon?: LucideIcon;
  count?: number;
  trailing?: ReactNode;
  tone?: 'attention';
  /** The body has its own rows, up to the border. */
  flush?: boolean;
  children: ReactNode;
  testId?: string;
}) {
  return (
    <section className={`panel${tone ? ` ${tone}` : ''}`} data-testid={testId}>
      <div className="panel-head">
        {Icon && <Icon size={15} aria-hidden />}
        <h3>{title}</h3>
        {count != null && <span className="panel-count">{count}</span>}
        {trailing && <div className="panel-trailing">{trailing}</div>}
      </div>
      <div className={`panel-body${flush ? ' flush' : ''}`}>{children}</div>
    </section>
  );
}

export interface TabEntry {
  id: string;
  label: string;
  icon?: LucideIcon;
  count?: number;
  /** The count is something that waits for the reader. */
  alert?: boolean;
}

/**
 * A row of tabs, for what is read one at a time. The arrow keys move between them. The caller
 * keeps every panel mounted (with `hidden`), so a draft survives changing tabs.
 */
export function Tabs({
  tabs,
  active,
  onSelect,
  label,
  idPrefix,
  testId,
}: {
  tabs: TabEntry[];
  active: string;
  onSelect: (id: string) => void;
  label: string;
  idPrefix: string;
  testId: string;
}) {
  const bar = useRef<HTMLDivElement>(null);
  const select = (id: string) => {
    onSelect(id);
    // Stuck under the top bar, a shorter tab must not throw the page back up past its start.
    const stuck = bar.current != null && bar.current.getBoundingClientRect().top <= tabsStickTop;
    if (stuck) bar.current?.parentElement?.scrollIntoView?.({ block: 'start' });
  };
  const step = (from: string, by: number) => {
    const at = tabs.findIndex((t) => t.id === from);
    const next = tabs[(at + by + tabs.length) % tabs.length];
    select(next.id);
    bar.current?.querySelector<HTMLElement>(`[data-tab="${next.id}"]`)?.focus();
  };
  return (
    <div className="tabs" role="tablist" aria-label={label} ref={bar}>
      {tabs.map(({ id, label: name, icon: Icon, count, alert }) => (
        <button
          key={id}
          type="button"
          role="tab"
          id={`${idPrefix}-tab-${id}`}
          aria-selected={id === active}
          aria-controls={`${idPrefix}-panel-${id}`}
          tabIndex={id === active ? 0 : -1}
          className={`tab${id === active ? ' active' : ''}`}
          data-tab={id}
          data-testid={`${testId}.${id}`}
          onClick={() => select(id)}
          onKeyDown={(e) => {
            if (e.key === 'ArrowRight') step(id, 1);
            if (e.key === 'ArrowLeft') step(id, -1);
          }}
        >
          {Icon && <Icon size={15} aria-hidden />}
          <span>{name}</span>
          {count != null && count > 0 && <span className={`tab-count${alert ? ' alert' : ''}`}>{count}</span>}
        </button>
      ))}
    </div>
  );
}

/** The top bar's height: where the tabs stick. As `.tabs` in styles.css. */
const tabsStickTop = 60;

/** One tab's content; it stays mounted while another shows. */
export function TabPanel({
  id,
  active,
  idPrefix,
  children,
}: {
  id: string;
  active: string;
  idPrefix: string;
  children: ReactNode;
}) {
  return (
    <div
      role="tabpanel"
      id={`${idPrefix}-panel-${id}`}
      aria-labelledby={`${idPrefix}-tab-${id}`}
      className="tab-panel"
      hidden={id !== active}
    >
      {children}
    </div>
  );
}

/** Long text cut to [max] pixels, with a button that shows the rest; short text as it is. */
export function Clamp({ max = 420, children }: { max?: number; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const [long, setLong] = useState(false);
  const inner = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = inner.current;
    if (el == null || typeof ResizeObserver === 'undefined') return;
    const measure = () => setLong(el.scrollHeight > max + 80);
    measure();
    // A hidden tab has no height until it shows.
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [max]);
  const cut = long && !open;
  return (
    <div className="clamp">
      <div className={cut ? 'clamp-body cut' : 'clamp-body'} style={cut ? { maxHeight: max } : undefined}>
        <div ref={inner}>{children}</div>
      </div>
      {long && (
        <button type="button" className="btn text compact" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
          {open ? 'Show less' : 'Show all'}
        </button>
      )}
    </div>
  );
}

/**
 * Text or detail kept out of the way until asked for. It stays mounted, and opens with a
 * height animation. [plain] is a quiet line, for what a page explains about itself.
 */
export function Fold({
  label,
  icon: Icon,
  count,
  plain,
  children,
  testId,
}: {
  label: string;
  icon?: LucideIcon;
  count?: number;
  plain?: boolean;
  children: ReactNode;
  testId?: string;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className={`fold-box${plain ? ' plain' : ''}${open ? ' open' : ''}`} data-testid={testId}>
      <button type="button" className="fold-head" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        {Icon && <Icon size={15} aria-hidden />}
        <span>{label}</span>
        {count != null && <span className="panel-count">{count}</span>}
        <ChevronDown className="fold-chevron" size={16} aria-hidden />
      </button>
      <div className="fold">
        <div className="fold-inner">
          <div className="fold-body">{children}</div>
        </div>
      </div>
    </div>
  );
}

/** A figure with its name, and how much of a limit it has used. */
export function Stat({
  label,
  value,
  used,
  testId,
}: {
  label: string;
  value: ReactNode;
  /** From 0 to 1. */
  used?: number;
  testId?: string;
}) {
  return (
    <div className="stat" data-testid={testId}>
      <span className="stat-label">{label}</span>
      <span className="stat-value">{value}</span>
      {used != null && (
        <span className="stat-meter">
          <span style={{ width: `${Math.min(used, 1) * 100}%` }} />
        </span>
      )}
    </div>
  );
}

/** Whether [query] holds; true where the browser cannot say. */
export function useMedia(query: string): boolean {
  return useSyncExternalStore(
    (changed) => {
      if (typeof window.matchMedia !== 'function') return () => {};
      const list = window.matchMedia(query);
      list.addEventListener('change', changed);
      return () => list.removeEventListener('change', changed);
    },
    () => (typeof window.matchMedia === 'function' ? window.matchMedia(query).matches : true),
  );
}

/** Max width for forms and detail pages on wide screens. */
export const Readable = ({ children, width = 860 }: { children: ReactNode; width?: number }) => (
  <div className="readable" style={{ maxWidth: width }}>
    {children}
  </div>
);

export const Spinner = ({ size = 20 }: { size?: number }) => (
  <span className="spinner" style={{ width: size, height: size }} role="progressbar" aria-label="Loading" />
);

export const Centered = ({ children }: { children: ReactNode }) => <div className="centered">{children}</div>;

/** A thin bar while something loads again. */
export const ProgressBar = () => <div className="progress-bar" role="progressbar" aria-label="Loading" />;

/** An icon, a title and a sentence, centred: what an empty page or column says. */
export function EmptyState({
  icon: Icon,
  title,
  text,
  testId,
}: {
  icon: LucideIcon;
  title: string;
  text?: string;
  testId?: string;
}) {
  return (
    <div className="empty-state" data-testid={testId}>
      <Icon size={40} aria-hidden />
      <h3>{title}</h3>
      {text && <p>{text}</p>}
    </div>
  );
}

/** A load failed: what the server said, and a retry button. */
export function ErrorPanel({ error, onRetry }: { error: unknown; onRetry?: () => void }) {
  return (
    <div className="error-panel">
      <CircleAlert className="error-icon" aria-hidden />
      <ErrorBody error={error} />
      {onRetry && (
        <button className="btn outlined" onClick={onRetry}>
          Retry
        </button>
      )}
    </div>
  );
}

/**
 * A query's state: a spinner, the error, or the data (kept while a reload runs,
 * with a thin bar on top).
 */
export function QueryView<T>({
  query,
  children,
}: {
  query: { data: T | undefined; error: unknown; isFetching: boolean; refetch: () => unknown };
  children: (data: T) => ReactNode;
}) {
  if (query.data === undefined) {
    if (query.error != null && !query.isFetching) {
      return <ErrorPanel error={query.error} onRetry={() => void query.refetch()} />;
    }
    return (
      <Centered>
        <Spinner size={32} />
      </Centered>
    );
  }
  return (
    <div className="query-view">
      {query.isFetching && <ProgressBar />}
      {children(query.data)}
    </div>
  );
}

/**
 * A page's title with the org and the space the user looks at under it
 * ("acme · Test space"), so it is always in view.
 */
export function PageTitle({ title }: { title: string }) {
  const session = useSession();
  const space = session.space;
  const where = [
    session.org?.name,
    session.isStaff ? (space?.name ?? 'Every space') : space?.name,
  ]
    .filter(Boolean)
    .join(' · ');
  return (
    <div className="page-title">
      <h1>{title}</h1>
      {where && <div className="page-where" data-testid="page-where">{where}</div>}
    </div>
  );
}

/** The bar on top of a page: an optional leading control, the title, and actions. */
export function TopBar({
  leading,
  title,
  actions,
  busy,
}: {
  leading?: ReactNode;
  title: ReactNode;
  actions?: ReactNode;
  busy?: boolean;
}) {
  return (
    <header className="top-bar">
      {leading}
      <div className="top-bar-title">{title}</div>
      <div className="top-bar-actions">{actions}</div>
      {busy && <ProgressBar />}
    </header>
  );
}

/** An icon button with its name as a tooltip. */
export function IconButton({
  icon: Icon,
  label,
  onClick,
  disabled,
  testId,
  size = 20,
}: {
  icon: LucideIcon;
  label: string;
  onClick?: () => void;
  disabled?: boolean;
  testId?: string;
  size?: number;
}) {
  return (
    <button
      type="button"
      className="icon-btn"
      title={label}
      aria-label={label}
      onClick={onClick}
      disabled={disabled}
      data-testid={testId}
    >
      <Icon size={size} aria-hidden />
    </button>
  );
}

/** "All projects" and one chip per project: the board's and the insights' project filter. */
export function ProjectChips({
  projects,
  selected,
  onSelect,
}: {
  projects: Project[];
  selected: string | null;
  onSelect: (slug: string | null) => void;
}) {
  return (
    <>
      <Chip selected={selected == null} onClick={() => onSelect(null)} testId="filter.project.all">
        <Folder size={16} aria-hidden /> All projects
      </Chip>
      {projects.map((p) => (
        <Chip key={p.slug} selected={selected === p.slug} onClick={() => onSelect(p.slug)} testId={`filter.project.${p.slug}`}>
          {p.name}
        </Chip>
      ))}
    </>
  );
}

export function Chip({
  selected,
  onClick,
  children,
  testId,
}: {
  selected: boolean;
  onClick: () => void;
  children: ReactNode;
  testId?: string;
}) {
  return (
    <button
      type="button"
      className={`chip${selected ? ' selected' : ''}`}
      aria-pressed={selected}
      onClick={onClick}
      data-testid={testId}
    >
      {children}
    </button>
  );
}

/** Choices side by side, one selected. */
export function Segmented<T extends string | number>({
  options,
  value,
  onChange,
  testId,
}: {
  options: { value: T; label: ReactNode; testId?: string }[];
  value: T;
  onChange: (value: T) => void;
  testId?: string;
}) {
  return (
    <div className="segmented" role="radiogroup" data-testid={testId}>
      {options.map((o) => (
        <button
          key={String(o.value)}
          type="button"
          role="radio"
          aria-checked={o.value === value}
          className={o.value === value ? 'selected' : ''}
          onClick={() => onChange(o.value)}
          data-testid={o.testId}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

// ---- Links and Markdown -----------------------------------------------------------

export function linkIcon(kind: string): LucideIcon {
  switch (kind) {
    case 'pull_request':
      return GitMerge;
    case 'commit':
      return GitCommitHorizontal;
    case 'run':
      return CirclePlay;
    case 'release':
      return TagIcon;
    case 'item':
      return LinkIcon;
    default:
      return ExternalLink;
  }
}

/** Draws an icon chosen at render time. */
export const IconOf = ({ icon: Icon, size }: { icon: LucideIcon; size: number }) => <Icon size={size} aria-hidden />;

/** A link with its kind's icon, opening in a new tab. */
export function LinkRow({ link }: { link: Link }) {
  return (
    <a className="link-row" href={link.url} target="_blank" rel="noopener noreferrer">
      <IconOf icon={linkIcon(link.kind)} size={20} />
      <span className="link-row-text">
        <span>{link.title || link.url}</span>
        <span className="muted small ellipsis">
          {humanize(link.kind)} · {link.url}
        </span>
      </span>
    </a>
  );
}

/** A Markdown tree's node, as far as the item-key plugin reads it. */
type MdNode = { type: string; value?: string; url?: string; children?: MdNode[] };

const escapeRegExp = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/** `AC-12` and `AC-12.3` of org [orgKey], as words: not `XAC-12`, not inside `AC-12a`. */
export const itemKeyPattern = (orgKey: string): RegExp =>
  new RegExp(`(?<![\\w-])${escapeRegExp(orgKey)}-\\d+(?:\\.\\d+)*(?![\\w-])`, 'g');

/**
 * A remark plugin: item keys of [orgKey] in plain text become links to the item's page. Code,
 * and text already inside a link, are left alone.
 */
export function remarkItemKeys(orgKey: string) {
  return () => (tree: MdNode) => {
    const walk = (node: MdNode) => {
      const children = node.children;
      if (!children || node.type === 'link' || node.type === 'linkReference') return;
      const next: MdNode[] = [];
      for (const child of children) {
        if (child.type !== 'text' || !child.value) {
          walk(child);
          next.push(child);
          continue;
        }
        const text = child.value;
        let at = 0;
        for (const m of text.matchAll(itemKeyPattern(orgKey))) {
          const start = m.index;
          if (start > at) next.push({ type: 'text', value: text.slice(at, start) });
          next.push({ type: 'link', url: `#/items/${encodeURIComponent(m[0])}`, children: [{ type: 'text', value: m[0] }] });
          at = start + m[0].length;
        }
        if (at < text.length) next.push({ type: 'text', value: text.slice(at) });
      }
      node.children = next;
    };
    walk(tree);
  };
}

/**
 * Renders Markdown (item bodies, messages, artifact bodies); raw HTML is not rendered. With
 * [orgKey], that org's item keys link to their page.
 */
export function MarkdownText({ text, orgKey }: { text: string; orgKey?: string | null }) {
  return (
    <div className="markdown">
      <Markdown
        remarkPlugins={orgKey ? [remarkGfm, remarkItemKeys(orgKey)] : [remarkGfm]}
        components={{
          a: ({ href, children }) =>
            href?.startsWith('#/') ? (
              <a href={href}>{children}</a>
            ) : (
              <a href={href} target="_blank" rel="noopener noreferrer">
                {children}
              </a>
            ),
        }}
      >
        {text}
      </Markdown>
    </div>
  );
}
