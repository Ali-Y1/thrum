// One item: a framed header with the
// life cycle and its column's stations; the Next step box, the one place to act (the
// plan and spec to review, a held station, the moves the caller may make, a link to the open
// decisions); tabs for what is read one at a time (the description and contract, its parts as
// rows and a graph, the decisions stations ask (staff), the conversation, the stations
// and what each one's next run gets (staff), the timeline); and a side column of what stays in
// view, edited in place: project, space, priority and labels, its epic (
// staff change it; a reporter sees one of their space), what it follows up and its
// follow-ups ("Report a problem with this" on a shipped item), what it duplicates and
// who also reported it (staff mark one a duplicate), what it waits for, links, captured
// context. Narrower, the side column is a tab. An epic has its own page (epics.tsx): it runs no
// station, and a reporter only reads it.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Activity,
  ArrowRight,
  Ban,
  Building,
  Check,
  PackageCheck,
  CircleCheck,
  CircleDashed,
  Clock,
  Copy,
  Ellipsis,
  FileText,
  Flag,
  Forward,
  FolderInput,
  GitBranch,
  GitMerge,
  GitPullRequestArrow,
  Hand,
  Hourglass,
  Info,
  Layers,
  Link2,
  ListChecks,
  MessagesSquare,
  NotebookPen,
  Pencil,
  Play,
  RefreshCw,
  Sparkles,
  Split,
  RotateCcw,
  Route,
  SkipForward,
  SlidersHorizontal,
  Tags,
  Undo2,
  BadgeCheck,
  ArrowUpToLine,
  Eraser,
  ChevronRight,
  History,
  MessageSquareWarning,
  Terminal,
  type LucideIcon,
} from 'lucide-react';
import { useEffect, type CSSProperties, type ReactNode } from 'react';
import { useNavigate, useParams, useSearchParams } from 'react-router-dom';
import type { ThrumApi } from '../../api/client';
import {
  awaitsStaff,
  boardMergeLabel,
  decisionsBeforeApproving,
  describeChoice,
  duplicateStanding,
  hasOverride,
  humanize,
  isApproval,
  isEmptyChoice,
  isEpic,
  isRunning,
  lifecycleStates,
  openJob,
  partPlace,
  shippedAs,
  stateLabel,
  stationLabel,
  stationRun,
  sessionCommand,
  thinkingSource,
  untilLabel,
  verdictLabel,
  workingJob,
  type Decision,
  type DecisionReply,
  type Item,
  type Move,
  type SplitPart,
  type PartOf,
  type Thinking,
  type WaitLink,
  waitSetByLabel,
} from '../../api/models';
import { formatTime, pullRequestLabel } from '../../shared/lib/format';
import { orgOf } from '../../shared/session';
import { ItemEvidence } from './artifact';
import { BackButton } from '../../shared/ui/back';
import {
  Clamp,
  IconButton,
  kindIcon,
  LinkRow,
  MarkdownText,
  OutcomeTag,
  Panel,
  QueryView,
  Readable,
  StateTag,
  TabPanel,
  Tabs,
  Tag,
  TopBar,
  useMedia,
  VerdictTag,
  WaitingTag,
  toneColor,
  type TabEntry,
  type Tone,
} from '../../shared/ui/common';
import { ConversationPanel } from './conversation';
import { ItemDecisions, useAnswerDecision, useTakeRecommended } from '../decisions/decisions';
import { ItemFeatures } from '../feature-map/features';
import {
  BlockDialog,
  FormDialog,
  LabelsDialog,
  priorityPicker,
  projectPicker,
  ReasonDialog,
  spacePicker,
  ThinkingDialog,
} from '../../shared/ui/dialogs';
import { PriorityTag } from './items-view';
import { EpicContent, EpicMenu, ItemEpic, useEpicWrites } from '../epics/epics';
import { Menu } from '../../shared/ui/menu';
import { PartRow, PartsGraph } from './parts';
import { ItemReviewFindings } from './review-findings';
import { SplitDialog } from './split';
import { useBusy, useDialog, useProjects, useSession, useShowError, useToast } from '../../shared/providers';
import { TimelineView } from './timeline';
import { WorkingLine } from '../../shared/ui/working';

const columnIndex = (state: string) => (lifecycleStates as readonly string[]).indexOf(state);

export function ItemDetailScreen() {
  const { key = '' } = useParams();
  const session = useSession();
  const navigate = useNavigate();
  const queries = useQueryClient();
  const dialog = useDialog();
  const toast = useToast();
  const showError = useShowError();
  const { busy, run } = useBusy();
  const answer = useAnswerDecision();
  const takeRecommended = useTakeRecommended(run);
  const staff = session.isStaff;

  const item = useQuery({
    queryKey: ['item', key],
    queryFn: () => session.request((api) => api.getItem(key)),
  });
  const data = item.data;

  // A link to another org's item (a handoff, a blocker) chooses that org.
  useEffect(() => {
    const orgKey = orgOf(key);
    if (session.org?.key === orgKey) return;
    const match = session.orgs.find((o) => o.key === orgKey);
    if (match) session.selectOrg(match);
  }, [key, session]);

  // For a part: the parts of the item it belongs to, for the graph. A convenience;
  // the part's own page stands without it.
  const parentKey = data?.partOf?.key ?? null;
  const family = useQuery({
    queryKey: ['item', parentKey],
    queryFn: () => session.request((api) => api.getItem(parentKey!)),
    enabled: parentKey != null,
  });
  // The org's project names, once a `project` entry needs them; without them the
  // timeline shows the slugs.
  const needsProjects = data?.timeline.some((e) => e.kind === 'project') ?? false;
  const projects = useProjects(needsProjects ? orgOf(key) : null);
  const projectNames = Object.fromEntries((projects.data ?? []).map((p) => [p.slug, p.name]));

  /** Runs a write; the item it returns replaces the one shown. */
  const act = (call: (api: ThrumApi) => Promise<Item>) =>
    run(async () => {
      const next = await session.request(call);
      queries.setQueryData(['item', key], next);
      void queries.invalidateQueries({ queryKey: ['items', orgOf(key)] });
    });

  const epics = useEpicWrites(session, act, run);

  const open = (other: string) => navigate(`/items/${encodeURIComponent(other)}`);
  const openArtifact = (id: string) => navigate(`/artifacts/${encodeURIComponent(id)}`);
  const reload = () => void item.refetch();

  const reason = (title: string, hint: string, action: string) =>
    dialog<string>((close) => <ReasonDialog title={title} hint={hint} action={action} close={close} />);

  const move = async (it: Item, m: Move) => {
    let why: string | undefined;
    if (m.reason) {
      const [title, hint, action] = reasonFor(it, m);
      why = await reason(title, hint, action);
      if (why == null) return;
    }
    await act((api) => api.move(it.key, m.to, why));
  };

  const sendBack = async (it: Item, station: string) => {
    const feedback = await reason(
      `Send the ${stationLabel(station).toLowerCase()} back`,
      'What should change; the station reads it and writes it again',
      'Send back',
    );
    if (feedback == null) return;
    await act((api) => api.rerun(it.key, station, feedback));
  };

  const runAgain = (it: Item, station: string) => act((api) => api.rerun(it.key, station));

  /** Staff sort the item now; the item shows what the sort set. */
  const sortNow = (it: Item) =>
    act(async (api) => {
      await api.runSort(it.key);
      return api.getItem(it.key);
    });

  const skip = async (it: Item, station: string) => {
    const why = await reason(
      `Skip the ${stationLabel(station).toLowerCase()}`,
      'Why the column may go on without it',
      'Skip',
    );
    if (why == null) return;
    await act((api) => api.skip(it.key, station, why));
  };

  /** Staff move the item, with its parts, to another project of the org. */
  const moveToProject = async (it: Item) => {
    let list;
    try {
      list = await queries.fetchQuery({
        queryKey: ['projects', orgOf(it.key)],
        queryFn: () => session.request((api) => api.listProjects(orgOf(it.key))),
        staleTime: Infinity,
      });
    } catch (e) {
      await showError(e);
      return;
    }
    const others = list.filter((p) => p.slug !== it.project.slug);
    if (others.length === 0) {
      toast('The organization has no other project. Add one in Settings.');
      return;
    }
    const target = await dialog(
      projectPicker(
        `Move ${it.key} to another project`,
        others,
        it.parts.length === 0
          ? 'Refused while a station is queued or running on it.'
          : "Its parts move with it. Each part's repository must be one of the project's, and no station may be queued or running.",
      ),
    );
    if (!target) return;
    await act((api) => api.moveItem(it.key, target.value.slug));
  };

  /** Staff split the item in Build into parts by hand, or add parts to it. */
  const split = async (it: Item) => {
    let list;
    try {
      list = await queries.fetchQuery({
        queryKey: ['projects', orgOf(it.key)],
        queryFn: () => session.request((api) => api.listProjects(orgOf(it.key))),
        staleTime: Infinity,
      });
    } catch (e) {
      await showError(e);
      return;
    }
    const repositories = (list.find((p) => p.slug === it.project.slug)?.repositories ?? []).map((r) => r.name);
    const parts = await dialog<SplitPart[]>((close) => (
      <SplitDialog
        itemKey={it.key}
        existing={it.parts}
        repositories={repositories}
        pullRequests={it.links.filter((l) => l.kind === 'pull_request').map((l) => l.url)}
        close={close}
      />
    ));
    if (!parts) return;
    await act((api) => api.splitItem(it.key, parts));
  };

  /**
   * Staff move the item (with its parts), or an epic, to another space or make it
   * internal. The board refuses a part, and a space its epic or its members
   * do not allow, saying why.
   */
  const moveToSpace = async (it: Item) => {
    let spaces;
    try {
      spaces = await queries.fetchQuery({
        queryKey: ['spaces', orgOf(it.key)],
        queryFn: () => session.request((api) => api.listSpaces(orgOf(it.key))),
      });
    } catch (e) {
      await showError(e);
      return;
    }
    if (spaces.length === 0 && it.space == null) {
      toast('The organization has no space yet. Add one in Settings.');
      return;
    }
    const target = await dialog(
      spacePicker(
        `Move ${it.key} to a space`,
        spaces,
        it.space?.id ?? null,
        isEpic(it)
          ? "The space's reporters and testers read the epic, with only their members. Refused while a member is in another space."
          : "The space's reporters and testers see it, its conversation included, and the old space's no longer do.",
      ),
    );
    if (!target || target.value === (it.space?.id ?? null)) return;
    await act((api) => api.setSpace(it.key, target.value));
  };

  /** Staff set how soon the item is worked on; a part runs at its parent's. */
  const setPriority = async (it: Item) => {
    const chosen = await dialog(priorityPicker(`Priority of ${it.key}`, it.priority));
    if (!chosen || chosen.value === it.priority) return;
    await act((api) => api.setPriority(it.key, chosen.value));
  };

  /**
   * Staff rule the item a duplicate of another, as a triage does: it closes with
   * the link, or follows an original closed as done up as a possible regression.
   */
  const markDuplicate = async (it: Item) => {
    const answer = await dialog<Record<string, string>>((close) => (
      <FormDialog
        title={`Mark ${it.key} as a duplicate`}
        fields={[
          {
            name: 'of',
            label: 'Original item, like AC-4',
            required: true,
            validator: (v) => (itemKeyPattern.test(v.toUpperCase()) ? null : 'An item key, like AC-4'),
          },
        ]}
        submitLabel="Mark as duplicate"
        close={close}
      />
    ));
    const of = answer?.of?.toUpperCase();
    if (!of) return;
    await act((api) => api.markDuplicate(it.key, of));
  };

  /** Staff add and remove the item's labels. */
  const editLabels = async (it: Item) => {
    const change = await dialog<[string[], string[]]>((close) => (
      <LabelsDialog title={`Labels of ${it.key}`} current={it.labels} close={close} />
    ));
    if (!change || (change[0].length === 0 && change[1].length === 0)) return;
    await act((api) => api.changeLabels(it.key, change[0], change[1]));
  };

  const unblock = async (it: Item, w: WaitLink) => {
    const why = await reason(`Stop waiting for ${w.key}`, 'Why it no longer holds: "api#318 is merged"', 'Drop the link');
    if (why == null) return;
    await act((api) => api.unblock(it.key, w.key, why));
  };

  const block = async (it: Item) => {
    const link = await dialog<[string, string]>((close) => <BlockDialog stack={it.partOf != null} close={close} />);
    if (!link) return;
    await act((api) => api.block(it.key, link[0], link[1]));
  };

  const dropEntry = (it: Item) => {
    const m = dropMove(it);
    if (m == null) return [];
    return [
      {
        label: `${moveLabel(it, m)}…`,
        icon: Ban,
        onSelect: () => void move(it, m),
        testId: `move.${m.to}`,
      },
    ];
  };

  /** Staff ship work done outside the board, naming its pull requests. */
  const shippedElsewhere = async (it: Item, m: Move) => {
    const why = await reason(
      `${it.key} shipped elsewhere`,
      'Which pull requests carried it: links, owner/name#12 or api#12. Once they are released it closes as done.',
      'Move to Ship',
    );
    if (why == null) return;
    await act((api) => api.move(it.key, m.to, why));
  };

  const shipEntry = (it: Item) => {
    const m = staff ? shipMove(it) : null;
    if (m == null) return [];
    return [
      {
        label: 'Shipped elsewhere…',
        icon: PackageCheck,
        onSelect: () => void shippedElsewhere(it, m),
        testId: 'move.shippedElsewhere',
      },
    ];
  };

  /** Staff send work built in a session of their own to Review, naming its pull requests. */
  const builtElsewhere = async (it: Item, m: Move) => {
    const why = await reason(
      `${it.key} built elsewhere`,
      'Which pull requests carry it: links, owner/name#12 or api#12. The check and the review run on them; several become one part each. A draft waits until it is ready for review.',
      'Move to Review',
    );
    if (why == null) return;
    await act((api) => api.move(it.key, m.to, why));
  };

  const builtEntry = (it: Item) => {
    const m = staff ? builtMove(it) : null;
    if (m == null) return [];
    return [
      {
        label: 'Built elsewhere…',
        icon: GitPullRequestArrow,
        onSelect: () => void builtElsewhere(it, m),
        testId: 'move.builtElsewhere',
      },
    ];
  };

  /** Staff set what a station runs with on this item, not capped by its step. */
  const editThinking = async (it: Item, t: Thinking) => {
    const chosen = await dialog<[string | null, string | null]>((close) => (
      <ThinkingDialog
        step={{ station: t.station, model: t.staff?.model ?? null, effort: t.staff?.effort ?? null }}
        title={`${stationLabel(t.station)} on ${it.key}`}
        defaultLabel="The step's own"
        note={`Your choice is not capped by the workflow step. It holds for every run of the ${stationLabel(t.station).toLowerCase()} on this item until you clear it.`}
        close={close}
      />
    ));
    if (!chosen) return;
    await act((api) => api.setThinking(it.key, t.station, { to: chosen[0] }, { to: chosen[1] }));
  };

  const clearThinking = (it: Item, t: Thinking) =>
    act((api) => api.setThinking(it.key, t.station, { to: null }, { to: null }));

  return (
    <div className="page">
      <TopBar
        leading={<BackButton />}
        title={<h1 className="mono">{key}</h1>}
        busy={busy}
        actions={
          <>
            {data && staff && isEpic(data) && data.members.length === 0 && (
              <IconButton
                icon={FolderInput}
                label="Move to project…"
                disabled={busy}
                onClick={() => void moveToProject(data)}
                testId="item.moveProject"
              />
            )}
            {data && staff && isEpic(data) && (
              <>
                <IconButton
                  icon={Flag}
                  label="Set priority…"
                  disabled={busy}
                  onClick={() => void setPriority(data)}
                  testId="item.priority"
                />
                <IconButton
                  icon={Tags}
                  label="Edit labels…"
                  disabled={busy}
                  onClick={() => void editLabels(data)}
                  testId="item.labels"
                />
                <IconButton
                  icon={Building}
                  label="Move to space…"
                  disabled={busy}
                  onClick={() => void moveToSpace(data)}
                  testId="item.moveSpace"
                />
              </>
            )}
            <IconButton icon={RefreshCw} label="Refresh" onClick={reload} />
            {data && !isEpic(data) && (staff || dropMove(data)) && (
              <Menu
                icon={Ellipsis}
                label="More"
                testId="item.more"
                entries={[
                  ...(staff
                    ? [
                        {
                          label: 'Edit contract',
                          icon: NotebookPen,
                          onSelect: () => navigate(`/items/${encodeURIComponent(key)}/contract`),
                          testId: 'item.editContract',
                        },
                      ]
                    : []),
                  ...(staff && data.partOf == null
                    ? [{ label: 'Sort with Jev', icon: Sparkles, onSelect: () => void sortNow(data), testId: 'item.sort' }]
                    : []),
                  ...(staff && maySplit(data)
                    ? [
                        {
                          label: data.parts.length > 0 ? 'Add parts…' : 'Split into parts…',
                          icon: Split,
                          onSelect: () => void split(data),
                          testId: 'item.split',
                        },
                      ]
                    : []),
                  ...(staff && mayMarkDuplicate(data)
                    ? [
                        {
                          label: 'Mark as duplicate…',
                          icon: Copy,
                          onSelect: () => void markDuplicate(data),
                          testId: 'item.markDuplicate',
                        },
                      ]
                    : []),
                  ...builtEntry(data),
                  ...shipEntry(data),
                  ...dropEntry(data),
                ]}
              />
            )}
            {data && staff && isEpic(data) && (
              <EpicMenu
                epic={data}
                busy={busy}
                onClose={() => void epics.close(data)}
                onReopen={() => void epics.reopen(data)}
              />
            )}
          </>
        }
      />
      <div className="page-body">
        <QueryView query={item}>
          {(it) =>
            isEpic(it) ? (
              <Readable>
                <EpicContent
                  epic={it}
                  staff={staff}
                  busy={busy}
                  projectNames={projectNames}
                  on={{
                    open,
                    openArtifact,
                    openDecisions: () => navigate('/decisions'),
                    addMember: () => void epics.addMember(it),
                    removeMember: (k) => void epics.removeMember(it, k),
                    moveMember: (k) => void epics.moveMember(it, k),
                  }}
                />
              </Readable>
            ) : (
              <ItemContent
                item={it}
                staff={staff}
                busy={busy}
                family={it.parts.length > 0 ? it.parts : (family.data?.parts ?? [])}
                projectNames={projectNames}
                on={{
                  open,
                  openArtifact,
                  reload,
                  move: (m) => void move(it, m),
                  sendBack: (s) => void sendBack(it, s),
                  runAgain: (s) => void runAgain(it, s),
                  skip: (s) => void skip(it, s),
                  unblock: (w) => void unblock(it, w),
                  block: () => void block(it),
                  editThinking: (t) => void editThinking(it, t),
                  clearThinking: (t) => void clearThinking(it, t),
                  openStation: (s) => navigate(`/stations/${encodeURIComponent(s)}`),
                  answerDecision: (d, reply) => run(() => answer(it.key, d, reply)),
                  takeRecommended: (decisions) => void takeRecommended(it.key, decisions),
                  setEpic: () => void epics.setEpic(it),
                  removeEpic: () => void epics.removeEpic(it),
                  followUp: () => navigate(`/items/${encodeURIComponent(it.key)}/follow-up`),
                  moveProject: () => void moveToProject(it),
                  moveSpace: () => void moveToSpace(it),
                  setPriority: () => void setPriority(it),
                  editLabels: () => void editLabels(it),
                }}
              />
            )
          }
        </QueryView>
      </div>
    </div>
  );
}

/**
 * What the item follows up, the follow-ups filed from it, and "Report a problem with this"
 * while it is in Ship or closed as done: a shipped item is never reopened.
 */
export function FollowUps({
  item,
  busy,
  onOpen,
  onReport,
}: {
  item: Item;
  busy: boolean;
  onOpen: (key: string) => void;
  onReport: () => void;
}) {
  const origin = item.followsUp;
  if (origin == null && item.followUps.length === 0 && !item.canFollowUp) return null;
  return (
    <div className="stack tight" data-testid="item.followUps">
      {origin && (
        <button className="card row-card" onClick={() => onOpen(origin.key)} data-testid="item.followsUp">
          <Undo2 size={20} aria-hidden />
          <span className="row-card-text">
            <span>
              Follow-up of <span className="mono strong">{origin.key}</span> {origin.title}
            </span>
            <span className="small muted">A problem found with it after it shipped ({shippedAs(origin)}).</span>
          </span>
          <ChevronRight size={20} aria-hidden />
        </button>
      )}
      {item.followUps.length > 0 && (
        <div className="card padded" data-testid="item.followUpList">
          <p className="small strong">Problems reported since it shipped</p>
          {item.followUps.map((f) => (
            <button
              key={f.key}
              className="btn text row-link"
              onClick={() => onOpen(f.key)}
              data-testid={`item.followUp.${f.key}`}
            >
              <span className="mono strong">{f.key}</span> {f.title} · {stateLabel(f.state)}
            </button>
          ))}
        </div>
      )}
      {item.canFollowUp && (
        <div className="wrap">
          <button className="btn tonal" disabled={busy} onClick={onReport} data-testid="item.reportProblem">
            <MessageSquareWarning size={18} aria-hidden /> Report a problem with this
          </button>
        </div>
      )}
    </div>
  );
}

const itemKeyPattern = /^[A-Z][A-Z0-9]{1,9}-[1-9][0-9]*$/;

/** The board refuses to rule an epic, a part, an item split into parts or a closed one a duplicate. */
const mayMarkDuplicate = (item: Item) =>
  !isEpic(item) && item.partOf == null && item.parts.length === 0 && item.state !== 'close';

/**
 * What the item was closed as a duplicate of, and who also reported it. An original
 * the caller cannot see (another space's, or internal) is named without its key or title.
 */
export function Duplicates({ item, onOpen }: { item: Item; onOpen: (key: string) => void }) {
  const original = item.duplicateOf;
  if (original == null && item.duplicates.length === 0) return null;
  const originalKey = original?.key ?? null;
  return (
    <div className="stack tight" data-testid="item.duplicates">
      {original &&
        (originalKey != null ? (
          <button className="card row-card" onClick={() => onOpen(originalKey)} data-testid="item.duplicateOf">
            <Copy size={20} aria-hidden />
            <span className="row-card-text">
              <span>
                Duplicate of <span className="mono strong">{originalKey}</span>: {original.title ?? ''}
              </span>
              <span className="small muted">{duplicateStanding(original)}. Its updates reach this conversation.</span>
            </span>
            <ChevronRight size={20} aria-hidden />
          </button>
        ) : (
          <div className="card row-card" data-testid="item.duplicateOf">
            <Copy size={20} aria-hidden />
            <span className="row-card-text">
              <span>Duplicate of an item our team tracks</span>
              <span className="small muted">{duplicateStanding(original)}. Its updates reach this conversation.</span>
            </span>
          </div>
        ))}
      {item.duplicates.length > 0 && (
        <div className="card padded" data-testid="item.alsoReported">
          <p className="small strong">Also reported by {item.duplicates.length}</p>
          {item.duplicates.map((d) => (
            <button
              key={d.key}
              className="btn text row-link"
              onClick={() => onOpen(d.key)}
              data-testid={`item.alsoReported.${d.key}`}
            >
              <span className="mono strong">{d.key}</span> {d.title} ·{' '}
              {[d.reporter ?? 'Unknown reporter', d.space ?? 'Internal'].join(' · ')}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

/** What the reason dialog of a move asks: its title, hint and button. */
function reasonFor(item: Item, move: Move): [string, string, string] {
  if (move.to === 'close') {
    return [`Close ${item.key}`, 'Why it will not be done: a duplicate, cannot reproduce, out of scope', 'Close'];
  }
  if (item.state === 'test' && move.to === 'build') {
    return ['Fail the test', 'What failed; the build reads it', 'Fail the test'];
  }
  if (columnIndex(move.to) < columnIndex(item.state)) {
    return [
      `Back to ${stateLabel(move.to)}`,
      `What should change; the ${stateLabel(move.to).toLowerCase()} reads it`,
      'Take it back',
    ];
  }
  return [`Move to ${stateLabel(move.to)}`, 'Why', 'Move'];
}

function moveLabel(item: Item, m: Move): string {
  if (item.state === 'test' && m.to === 'ship') return 'Pass the test';
  if (item.state === 'test' && m.to === 'build') return 'Fail the test';
  if (m.to === 'close') return item.state === 'ship' ? 'Close as done' : "Close as won't do";
  if (columnIndex(m.to) < columnIndex(item.state)) return `Back to ${stateLabel(m.to)}`;
  return `Move to ${stateLabel(m.to)}`;
}

const approveLabel = (station: string) =>
  station === 'plan' ? 'Approve the plan' : station === 'spec' ? 'Approve the spec' : `Approve the ${stationLabel(station).toLowerCase()}`;

/** Closing as won't do: not a next step, so it sits in the page's menu. In Ship, closing is the next step. */
const dropMove = (item: Item) => item.moves.find((m) => m.to === 'close' && item.state !== 'ship' && !isApproval(m)) ?? null;

/**
 * Staff's move to Ship for work done outside the board: from a column before Test,
 * or the tester's pass from Test, then with the pull requests named.
 */
const shipMove = (item: Item) => item.moves.find((m) => m.to === 'ship' && !isApproval(m)) ?? null;

/** Staff's move to Review for work built outside the board: from Plan or Spec. */
const builtMove = (item: Item) =>
  item.moves.find((m) => m.to === 'review' && (item.state === 'plan' || item.state === 'spec') && !isApproval(m)) ?? null;

/**
 * Shipping from a column before Test, or sending work built elsewhere to Review, is no next step:
 * each sits in the page's menu.
 */
const outOfTurn = (item: Item, m: Move) =>
  (m.to === 'ship' && item.state !== 'test') || m === builtMove(item);

/** A move that goes on through the columns, as against one back or out of them. */
const forward = (item: Item, m: Move) => m.to !== 'close' && columnIndex(m.to) > columnIndex(item.state);

/** The conversation is what matters while the chat validates the report. */
const talking = (item: Item) => item.state === 'plan' && stationRun(item, 'triage')?.verdict !== 'pass';

/** A link holds only the build: it can be added until the item leaves Build. */
/** The board splits an item by hand in Build only, never a part. */
const maySplit = (item: Item) => item.state === 'build' && item.partOf == null;

const mayWait = (item: Item) => item.parts.length === 0 && ['plan', 'spec', 'build'].includes(item.state);

interface Actions {
  open: (key: string) => void;
  openArtifact: (id: string) => void;
  reload: () => void;
  move: (m: Move) => void;
  sendBack: (station: string) => void;
  runAgain: (station: string) => void;
  skip: (station: string) => void;
  unblock: (w: WaitLink) => void;
  block: () => void;
  editThinking: (t: Thinking) => void;
  clearThinking: (t: Thinking) => void;
  openStation: (station: string) => void;
  /** Resolves true when the answer was taken. */
  answerDecision: (d: Decision, reply: DecisionReply) => Promise<boolean>;
  /** Takes the recommended option of each of [decisions] that has one, after asking. */
  takeRecommended: (decisions: Decision[]) => void;
  setEpic: () => void;
  removeEpic: () => void;
  /** Report a problem with it. */
  followUp: () => void;
  moveProject: () => void;
  moveSpace: () => void;
  setPriority: () => void;
  editLabels: () => void;
}

/** Below this the side column is a tab; as `.item-columns` in styles.css. */
const sideColumn = '(min-width: 1100px)';

/** The tabs in earlier versions, so an address that names one still opens its content. */
const formerTabs: Record<string, string> = {
  parts: 'overview',
  decisions: 'overview',
  stations: 'activity',
  timeline: 'activity',
};

function ItemContent({
  item,
  staff,
  busy,
  family,
  projectNames,
  on,
}: {
  item: Item;
  staff: boolean;
  busy: boolean;
  family: Item['parts'];
  projectNames: Record<string, string>;
  on: Actions;
}) {
  const [params, setParams] = useSearchParams();
  const wide = useMedia(sideColumn);
  const contract = item.contract;
  const conversation = (
    <ConversationPanel
      key={`conversation-${item.key}`}
      itemKey={item.key}
      onItemChanged={on.reload}
      hint={
        talking(item)
          ? 'The thrum assistant talks this through with the reporter, checks it against the code, and writes it up when it is clear.'
          : null
      }
    />
  );
  const decisions = staff ? item.decisions : [];
  // Those staff must answer; the board settles the sort's others by itself.
  const openDecisions = decisions.filter(awaitsStaff).length;
  const reviewed = new Set(item.moves.filter(isApproval).flatMap((m) => m.requires));
  const offered = item.reruns.filter((s) => !reviewed.has(s));
  const runAgainMenu =
    offered.length > 0 ? (
      <Menu
        icon={RotateCcw}
        label="Run a station again"
        testId="stations.runAgain"
        entries={offered.map((s) => ({
          label: stationRun(item, s) == null ? `Run the ${stationLabel(s).toLowerCase()}` : `Run the ${stationLabel(s).toLowerCase()} again`,
          onSelect: () => on.runAgain(s),
        }))}
      />
    ) : null;
  const hasParts = item.parts.length > 0 || family.length > 0;
  // Open ones come first in Overview, as what needs the reader; answered ones after the parts.
  const decisionsPanel = (
    <Panel title="Decisions" count={openDecisions > 0 ? openDecisions : decisions.length} testId="item.decisions">
      <div className="stack">
        {openDecisions > 0 && (
          <p className="muted small">
            A station asks you to choose. A blocking one holds its station until you answer; the others are answered
            before approving.
          </p>
        )}
        <ItemDecisions
          decisions={decisions}
          busy={busy}
          onAnswer={on.answerDecision}
          onTakeRecommended={on.takeRecommended}
        />
      </div>
    </Panel>
  );
  // Three tabs: what the item is and asks, the talk, and what happened to it.
  const tabs: TabEntry[] = [
    {
      id: 'overview',
      label: 'Overview',
      icon: FileText,
      ...(openDecisions > 0 ? { count: openDecisions, alert: true } : {}),
    },
    { id: 'conversation', label: 'Conversation', icon: MessagesSquare },
    { id: 'activity', label: 'Activity', icon: Activity, count: item.timeline.length },
    ...(wide ? [] : [{ id: 'details', label: 'Details', icon: Info }]),
  ];
  // What needs the reader opens first, until they choose a tab; the choice lives in the address.
  const firstTab = talking(item) && openDecisions === 0 ? 'conversation' : 'overview';
  const chosen = params.get('tab');
  const named = chosen != null ? (formerTabs[chosen] ?? chosen) : null;
  const tab = tabs.some((t) => t.id === named) ? named! : firstTab;
  const selectTab = (id: string) =>
    setParams(
      (now) => {
        now.set('tab', id);
        return now;
      },
      { replace: true },
    );
  const side = <ItemSide item={item} staff={staff} busy={busy} on={on} />;
  return (
    <div className="item-page">
      <ItemHeader item={item} staff={staff} />
      <div className="item-columns">
        <div className="item-main">
          <NextStep
            item={item}
            staff={staff}
            busy={busy}
            openDecisions={tab === 'overview' ? 0 : openDecisions}
            onDecisions={() => selectTab('overview')}
            on={on}
          />
          <div className="tabbed">
            <Tabs tabs={tabs} active={tab} onSelect={selectTab} label="About this item" idPrefix="item" testId="item.tab" />
            <TabPanel id="overview" active={tab} idPrefix="item">
              {openDecisions > 0 && decisionsPanel}
              <Panel title="Description" testId="item.description">
                {item.body.trim() ? (
                  <Clamp>
                    <MarkdownText text={item.body} />
                  </Clamp>
                ) : (
                  <p className="muted small">No description.</p>
                )}
              </Panel>
              {contract && (
                <Panel title="Contract" testId="item.contract">
                  <Clamp>
                    <ContractPart title="Directive" text={contract.directive} />
                    <ContractPart title="Context" text={contract.context} />
                    <ContractPart title="Verification" text={contract.verification} />
                  </Clamp>
                </Panel>
              )}
              {/* What the last verify saved, to judge the item by. */}
              <ItemEvidence item={item} />
              {/* What the spec named of the product's features and what verify proved. */}
              {staff && <ItemFeatures itemKey={item.key} />}
              {/* What each review found and what became of it. */}
              {staff && <ItemReviewFindings itemKey={item.key} />}
              {hasParts && (
                <Panel title={item.parts.length > 0 ? 'Parts' : `Parts of ${item.partOf?.key}`} count={family.length}>
                  <div className="stack">
                    {item.parts.length > 0 && (
                      <p className="muted small">
                        Its work is in its parts, one pull request each; it follows them. It goes to Test with the last one
                        merged, and a tester passes it here.
                      </p>
                    )}
                    <div className="stack tight">
                      {family.map((p) => (
                        <PartRow
                          key={p.key}
                          part={p}
                          siblings={family}
                          highlighted={p.key === item.key}
                          onOpen={p.key === item.key ? undefined : () => on.open(p.key)}
                        />
                      ))}
                    </div>
                    <PartsGraph
                      parts={family}
                      highlight={item.parts.length === 0 ? item.key : null}
                      onOpen={(k) => {
                        if (k !== item.key) on.open(k);
                      }}
                    />
                  </div>
                </Panel>
              )}
              {decisions.length > 0 && openDecisions === 0 && decisionsPanel}
            </TabPanel>
            <TabPanel id="conversation" active={tab} idPrefix="item">
              <Panel title="Conversation">{conversation}</Panel>
            </TabPanel>
            <TabPanel id="activity" active={tab} idPrefix="item">
              {(item.stations.length > 0 || item.jobs.length > 0 || runAgainMenu) && (
                <Panel title="Stations" trailing={runAgainMenu} flush>
                  <Stations item={item} onOpenArtifact={on.openArtifact} />
                </Panel>
              )}
              {staff && item.thinking.length > 0 && (
                <Panel title="Thinking" flush>
                  <ThinkingList item={item} busy={busy} on={on} />
                </Panel>
              )}
              <Panel title="Timeline" count={item.timeline.length}>
                <TimelineView
                  entries={item.timeline}
                  onOpenArtifact={on.openArtifact}
                  onReviewLesson={staff ? on.openStation : undefined}
                  projectNames={projectNames}
                />
              </Panel>
            </TabPanel>
            {!wide && (
              <TabPanel id="details" active={tab} idPrefix="item">
                {side}
              </TabPanel>
            )}
          </div>
        </div>
        {wide && (
          <aside className="item-side" aria-label="Details">
            {side}
          </aside>
        )}
      </div>
    </div>
  );
}

/** The item at a glance, framed: what it is, where it stands in the life cycle, its column's stations. */
function ItemHeader({ item, staff }: { item: Item; staff: boolean }) {
  const working = workingJob(item.jobs);
  return (
    <header className="panel item-head">
      <div className="item-head-main">
        <div className="wrap">
          <span data-testid="item.state">
            <StateTag state={item.state} />
          </span>
          <Tag icon={kindIcon(item.kind)}>{humanize(item.kind)}</Tag>
          {working == null && item.waiting && (
            <span data-testid="item.waiting">
              <WaitingTag waiting={item.waiting} needsYou={item.needsYou} />
            </span>
          )}
          {item.driven && (
            <Tag
              icon={Terminal}
              tone="primary"
              testId="item.driven"
              title={`No runner takes its jobs until ${item.driven.until.toLocaleString()}, unless their work renews it`}
            >
              Driven from {item.driven.by}'s session
            </Tag>
          )}
          {working == null &&
            item.waiting?.kind === 'merge' &&
            item.links
              .filter((l) => l.kind === 'pull_request')
              .map((l) => (
                <a
                  key={l.url}
                  href={l.url}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="small strong"
                  title={l.title ?? 'The pull request to merge'}
                  data-testid={`item.merge.${pullRequestLabel(l.url)}`}
                >
                  <GitMerge size={13} aria-hidden /> {pullRequestLabel(l.url)}
                </a>
              ))}
          {working == null && item.waiting?.board && !item.waiting.board.merges && (
            // Why the board leaves this merge to staff.
            <span className="small" data-testid="item.boardMerge">
              {boardMergeLabel(item.waiting)}
            </span>
          )}
          {item.outcome && (
            <span data-testid="item.outcome">
              <OutcomeTag outcome={item.outcome} />
            </span>
          )}
          {item.duplicateOf && (
            <span data-testid="item.duplicateBadge">
              <Tag icon={Copy} tone="outline">
                Duplicate
              </Tag>
            </span>
          )}
        </div>
        <h2 className="item-title">{item.title}</h2>
        {working && <WorkingLine job={working} drivenBy={item.driven?.by ?? null} testId="item.working" />}
      </div>
      <LifeCycle item={item} />
      {item.columnStations.length > 0 && <ColumnSteps item={item} staff={staff} />}
    </header>
  );
}

/** Every column of the life cycle: those behind it done, its own marked in its colour. */
function LifeCycle({ item }: { item: Item }) {
  const at = columnIndex(item.state);
  const dropped = item.state === 'close' && item.outcome !== 'done';
  return (
    <ol className="life-cycle" data-testid="item.lifeCycle">
      {lifecycleStates.map((state, i) => {
        const place = i === at ? 'current' : i < at && !dropped ? 'done' : 'ahead';
        return (
          <li
            key={state}
            className={place}
            style={place === 'current' ? ({ '--tone': toneColor(`state-${state}` as Tone) } as CSSProperties) : undefined}
            aria-current={place === 'current' ? 'step' : undefined}
          >
            <span className="life-mark">{place === 'done' && <Check size={11} strokeWidth={3} aria-hidden />}</span>
            <span className="life-name">{stateLabel(state)}</span>
          </li>
        );
      })}
    </ol>
  );
}

/**
 * The one place to act on the item, as a pull request's merge box: the open decisions, a held
 * station, what waits for approval and the moves the caller may make. Nothing to do, no box.
 */
function NextStep({
  item,
  staff,
  busy,
  openDecisions,
  onDecisions,
  on,
}: {
  item: Item;
  staff: boolean;
  busy: boolean;
  /** Those not in view yet; the Decisions tab shows them itself. */
  openDecisions: number;
  onDecisions: () => void;
  on: Actions;
}) {
  const held = staff && item.waiting?.kind === 'held' ? item.waiting.station : null;
  const approvals = item.moves.filter(isApproval);
  const others = item.moves.filter((m) => !isApproval(m) && m !== dropMove(item) && !outOfTurn(item, m));
  if (held == null && approvals.length === 0 && others.length === 0 && openDecisions === 0) return null;
  return (
    <Panel title="Next step" icon={Forward} tone={item.needsYou ? 'attention' : undefined} flush testId="item.nextStep">
      {openDecisions > 0 && (
        <div className="next-row">
          <span className="next-text">
            {openDecisions === 1 ? 'A station asks you to choose.' : `Stations ask you to make ${openDecisions} choices.`}
          </span>
          <button className="btn tonal" onClick={onDecisions} data-testid="item.nextStep.decisions">
            <ListChecks size={18} aria-hidden /> Open the decisions
          </button>
        </div>
      )}
      {held != null && (
        <div className="next-row">
          <span className="next-text">
            The {stationLabel(held).toLowerCase()} is held: {verdictLabel(item.waiting?.verdict ?? 'fail').toLowerCase()}.
          </span>
          <div className="wrap">
            <button className="btn tonal" disabled={busy} onClick={() => on.runAgain(held)} data-testid="held.runAgain">
              <RotateCcw size={18} aria-hidden /> Run again
            </button>
            <button className="btn outlined" disabled={busy} onClick={() => on.sendBack(held)} data-testid="held.sendBack">
              <Undo2 size={18} aria-hidden /> Send back
            </button>
            <button className="btn outlined" disabled={busy} onClick={() => on.skip(held)} data-testid="held.skip">
              <SkipForward size={18} aria-hidden /> Skip
            </button>
          </div>
        </div>
      )}
      {approvals.flatMap((m) =>
        m.requires.map((station) => (
          <Review key={`${m.to}-${station}`} item={item} move={m} station={station} busy={busy} on={on} />
        )),
      )}
      {others.length > 0 && (
        <div className="next-row">
          <div className="wrap">
            {others.map((m) => (
              <button
                key={m.to}
                className={`btn ${forward(item, m) ? 'tonal' : 'outlined'}`}
                disabled={busy}
                onClick={() => on.move(m)}
                title={m.reason ? 'It asks why' : undefined}
                data-testid={`move.${m.to}`}
              >
                {moveLabel(item, m)}
                {m.reason ? '…' : ''}
              </button>
            ))}
          </div>
        </div>
      )}
    </Panel>
  );
}

/** A property of the item, with its edit button for staff. */
function Fact({
  label,
  children,
  testId,
  edit,
  busy,
}: {
  label: string;
  children: ReactNode;
  testId?: string;
  edit?: { label: string; onClick: () => void; testId: string } | null;
  busy?: boolean;
}) {
  return (
    <div className="fact">
      <dt>{label}</dt>
      <dd data-testid={testId}>{children}</dd>
      {edit && <IconButton icon={Pencil} size={14} label={edit.label} disabled={busy} onClick={edit.onClick} testId={edit.testId} />}
    </div>
  );
}

/** What stays in view whichever tab is open: the item's properties, what it is tied to, its links and context. */
function ItemSide({ item, staff, busy, on }: { item: Item; staff: boolean; busy: boolean; on: Actions }) {
  const top = staff && item.partOf == null;
  const related =
    item.partOf != null ||
    item.epic != null ||
    staff ||
    item.followsUp != null ||
    item.followUps.length > 0 ||
    item.canFollowUp ||
    item.duplicateOf != null ||
    item.duplicates.length > 0;
  return (
    <>
      <Panel title="Details" testId="item.meta">
        <dl className="facts-list">
          <Fact
            label="Project"
            testId="item.project"
            busy={busy}
            edit={top ? { label: 'Move to project…', onClick: on.moveProject, testId: 'item.moveProject' } : null}
          >
            {item.project.name}
          </Fact>
          <Fact
            label="Space"
            testId="item.space"
            busy={busy}
            edit={top ? { label: 'Move to space…', onClick: on.moveSpace, testId: 'item.moveSpace' } : null}
          >
            {item.space?.name ?? 'Internal'}
          </Fact>
          {item.reporter && <Fact label="Reporter">{item.reporter.name}</Fact>}
          <Fact label="Filed">{formatTime(item.createdAt)}</Fact>
          {/* A part says its branch with its stack; a parent builds nothing. */}
          {item.branch && item.partOf == null && item.parts.length === 0 && (
            <Fact label="Branch" testId="item.branch">
              <span className="row tight">
                <GitBranch size={14} aria-hidden /> <span className="mono small">{item.branch}</span>
              </span>
            </Fact>
          )}
        </dl>
        {staff && (
          <dl className="facts-list" data-testid="item.marks">
            <Fact
              label="Priority"
              busy={busy}
              edit={top ? { label: 'Set priority…', onClick: on.setPriority, testId: 'item.priority' } : null}
            >
              {item.priority ? <PriorityTag priority={item.priority} /> : <span className="muted">None</span>}
              {item.partOf && <span className="small muted"> its parent&apos;s</span>}
            </Fact>
            <Fact
              label="Labels"
              busy={busy}
              edit={{ label: 'Edit labels…', onClick: on.editLabels, testId: 'item.labels' }}
            >
              {item.labels.length > 0 ? (
                <span className="wrap tight">
                  {item.labels.map((l) => (
                    <Tag key={l} icon={Tags}>
                      {l}
                    </Tag>
                  ))}
                </span>
              ) : (
                <span className="muted">None</span>
              )}
            </Fact>
          </dl>
        )}
      </Panel>
      {related && (
        <Panel title="Related" flush testId="item.related">
          <div className="side-rows">
            {item.partOf && <PartOfCard item={item} partOf={item.partOf} onOpen={on.open} />}
            <ItemEpic item={item} staff={staff} busy={busy} onOpen={on.open} onSet={on.setEpic} onRemove={on.removeEpic} />
            <FollowUps item={item} busy={busy} onOpen={on.open} onReport={on.followUp} />
            <Duplicates item={item} onOpen={on.open} />
          </div>
        </Panel>
      )}
      {(item.blockedBy.length > 0 || (staff && mayWait(item))) && (
        <Panel
          title="Waits for"
          flush
          count={item.blockedBy.length > 0 ? item.blockedBy.length : undefined}
          trailing={
            staff && mayWait(item) ? (
              <IconButton icon={Link2} size={16} label="Wait for an item" disabled={busy} onClick={on.block} testId="item.block" />
            ) : null
          }
        >
          <Waits item={item} staff={staff} busy={busy} on={on} />
        </Panel>
      )}
      {item.links.length > 0 && (
        <Panel title="Links" count={item.links.length} flush>
          <div className="side-rows">
            {item.links.map((l) => (
              <LinkRow key={l.url} link={l} />
            ))}
          </div>
        </Panel>
      )}
      {Object.keys(item.context).length > 0 && (
        <Panel title="Captured context">
          <dl className="facts-list stacked">
            {Object.entries(item.context).map(([k, v]) => (
              <Fact key={k} label={k}>
                {v}
              </Fact>
            ))}
          </dl>
        </Panel>
      )}
    </>
  );
}

/** The column's stations in the order they run, each done, running, held or next. */
function ColumnSteps({ item, staff }: { item: Item; staff: boolean }) {
  const toast = useToast();
  const held = item.waiting?.kind === 'held' ? item.waiting.station : null;
  const command = staff ? sessionCommand(item) : null;
  const step = (s: string) => {
    const job = openJob(item, s);
    const run = stationRun(item, s);
    let icon: LucideIcon;
    let tone: Tone;
    let note: string;
    if (job && isRunning(job)) [icon, tone, note] = [RefreshCw, 'primary', 'running'];
    else if (job) [icon, tone, note] = [Clock, 'primary', 'queued'];
    else if (held === s) [icon, tone, note] = [Hand, 'error', verdictLabel(item.waiting?.verdict ?? 'fail')];
    else if (run?.verdict === 'pass') [icon, tone, note] = [CircleCheck, 'verdict-pass', 'done'];
    else [icon, tone, note] = [CircleDashed, 'outline', 'next'];
    const Icon = icon;
    return (
      <span className="step" style={{ '--tone': toneColor(tone) } as CSSProperties} data-testid={`step.${s}`}>
        <Icon size={16} aria-hidden />
        {stationLabel(s)} · {note}
      </span>
    );
  };
  return (
    <div className="column-steps">
      <div className="wrap" data-testid="item.steps">
        {item.columnStations.map((s, i) => (
          <span key={s} className="step-wrap">
            {i > 0 && <ArrowRight size={14} className="faint" aria-hidden />}
            {step(s)}
          </span>
        ))}
        {command != null && (
          <button
            className="btn text compact"
            title={`Copies ${command}: paste it in the Claude Code session that should take the station`}
            onClick={() => {
              void navigator.clipboard?.writeText(command).then(() => toast(`Copied ${command}`));
            }}
            data-testid="item.sessionCommand"
          >
            <Terminal size={16} aria-hidden /> Copy for Claude
          </button>
        )}
      </div>
    </div>
  );
}

function PartOfCard({ item, partOf: p, onOpen }: { item: Item; partOf: PartOf; onOpen: (key: string) => void }) {
  const branch = item.branch;
  return (
    <div className="part-of">
      <button className="card row-card" onClick={() => onOpen(p.key)} data-testid="item.partOf">
        <Layers size={20} aria-hidden />
        <span className="row-card-text">
          <span>
            Part {p.number} of {p.key}: {p.title}
          </span>
          <span className="small muted">
            It changes {p.repository} only. It is tested and shipped with {p.key}.
          </span>
        </span>
        <ChevronRight size={20} aria-hidden />
      </button>
      {(p.stack != null || branch != null || p.base != null || p.behind) && (
        <div className="wrap" data-testid="item.stackInfo">
          {p.stack && (
            <Tag icon={Layers} testId="item.stack">
              {partPlace(p)}
            </Tag>
          )}
          {branch && (
            <Tag icon={GitBranch} testId="item.branch">
              on {branch}
            </Tag>
          )}
          <Tag icon={Route} testId="item.base">
            {p.base == null ? 'targets the default branch' : `builds on ${p.base}`}
          </Tag>
          {p.behind && (
            <Tag icon={History} tone="error" testId="item.behind">
              behind: the part below it got new commits
            </Tag>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * What staff review before the flow goes on: the latest plan or spec, with Approve
 * (the move) and Send back (run it again with a comment).
 */
function Review({ item, move, station, busy, on }: { item: Item; move: Move; station: string; busy: boolean; on: Actions }) {
  const run = stationRun(item, station);
  const job = openJob(item, station);
  const canSendBack = item.reruns.includes(station);
  const name = stationLabel(station).toLowerCase();
  // Its open decisions are answered first.
  const unanswered = decisionsBeforeApproving(item, station).length;
  let status;
  if (job) {
    status = (
      <div className="row muted">
        {isRunning(job) ? <NotebookPen size={18} aria-hidden /> : <Clock size={18} aria-hidden />}
        <span>{isRunning(job) ? `The ${name} is being written.` : `The ${name} waits for a runner.`}</span>
      </div>
    );
  } else if (run == null) {
    status = <p>No {name} has been written yet.</p>;
  } else {
    status = (
      <button className="review-open" onClick={() => on.openArtifact(run.artifactId)} data-testid={`review.${station}.open`}>
        <span className="wrap">
          <VerdictTag verdict={run.verdict} />
          <span className="small">{formatTime(run.at)}</span>
          <span className="small link">Open the {name}</span>
        </span>
        <span className="clamp-3">{run.summary}</span>
      </button>
    );
  }
  return (
    <div className="next-row review" data-testid={`review.${station}`}>
      <h4>Review the {name}</h4>
      {status}
      <div className="wrap review-actions">
        <button
          className="btn filled"
          disabled={busy || !move.ready || job != null || unanswered > 0}
          onClick={() => on.move(move)}
          data-testid={`review.${station}.approve`}
        >
          <Check size={18} aria-hidden /> {approveLabel(station)}
        </button>
        {canSendBack && run != null && (
          <button className="btn outlined" disabled={busy} onClick={() => on.sendBack(station)} data-testid={`review.${station}.sendBack`}>
            <Undo2 size={18} aria-hidden /> Send back
          </button>
        )}
        {canSendBack && run == null && job == null && (
          <button className="btn outlined" disabled={busy} onClick={() => on.runAgain(station)} data-testid={`review.${station}.write`}>
            <Play size={18} aria-hidden /> Write the {name}
          </button>
        )}
      </div>
      {!move.ready && run != null && job == null && (
        <p className="small">Only a {name} that passed can be approved; send it back.</p>
      )}
      {move.ready && job == null && unanswered > 0 && (
        <p className="small" data-testid={`review.${station}.unanswered`}>
          {unanswered === 1
            ? `Answer the open decision of the ${name} first.`
            : `Answer the ${unanswered} open decisions of the ${name} first.`}
        </p>
      )}
    </div>
  );
}

function Waits({ item, staff, busy, on }: { item: Item; staff: boolean; busy: boolean; on: Actions }) {
  if (item.blockedBy.length === 0) {
    return <p className="muted small side-note">Nothing. Its build starts once its spec is approved.</p>;
  }
  return (
    <div className="list">
      {item.blockedBy.map((w) => (
        <div key={w.key} className="list-row clickable" data-testid={`wait.${w.key}`}>
          <button className="list-row-main" onClick={() => on.open(w.key)}>
            <span style={{ color: w.reached ? 'var(--primary)' : 'var(--tertiary)' }}>
              {w.reached ? <CircleCheck size={20} aria-hidden /> : <Hourglass size={20} aria-hidden />}
            </span>
            <span className="row-card-text">
              <span>
                {w.key} {w.title}
              </span>
              <span className="small muted">
                {untilLabel(w.until)} · {w.state === 'close' ? 'it is closed' : `it is in ${stateLabel(w.state).toLowerCase()}`}
                {w.reached ? ' · met' : ''}
                {w.via != null ? ` · through ${w.via}` : ''}
              </span>
              {/* Who made the link and why: a plan or spec may declare one. */}
              {waitSetByLabel(w) != null && (
                <span className="small muted" data-testid={`wait-by.${w.key}`}>
                  {waitSetByLabel(w)}
                  {w.reason ? `: ${w.reason}` : ''}
                </span>
              )}
            </span>
          </button>
          {staff && !w.reached && w.via == null && (
            <button className="btn text" disabled={busy} onClick={() => on.unblock(w)} data-testid={`unblock.${w.key}`}>
              Drop
            </button>
          )}
        </div>
      ))}
    </div>
  );
}

function Stations({ item, onOpenArtifact }: { item: Item; onOpenArtifact: (id: string) => void }) {
  if (item.stations.length === 0 && item.jobs.length === 0) {
    return <p className="small side-note">No station has run on this item yet.</p>;
  }
  return (
    <div className="list">
      {item.jobs.map((j) => (
        <div key={`job-${j.station}`} className="list-row">
          {isRunning(j) ? <RefreshCw size={20} aria-hidden /> : <Clock size={20} aria-hidden />}
          <span className="row-card-text">
            <span>{stationLabel(j.station)}</span>
            <span className="small muted">{isRunning(j) ? 'Running on a runner' : 'Waiting for a runner'}</span>
          </span>
        </div>
      ))}
      {item.stations.map((r) => (
        <button key={r.station} className="list-row clickable" onClick={() => onOpenArtifact(r.artifactId)} data-testid={`station.${r.station}`}>
          <FileText size={20} aria-hidden />
          <span className="row-card-text">
            <span className="wrap">
              <span>{stationLabel(r.station)}</span>
              <VerdictTag verdict={r.verdict} />
              {r.approved && (
                <Tag icon={BadgeCheck} tone="primary">
                  approved
                </Tag>
              )}
            </span>
            <span className="small muted clamp-2">{r.summary}</span>
          </span>
        </button>
      ))}
    </div>
  );
}

/** Staff: each station that runs on this item, what its next run gets, where it came from, and the override. */
function ThinkingList({ item, busy, on }: { item: Item; busy: boolean; on: Actions }) {
  const none = "runner's default";
  return (
    <div className="list">
      {item.thinking.map((t) => (
        <div key={t.station} className="list-row" data-testid={`thinking.${t.station}`}>
          <span className="row-card-text">
            <span className="wrap">
              <span>{stationLabel(t.station)}</span>
              <strong data-testid={`thinking.value.${t.station}`}>
                {t.model ?? none} · {t.effort ?? none}
              </strong>
              {t.capped && (
                <Tag icon={ArrowUpToLine} tone="tertiary" testId={`thinking.capped.${t.station}`}>
                  capped by the step
                </Tag>
              )}
            </span>
            <span className="small muted" data-testid={`thinking.by.${t.station}`}>
              {[thinkingSource(t), t.ask && !isEmptyChoice(t.ask) ? `asked ${describeChoice(t.ask, "the step's")}` : null]
                .filter(Boolean)
                .join(' · ')}
            </span>
          </span>
          {hasOverride(t) && (
            <IconButton
              icon={Eraser}
              label="Clear your choice"
              disabled={busy}
              onClick={() => on.clearThinking(t)}
              testId={`thinking.clear.${t.station}`}
            />
          )}
          <IconButton
            icon={SlidersHorizontal}
            label="Choose the model and effort"
            disabled={busy}
            onClick={() => on.editThinking(t)}
            testId={`thinking.edit.${t.station}`}
          />
        </div>
      ))}
    </div>
  );
}

function ContractPart({ title, text }: { title: string; text: string }) {
  return (
    <div className="contract-part">
      <h4>{title}</h4>
      {text.trim() ? <MarkdownText text={text} /> : <p>—</p>}
    </div>
  );
}
