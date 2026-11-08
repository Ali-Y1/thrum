// Everyone starts on a board with one column per state, and may switch to a list with
// a state filter. Staff see every item ("Items"); reporters and testers see their
// space's ("My issues"), read-only like the rest of their app: a card only opens its
// item. Both narrow to one project when the org has more than one. Epics (a reporter's of their space) sit in a lane
// above the columns (first in the list). Each reader chooses per epic: its members
// stand in their columns, tagged with the epic (the default), or are rows of its card only. The
// epic picker shows one epic's members, or only the items in no epic; it filters the list held
// and lives in the address (`?epic=SB-25`, `?epic=none`). "Needs you" keeps only what
// the board says waits for the reader, an epic for its members that do.
// Staff see each card's priority and labels: the board lists urgent first, and a
// label on a card narrows the board to that label. Above the board: a search over
// the key, title and body, the sort, and filters by kind, and for staff by priority and labels;
// all of it lives in the address, so a filtered board can be shared as a link. A priority is
// marked as Jira marks it: an arrow in its colour on every staff card.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ArrowDownUp,
  ArrowLeft,
  Building,
  Hand,
  Hourglass,
  Inbox,
  LayoutGrid,
  List,
  Folder,
  MessageCircleQuestionMark,
  Plus,
  RefreshCw,
  Search,
  Split,
  Tag as TagIcon,
  Target,
  X,
} from 'lucide-react';
import { useEffect, useRef, useState, type CSSProperties } from 'react';
import { useNavigate, useSearchParams } from 'react-router-dom';
import {
  boardShown,
  epicFilter,
  humanize,
  isEpic,
  lifecycleStates,
  partsMerged,
  priorities,
  stateLabel,
  waitingFor,
  workingJob,
  type EpicGroup,
  type EpicRef,
  type ItemSummary,
} from '../../api/models';
import { AccountMenu } from '../account/account';
import {
  Chip,
  EmptyState,
  IconButton,
  kindIcon,
  Meta,
  OutcomeTag,
  PageTitle,
  QueryView,
  Readable,
  StateTag,
  Tag,
  TopBar,
  WaitingTag,
  epicTone,
  stateTone,
  toneColor,
} from '../../shared/ui/common';
import { EpicCard, EpicsLane } from '../epics/epics';
import { EpicPicker, type EpicChoice } from '../epics/epic-picker';
import { PartRow } from './parts';
import { projectShown, useProjects, useSession, useShowError } from '../../shared/providers';
import { useOrgChanges } from '../../shared/ui/watch';
import { WorkingLight, WorkingLine } from '../../shared/ui/working';

export function ItemsView() {
  const session = useSession();
  const navigate = useNavigate();
  const queries = useQueryClient();
  const [params, setParams] = useSearchParams();
  const org = session.org!;
  const staff = session.isStaff;
  // Everyone starts on the board; the choice and the state filter live in the address.
  const board = params.get('view') !== 'list';
  const stateFilter = board ? null : params.get('state');
  // Everyone who reads an epic: all items, those in no epic, or one epic's.
  const epicShown = epicFilter(params.get('epic'));
  // Everyone: only what waits for them.
  const mine = params.get('needs') === 'you';
  const spaceId = staff ? (session.space?.id ?? null) : null;
  const projects = useProjects(org.key);
  const project = projectShown(projects.data, session.projectFilter);
  const several = (projects.data?.length ?? 0) > 1;
  // Staff only: the items carrying every label chosen, at any priority chosen. Everyone: any kind chosen, the search words, the order.
  const labels = staff ? listParam(params.get('label')) : [];
  const priority = staff ? listParam(params.get('priority')) : [];
  const kinds = listParam(params.get('kind'));
  const q = params.get('q')?.trim() || null;
  const sorts = staff ? sortsForStaff : sortsForOthers;
  const sort = sorts.some((o) => o.value === params.get('sort')) ? params.get('sort') : null;
  const label = labels.length ? labels.join(',') : null;
  const filter = {
    state: stateFilter,
    spaceId,
    project,
    label,
    priority: priority.length ? priority.join(',') : null,
    kind: kinds.length ? kinds.join(',') : null,
    q,
    sort,
  };
  const narrowed = label != null || filter.priority != null || filter.kind != null || q != null;

  const ready = useOrgChanges(session, org.key, () => {
    void queries.invalidateQueries({ queryKey: ['items', org.key] });
    // The nav's open-decisions badge follows the board.
    if (staff) void queries.invalidateQueries({ queryKey: ['decisions', org.key] });
  });
  const items = useQuery({
    queryKey: ['items', org.key, filter],
    queryFn: () => session.request((api) => api.listItems(org.key, filter)),
    // The cards stay while a new search or filter is read.
    placeholderData: (previous) => previous,
    // The board's change count first, then the cards (useOrgChanges); the
    // projects decide the filter, so they are read first too.
    enabled: ready && !projects.isPending,
  });

  // A reporter's or tester's items are all their space's.
  useEffect(() => {
    if (staff || !items.data) return;
    const space = items.data.find((i) => i.space)?.space;
    if (space) session.noteOwnSpace(org.key, space);
  }, [items.data, org.key, session, staff]);

  const setParam = (key: string, value: string | null) => {
    const next = new URLSearchParams(params);
    if (value == null) next.delete(key);
    else next.set(key, value);
    setParams(next, { replace: true });
  };
  const open = (key: string) => navigate(`/items/${encodeURIComponent(key)}`);
  const setList = (key: string, list: string[]) => setParam(key, list.length ? list.join(',') : null);
  const pickLabel = (l: string) => setList('label', toggled(labels, l, true));
  // The labels the shown cards carry, to add one to the filter.
  const knownLabels = [...new Set((items.data ?? []).flatMap((i) => i.labels))].filter((l) => !labels.includes(l)).sort();
  // The picker shows once the board has an epic or a member, and stays while one is chosen.
  const epicChip = epicShown.kind !== 'all' || (items.data?.some((i) => isEpic(i) || i.epic != null) ?? false);
  const epicOptions = epicChoices(items.data ?? [], epicShown);
  const setEpic = (value: string | null) => setParam('epic', value);
  const setInColumns = useEpicBoardWrite(org.key);

  return (
    <div className={board ? 'page board-page' : 'page'}>
      <TopBar
        title={<PageTitle title={staff ? 'Items' : 'My issues'} />}
        actions={
          <>
            <IconButton
              icon={board ? List : LayoutGrid}
              label={board ? 'List view' : 'Board view'}
              onClick={() => setParam('view', board ? 'list' : null)}
              testId="items.toggle"
            />
            <IconButton icon={RefreshCw} label="Refresh" onClick={() => void items.refetch()} />
            <AccountMenu />
          </>
        }
      />
      <div className="finder" data-testid="items.finder">
        <SearchBox value={q ?? ''} onChange={(v) => setParam('q', v.trim() ? v : null)} />
        <label className="finder-sort" title="Sort">
          <ArrowDownUp size={16} aria-hidden />
          <select
            aria-label="Sort"
            value={sort ?? sorts[0].value}
            onChange={(e) => setParam('sort', e.target.value === sorts[0].value ? null : e.target.value)}
            data-testid="items.sort"
          >
            {sorts.map((o) => (
              <option key={o.value} value={o.value}>
                {o.label}
              </option>
            ))}
          </select>
        </label>
        {epicChip && (
          <EpicPicker
            value={epicShown}
            epics={epicOptions}
            allCount={(items.data ?? []).filter((i) => !isEpic(i)).length}
            noneCount={(items.data ?? []).filter((i) => !isEpic(i) && i.epic == null).length}
            onChange={setEpic}
          />
        )}
        {staff && knownLabels.length > 0 && (
          <select
            aria-label="Filter by label"
            value=""
            onChange={(e) => e.target.value && pickLabel(e.target.value)}
            data-testid="items.addLabel"
          >
            <option value="">+ Label</option>
            {knownLabels.map((l) => (
              <option key={l} value={l}>
                {l}
              </option>
            ))}
          </select>
        )}
        {narrowed && (
          <Chip
            selected={false}
            onClick={() => {
              const next = new URLSearchParams(params);
              for (const k of ['q', 'label', 'priority', 'kind']) next.delete(k);
              setParams(next, { replace: true });
            }}
            testId="filter.clear"
          >
            <X size={14} aria-hidden /> Clear filters
          </Chip>
        )}
      </div>
      <div className="filters" data-testid="items.filters">
        <Chip selected={mine} onClick={() => setParam('needs', mine ? null : 'you')} testId="filter.needsYou">
          <Hand size={16} aria-hidden /> Needs you
        </Chip>
        {labels.map((l) => (
          <Chip key={l} selected onClick={() => setList('label', toggled(labels, l, false))} testId={`filter.label.${l}`}>
            <TagIcon size={16} aria-hidden /> {l} <X size={14} aria-label={`clear the label ${l}`} />
          </Chip>
        ))}
        {staff && (
          <>
            <span className="filter-divider" />
            {priorities.map((p) => (
              <Chip
                key={p}
                selected={priority.includes(p)}
                onClick={() => setList('priority', toggled(priority, p, !priority.includes(p)))}
                testId={`filter.priority.${p}`}
              >
                <PriorityIcon priority={p} /> {humanize(p)}
              </Chip>
            ))}
          </>
        )}
        <span className="filter-divider" />
        {itemKinds.map((k) => (
          <Chip
            key={k}
            selected={kinds.includes(k)}
            onClick={() => setList('kind', toggled(kinds, k, !kinds.includes(k)))}
            testId={`filter.kind.${k}`}
          >
            {(() => {
              const Icon = kindIcon(k);
              return <Icon size={16} aria-hidden />;
            })()}{' '}
            {humanize(k)}
          </Chip>
        ))}
        {(several || !board) && <span className="filter-divider" />}
        {several && (
          <>
            <Chip selected={project == null} onClick={() => session.selectProjectFilter(null)} testId="filter.project.all">
              <Folder size={16} aria-hidden /> All projects
            </Chip>
            {projects.data!.map((p) => (
              <Chip
                key={p.slug}
                selected={project === p.slug}
                onClick={() => session.selectProjectFilter(p.slug)}
                testId={`filter.project.${p.slug}`}
              >
                {p.name}
              </Chip>
            ))}
          </>
        )}
        {several && !board && <span className="filter-divider" />}
        {!board && (
          <>
            <Chip selected={stateFilter == null} onClick={() => setParam('state', null)}>
              All
            </Chip>
            {lifecycleStates.map((s) => (
              <Chip key={s} selected={stateFilter === s} onClick={() => setParam('state', s)} testId={`filter.${s}`}>
                {stateLabel(s)}
              </Chip>
            ))}
          </>
        )}
      </div>
      <div className="page-fill">
        <QueryView query={items}>
          {(list) => {
            const { epics: shownEpics, cards: shown, grouped, single } = boardShown(list, epicShown, mine);
            // One epic chosen: every card is in it, so none carries the tag.
            const onEpic = single ? undefined : (key: string) => setEpic(key);
            const onInColumns = single ? undefined : setInColumns;
            const onBack = single ? () => setEpic(null) : undefined;
            return board ? (
              <BoardView
                items={shown}
                epics={shownEpics}
                grouped={grouped}
                onOpen={open}
                onLabel={pickLabel}
                onEpic={onEpic}
                onInColumns={onInColumns}
                onBack={onBack}
                showProject={several}
              />
            ) : shown.length === 0 && shownEpics.length === 0 ? (
              <EmptyState
                testId="items.empty"
                icon={Inbox}
                title={mine ? 'Nothing waits for you' : narrowed ? 'Nothing matches' : 'No items here'}
                text={
                  mine
                    ? 'Items that need you show here.'
                    : narrowed
                      ? 'Try other words or fewer filters.'
                      : 'Filed items show here; try another state or space.'
                }
              />
            ) : (
              <div className="page-body">
                <Readable>
                  <div className="stack">
                    {onBack && (
                      <button type="button" className="btn text epics-lane-action" onClick={onBack} data-testid="board.epics.back">
                        <ArrowLeft size={16} aria-hidden /> Back to all epics
                      </button>
                    )}
                    {shownEpics.map((g) => (
                      <EpicCard
                        key={g.epic.key}
                        group={g}
                        showProject={several}
                        onOpen={open}
                        onInColumns={onInColumns ? (on) => onInColumns({ [g.epic.key]: on }) : undefined}
                      />
                    ))}
                    {shown.map((i) => (
                      <ItemCard
                        key={i.key}
                        item={i}
                        showState
                        showProject={several}
                        onOpen={() => open(i.key)}
                        onLabel={pickLabel}
                        onEpic={onEpic}
                      />
                    ))}
                  </div>
                </Readable>
              </div>
            );
          }}
        </QueryView>
      </div>
      <button className="fab" onClick={() => navigate('/items/new')} data-testid="items.new">
        <Plus size={20} aria-hidden /> New item
      </button>
    </div>
  );
}

/**
 * The epics' lane, then one column per state in life-cycle order. The board fills
 * the screen's height and scrolls sideways, snapping to a column, so its scrollbar
 * is always on screen and every column (Close too) is reachable; each column
 * scrolls its own cards. [items] are the cards in the columns: the loose items and
 * the members of the epics in the columns. [grouped]: per state, the grouped
 * epics with members there, said at the column's foot; pressing it puts them in the columns.
 */
export function BoardView({
  items,
  epics = [],
  grouped = new Map(),
  onOpen,
  onLabel,
  onEpic,
  onInColumns,
  onBack,
  showProject = false,
}: {
  items: ItemSummary[];
  epics?: EpicGroup[];
  grouped?: Map<string, { key: string; count: number }[]>;
  onOpen: (key: string) => void;
  onLabel?: (label: string) => void;
  /** A card's epic tag pressed: the board shows that epic. */
  onEpic?: (key: string) => void;
  onInColumns?: (choice: Record<string, boolean>) => void;
  onBack?: () => void;
  showProject?: boolean;
}) {
  const byState = new Map<string, ItemSummary[]>();
  for (const item of items) {
    const list = byState.get(item.state) ?? [];
    list.push(item);
    byState.set(item.state, list);
  }
  const known: readonly string[] = lifecycleStates;
  // States the app does not know yet still get a column, at the end.
  const states = [...known, ...[...byState.keys()].filter((s) => !known.includes(s))];
  return (
    <div className="board-area">
      <EpicsLane groups={epics} onOpen={onOpen} showProject={showProject} onInColumns={onInColumns} onBack={onBack} />
      <div className="board" data-testid="board">
        {states.map((s) => {
          const column = byState.get(s) ?? [];
          const hidden = grouped.get(s) ?? [];
          const hiddenCount = hidden.reduce((n, g) => n + g.count, 0);
          return (
            <section
              key={s}
              className="column"
              style={{ '--tone': toneColor(stateTone(s)) } as CSSProperties}
              data-testid={`column.${s}`}
              aria-label={stateLabel(s)}
            >
              <header className="column-head">
                <h2>{stateLabel(s)}</h2>
                <span className="column-count">{column.length}</span>
              </header>
              <div className="column-body">
                {column.length === 0 ? (
                  <p className="muted small faint" data-testid={`column.empty.${s}`}>
                    Nothing here
                  </p>
                ) : (
                  column.map((i) => (
                    <ItemCard
                      key={i.key}
                      item={i}
                      showProject={showProject}
                      onOpen={() => onOpen(i.key)}
                      onLabel={onLabel}
                      onEpic={onEpic}
                    />
                  ))
                )}
                {hiddenCount > 0 && (
                  <button
                    type="button"
                    className="column-foot small"
                    title={onInColumns ? 'Put these epics in the columns' : undefined}
                    disabled={!onInColumns}
                    onClick={() => onInColumns?.(Object.fromEntries(hidden.map((g) => [g.key, true])))}
                    data-testid={`column.foot.${s}`}
                  >
                    +{hiddenCount} in {hidden.map((g) => g.key).join(', ')}
                  </button>
                )}
              </div>
            </section>
          );
        })}
      </div>
    </div>
  );
}

/**
 * Key, title, kind, project, space, what it waits for, how it ended, and a split
 * item's parts as rows (a part is never a card of its own).
 */
export function ItemCard({
  item,
  onOpen,
  onLabel,
  onEpic,
  showState = false,
  showProject = false,
}: {
  item: ItemSummary;
  onOpen: () => void;
  /** A label pressed on the card: the board narrows to it. */
  onLabel?: (label: string) => void;
  /** Given: a member carries its epic's tag, and pressing it shows that epic. */
  onEpic?: (key: string) => void;
  showState?: boolean;
  showProject?: boolean;
}) {
  const working = workingJob(item.jobs);
  const staff = useSession().isStaff;
  return (
    <WorkingLight job={working}>
      <div
        role="button"
        tabIndex={0}
        className="card item-card clickable"
        onClick={onOpen}
        onKeyDown={(e) => {
          if (e.key === 'Enter') onOpen();
        }}
        data-testid={`card.${item.key}`}
      >
        <div className="item-card-head">
          <span className="item-card-key">
            {staff && item.priority && (
              <span data-testid={`card.priority.${item.key}`}>
                <PriorityIcon priority={item.priority} />
              </span>
            )}
            <span className="mono muted small strong">{item.key}</span>
          </span>
          {showState && <StateTag state={item.state} />}
        </div>
        <div className="item-card-title">{item.title}</div>
        {onEpic && item.epic && <EpicTag epic={item.epic} itemKey={item.key} onEpic={onEpic} />}
        <div className="wrap">
          <Meta icon={kindIcon(item.kind)}>{humanize(item.kind)}</Meta>
          <Meta icon={Building}>{item.space?.name ?? 'Internal'}</Meta>
          {showProject && (
            <Tag icon={Folder} testId={`card.project.${item.key}`}>
              {item.project.name}
            </Tag>
          )}
          {working == null && item.waiting && (
            <span data-testid={`card.waiting.${item.key}`}>
              <WaitingTag waiting={item.waiting} needsYou={item.needsYou} />
            </span>
          )}
          {item.outcome && (
            <span data-testid={`card.outcome.${item.key}`}>
              <OutcomeTag outcome={item.outcome} />
            </span>
          )}
          {item.parts.length > 0 && (
            <Tag icon={Split} testId={`card.parts.${item.key}`}>
              {partsMerged(item)}/{item.parts.length} parts merged
            </Tag>
          )}
          {staff && item.decisionsOpen > 0 && (
            <Tag
              icon={MessageCircleQuestionMark}
              tone="primary"
              title="A station asks you to decide"
              testId={`card.decisions.${item.key}`}
            >
              {item.decisionsOpen} decision{item.decisionsOpen === 1 ? '' : 's'}
            </Tag>
          )}
          {item.blocked && (
            <Tag icon={Hourglass} tone="tertiary" testId={`card.waits.${item.key}`}>
              Waits for {waitingFor(item).map((w) => w.key).join(', ')}
            </Tag>
          )}
        </div>
        {item.labels.length > 0 && (
          <div className="wrap" data-testid={`card.labels.${item.key}`}>
            {item.labels.map((l) =>
              onLabel ? (
                <button
                  key={l}
                  type="button"
                  className="label-button"
                  title={`Only the items labelled ${l}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onLabel(l);
                  }}
                  onKeyDown={(e) => e.stopPropagation()}
                >
                  <Tag icon={TagIcon}>{l}</Tag>
                </button>
              ) : (
                <Tag key={l} icon={TagIcon}>
                  {l}
                </Tag>
              ),
            )}
          </div>
        )}
        {working && <WorkingLine job={working} />}
        {item.parts.length > 0 && (
          <div className="item-card-parts">
            {item.parts.map((p) => (
              <PartRow key={p.key} part={p} siblings={item.parts} dense />
            ))}
          </div>
        )}
      </div>
    </WorkingLight>
  );
}

/** A member's epic on its card: key and title in the epic's colour; pressing it shows that epic. */
function EpicTag({ epic, itemKey, onEpic }: { epic: EpicRef; itemKey: string; onEpic: (key: string) => void }) {
  return (
    <div className="wrap">
      <button
        type="button"
        className="label-button epic-tag"
        title={`Only ${epic.key}'s items`}
        onClick={(e) => {
          e.stopPropagation();
          onEpic(epic.key);
        }}
        onKeyDown={(e) => e.stopPropagation()}
        data-testid={`card.epicTag.${itemKey}`}
      >
        <Tag icon={Target} tone={epicTone(epic.key)}>
          {epic.title ? `${epic.key} · ${epic.title}` : epic.key}
        </Tag>
      </button>
    </div>
  );
}

/**
 * Writes the reader's choice per epic: the board shows it at once in every list
 * held, then asks the server; a refusal puts the lists back and says why. Either way the
 * lists are read again.
 */
function useEpicBoardWrite(orgKey: string) {
  const session = useSession();
  const queries = useQueryClient();
  const showError = useShowError();
  return async (choice: Record<string, boolean>) => {
    const key = ['items', orgKey];
    await queries.cancelQueries({ queryKey: key });
    const before = queries.getQueriesData<ItemSummary[]>({ queryKey: key });
    queries.setQueriesData<ItemSummary[]>({ queryKey: key }, (list) =>
      list?.map((i) => (isEpic(i) && Object.hasOwn(choice, i.key) ? { ...i, inColumns: choice[i.key] } : i)),
    );
    try {
      await session.request((api) => api.setEpicBoard(choice));
    } catch (e) {
      for (const [k, data] of before) queries.setQueryData(k, data);
      await showError(e);
    } finally {
      void queries.invalidateQueries({ queryKey: key });
    }
  };
}

/** The picker's epics: those in the list, in its order, and the one chosen when the list lacks it. */
function epicChoices(list: ItemSummary[], shown: ReturnType<typeof epicFilter>): EpicChoice[] {
  const cards = (key: string) => list.filter((i) => i.epic?.key === key).length;
  const epics: EpicChoice[] = list
    .filter(isEpic)
    .map((e) => ({ key: e.key, title: e.title, progress: e.progress, cards: cards(e.key) }));
  if (shown.kind === 'one' && !epics.some((e) => e.key === shown.key)) {
    const member = list.find((i) => i.epic?.key === shown.key);
    epics.push({ key: shown.key, title: member?.epic?.title ?? '', progress: null, cards: cards(shown.key) });
  }
  return epics;
}

/** A priority's name beside its mark, for the item's page. */
export function PriorityTag({ priority }: { priority: string }) {
  return (
    <span className="tag" title={`Priority: ${priority}`}>
      <PriorityIcon priority={priority} size={14} />
      <span className="tag-text">{humanize(priority)}</span>
    </span>
  );
}

/**
 * A priority as Jira marks it: urgent two arrows up in red, high one up in orange,
 * normal an equals sign in amber, low one down in blue. Labelled for screen readers.
 */
export function PriorityIcon({ priority, size = 16 }: { priority: string; size?: number }) {
  const known = (priorities as readonly string[]).includes(priority) ? priority : 'normal';
  const path = {
    urgent: 'M3 9.5 8 5l5 4.5M3 13.5 8 9l5 4.5',
    high: 'M3 11 8 6l5 5',
    normal: 'M3 6h10M3 10.5h10',
    low: 'M3 6l5 5 5-5',
  }[known];
  return (
    <svg
      className={`priority-icon ${known}`}
      width={size}
      height={size}
      viewBox="0 0 16 16"
      role="img"
      aria-label={`Priority: ${priority}`}
      data-priority={priority}
    >
      <title>{`Priority: ${humanize(priority)}`}</title>
      <path d={path} fill="none" stroke="currentColor" strokeWidth={2.2} strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** The kinds an item may be; epics are filtered by their own chip. */
const itemKinds = ['bug', 'feature', 'task'] as const;

const sortsForStaff = [
  { value: 'priority', label: 'Priority' },
  { value: 'newest', label: 'Newest' },
  { value: 'oldest', label: 'Oldest' },
  { value: 'updated', label: 'Recently updated' },
  { value: 'key', label: 'Key' },
];
/** A reporter's or tester's board never orders by staff's priority. */
const sortsForOthers = sortsForStaff.slice(1);

/** A comma-separated address parameter as its words. */
function listParam(v: string | null): string[] {
  return (v ?? '')
    .split(',')
    .map((w) => w.trim())
    .filter((w) => w.length > 0);
}

function toggled(list: string[], word: string, on: boolean): string[] {
  const rest = list.filter((w) => w !== word);
  return on ? [...rest, word] : rest;
}

/** The search words, sent to the board a moment after the last key. */
function SearchBox({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const [text, setText] = useState(value);
  const [shown, setShown] = useState(value);
  // The address changed elsewhere (Clear filters, back): show it.
  if (value !== shown) {
    setShown(value);
    setText(value);
  }
  const latest = useRef(onChange);
  useEffect(() => {
    latest.current = onChange;
  });
  useEffect(() => {
    if (text.trim() === value.trim()) return;
    const t = setTimeout(() => latest.current(text), 300);
    return () => clearTimeout(t);
  }, [text, value]);
  return (
    <div className="finder-search">
      <Search size={16} aria-hidden />
      <input
        type="search"
        placeholder="Search key, title or description"
        aria-label="Search items"
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter') onChange(text);
          if (e.key === 'Escape') {
            setText('');
            onChange('');
          }
        }}
        data-testid="items.search"
      />
      {text && (
        <button
          type="button"
          aria-label="Clear the search"
          onClick={() => {
            setText('');
            onChange('');
          }}
        >
          <X size={14} aria-hidden />
        </button>
      )}
    </div>
  );
}
