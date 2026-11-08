// An item's timeline: one sentence per entry (the kinds of docs/api.md).

import {
  ArrowRight,
  Ban,
  Building,
  ChevronRight,
  Circle,
  CircleX,
  Clock,
  Copy,
  CheckCheck,
  DollarSign,
  ExternalLink,
  FileText,
  Flag,
  FolderInput,
  GitMerge,
  Hand,
  Hourglass,
  Lightbulb,
  MessageCircle,
  MessageCircleQuestionMark,
  MessageSquareReply,
  MessageSquareWarning,
  NotebookPen,
  RotateCcw,
  Route,
  SkipForward,
  SlidersHorizontal,
  Split,
  Tags,
  Target,
  TimerOff,
  TriangleAlert,
  Undo2,
  Unlink,
  History,
  type LucideIcon,
} from 'lucide-react';
import {
  actorName,
  entryInt,
  entryStr,
  entryStrings,
  humanize,
  outcomeLabel,
  stateLabel,
  stationLabel,
  untilLabel,
  verdictLabel,
  type Entry,
  type Json,
} from '../../api/models';
import { formatTime, formatUsd } from '../../shared/lib/format';
import { MarkdownText, Tag, VerdictTag, toneColor, verdictTone } from '../../shared/ui/common';

/** The icon and sentence for one timeline entry, plus an optional second line. */
export interface EntryText {
  icon: LucideIcon;
  text: string;
  note?: string | null;
}

const stateOf = (e: Entry, key: string) => stateLabel(entryStr(e, key) ?? '?');
const stationOf = (e: Entry) => stationLabel(entryStr(e, 'station') ?? 'station');
const reasonNote = (r: string | null) => (r ? `Reason: ${r}` : null);

/** [projectNames] maps the org's project slugs to their names; an unknown slug shows as itself. */
export function describeEntry(e: Entry, projectNames: Record<string, string> = {}): EntryText {
  // The board's sort sets marks as the system: say so, with how sure it was.
  const bySort = entryStr(e, 'by') === 'sort';
  const who = bySort ? 'The sort' : actorName(e.actor);
  const sure = sureNote(e);
  const project = (key: string) => {
    const slug = entryStr(e, key) ?? '?';
    return projectNames[slug] ?? slug;
  };
  switch (e.kind) {
    case 'filed':
      return { icon: Flag, text: `${who} filed this item in ${stateOf(e, 'state')}` };
    case 'moved': {
      const approved = e.data['approved'];
      const reason = entryStr(e, 'reason');
      const outcome = entryStr(e, 'outcome');
      const follows = entryStr(e, 'follows');
      const duplicateOf = entryStr(e, 'duplicate_of');
      const notes = [
        approved && typeof approved === 'object' && Object.keys(approved).length > 0
          ? `Approved the ${Object.keys(approved).map((k) => stationLabel(k).toLowerCase()).join(' and ')}`
          : null,
        reason ? `Reason: ${reason}` : null,
        outcome != null ? `Closed as ${outcomeLabel(outcome).toLowerCase()}` : null,
        follows != null ? `It follows ${follows}` : null,
        duplicateOf != null ? `A duplicate of ${duplicateOf}` : null,
      ].filter(Boolean);
      return {
        icon: ArrowRight,
        text: `${who} moved it from ${stateOf(e, 'from')} to ${stateOf(e, 'to')}`,
        note: notes.length > 0 ? notes.join(' · ') : null,
      };
    }
    case 'skipped':
      return {
        icon: SkipForward,
        text: `${who} skipped the ${stationOf(e).toLowerCase()}`,
        note: reasonNote(entryStr(e, 'reason')),
      };
    case 'sent_back': {
      const feedback = entryStr(e, 'feedback');
      return {
        icon: Undo2,
        text: `${who} sent the ${stationOf(e).toLowerCase()} back`,
        note: feedback ? `Feedback: ${feedback}` : null,
      };
    }
    case 'move_started':
      return {
        icon: Hourglass,
        text: `Moving from ${stateOf(e, 'from')} to ${stateOf(e, 'to')}: the ${stationOf(e).toLowerCase()} gate started`,
      };
    case 'move_held':
      return {
        icon: Hand,
        text:
          `The ${stationOf(e).toLowerCase()} gate held the move to ${stateOf(e, 'to')}: ` +
          verdictLabel(entryStr(e, 'verdict') ?? '?'),
      };
    case 'overridden':
      return {
        icon: Ban,
        text: `${who} overrode the ${stationOf(e).toLowerCase()} gate: ${stateOf(e, 'from')} → ${stateOf(e, 'to')}`,
        note: entryStr(e, 'reason') == null ? null : `Reason: ${entryStr(e, 'reason')}`,
      };
    case 'move_cancelled':
      return {
        icon: CircleX,
        text: `${who} cancelled the move from ${stateOf(e, 'from')} to ${stateOf(e, 'to')}`,
        note: reasonNote(entryStr(e, 'reason')),
      };
    case 'job_queued': {
      const mode = entryStr(e, 'mode');
      return { icon: Clock, text: `${stationOf(e)} job queued${mode == null ? '' : ` (${mode})`}` };
    }
    case 'job_requeued':
      return { icon: RotateCcw, text: `${stationOf(e)} job put back in the queue` };
    case 'job_expired':
      return { icon: TimerOff, text: `${stationOf(e)} job expired` };
    case 'cap_reached': {
      const spent = entryInt(e, 'spent_usd_micros');
      const cap = entryInt(e, 'cap_usd_micros');
      return {
        icon: DollarSign,
        text: `Monthly cap reached: the ${stationOf(e).toLowerCase()} station did not run`,
        note: spent == null || cap == null ? null : `Spent ${formatUsd(spent)} of ${formatUsd(cap)} this month`,
      };
    }
    case 'artifact':
      if (entryStr(e, 'station') === 'sort') {
        return { icon: Tags, text: `The sort: ${verdictLabel(entryStr(e, 'verdict') ?? '?')}`, note: entryStr(e, 'summary') };
      }
      return { icon: FileText, text: `${stationOf(e)} station: ${verdictLabel(entryStr(e, 'verdict') ?? '?')}` };
    case 'comment':
      return { icon: MessageCircle, text: `${who} commented` };
    case 'contract':
      return { icon: NotebookPen, text: `${who} edited the contract` };
    case 'project':
      return { icon: FolderInput, text: `${who} moved it from ${project('from')} to ${project('to')}` };
    case 'space':
      // Staff only: the spaces' names, none for internal.
      return {
        icon: Building,
        text: `${who} moved it from ${entryStr(e, 'from') ?? 'internal'} to ${entryStr(e, 'to') ?? 'internal'}`,
        note: reasonNote(entryStr(e, 'reason')),
      };
    case 'priority':
      // Staff only.
      return {
        icon: Flag,
        text: `${who} set the priority from ${entryStr(e, 'from') ?? '?'} to ${entryStr(e, 'to') ?? '?'}`,
        note: bySort ? sure : reasonNote(entryStr(e, 'reason')),
      };
    case 'labels': {
      // Staff only.
      const added = entryStrings(e, 'added');
      const removed = entryStrings(e, 'removed');
      const parts = [
        added.length > 0 ? `added ${added.join(', ')}` : null,
        removed.length > 0 ? `removed ${removed.join(', ')}` : null,
      ].filter(Boolean);
      const group = entryStr(e, 'group');
      return {
        icon: Tags,
        text: parts.length > 0 ? `${who} ${parts.join(' and ')} as labels` : `${who} kept the ${group ?? ''} labels`,
        note: bySort ? sure : group != null ? `Answered the sort's ${group} question` : null,
      };
    }
    case 'lesson_proposed':
      return {
        icon: Lightbulb,
        text: `The ${stationOf(e).toLowerCase()} station proposed a lesson: “${entryStr(e, 'text') ?? ''}”`,
        note: 'It reaches the station only once staff accept it.',
      };
    case 'forge': {
      const ignored = entryStr(e, 'ignored');
      const event = (entryStr(e, 'event') ?? 'event').replaceAll('.', ' ');
      const notes = [
        entryStr(e, 'via') === 'sync' ? 'Seen by the history sync' : null,
        ignored != null ? `Ignored: ${ignored}` : null,
      ].filter(Boolean);
      return {
        icon: GitMerge,
        text: `GitHub: ${humanize(event).toLowerCase()}`,
        note: notes.length > 0 ? notes.join(' · ') : null,
      };
    }
    case 'split': {
      const parts = e.data['parts'];
      const list = Array.isArray(parts) ? parts : [];
      const n = list.length;
      return {
        icon: Split,
        text: `${who} split it into ${n} part${n === 1 ? '' : 's'}`,
        note: Array.isArray(parts)
          ? list
              .filter((p): p is Record<string, unknown> => typeof p === 'object' && p !== null)
              .map((p) => `${String(p['key'])} ${p['repository'] == null ? '' : String(p['repository'])}`.trim())
              .join(' · ')
          : null,
      };
    }
    case 'blocked':
      return {
        icon: Hourglass,
        text: `${who} made its build wait for ${entryStr(e, 'by') ?? '?'} ${untilLabel(entryStr(e, 'until') ?? 'merged')}`,
      };
    case 'unblocked':
      return {
        icon: Unlink,
        text: `${who} dropped its wait for ${entryStr(e, 'by') ?? '?'}`,
        note: reasonNote(entryStr(e, 'reason')),
      };
    case 'thinking':
      return describeThinking(e, who, sure);
    // Epics: added and removed are on both timelines, the epic's and the member's.
    case 'epic_added':
      return { icon: Target, text: `${who} added ${entryStr(e, 'member') ?? '?'} to the epic ${entryStr(e, 'epic') ?? '?'}` };
    case 'epic_removed':
      return {
        icon: Unlink,
        text: `${who} took ${entryStr(e, 'member') ?? '?'} out of the epic ${entryStr(e, 'epic') ?? '?'}`,
        note: reasonNote(entryStr(e, 'reason')),
      };
    // Follow-ups: on both timelines, the origin's and the follow-up's.
    case 'follow_up': {
      const version = entryStr(e, 'released_version');
      // A report triage or staff ruled a duplicate of an item closed as done.
      if (e.data['possible_regression'] === true) {
        return {
          icon: TriangleAlert,
          text: `${entryStr(e, 'follow_up') ?? '?'} may be a regression of ${entryStr(e, 'origin') ?? '?'}`,
          note: version ? `Reported after ${version}` : null,
        };
      }
      return {
        icon: MessageSquareWarning,
        text: `${who} reported a problem with ${entryStr(e, 'origin') ?? '?'} ${version ? `after ${version}` : 'since it shipped'}: ${entryStr(e, 'follow_up') ?? '?'}`,
      };
    }
    // Duplicates: on both timelines, the duplicate's and the original's.
    case 'duplicate':
      return {
        icon: Copy,
        text: `${entryStr(e, 'item') ?? '?'} was closed as a duplicate of ${entryStr(e, 'original') ?? '?'}`,
        note: entryStr(e, 'by') === 'triage' ? 'Ruled by the triage' : `Ruled by ${who}`,
      };
    case 'duplicate_suspected':
      return {
        icon: Copy,
        text: `The triage suspects ${entryStr(e, 'item') ?? '?'} duplicates ${entryStr(e, 'original') ?? '?'}`,
        note: 'Staff decide.',
      };
    case 'epic_closed':
      return { icon: Ban, text: `${who} closed the epic as won't do`, note: reasonNote(entryStr(e, 'reason')) };
    case 'epic_reopened': {
      const because = entryStr(e, 'because');
      if (because === 'member_reopened') return { icon: RotateCcw, text: 'The epic reopened because a member reopened' };
      if (because === 'member_added') return { icon: RotateCcw, text: 'The epic reopened because a member was added' };
      return { icon: RotateCcw, text: `${who} reopened the epic`, note: reasonNote(entryStr(e, 'reason')) };
    }
    case 'decision_asked': {
      const station = entryStr(e, 'station');
      return {
        icon: MessageCircleQuestionMark,
        text: `${station == null ? 'A station' : `The ${stationLabel(station).toLowerCase()}`} asked: “${entryStr(e, 'question') ?? ''}”`,
        note: e.data['blocking'] === true ? 'The station waits for the answer.' : 'It is answered before approving.',
      };
    }
    case 'decision_answered': {
      // `by` is a name, or `{name}` as a decision's answer carries it.
      const by = e.data['by'];
      const byName = typeof by === 'string' ? by : by != null && typeof by === 'object' ? (by as Json)['name'] : null;
      const name = typeof byName === 'string' && byName ? byName : who;
      return {
        icon: MessageSquareReply,
        text: `${name} answered “${entryStr(e, 'question') ?? ''}”`,
        note: `Answer: ${entryStr(e, 'answer') ?? '?'}`,
      };
    }
    case 'behind':
      return {
        icon: History,
        text: `${entryStr(e, 'by') ?? 'The part it stacks on'}, which it builds on, got new commits`,
        note: 'Its next build merges them in.',
      };
    case 'caught_up':
      return { icon: CheckCheck, text: 'Its build passed with the commits of the part below it' };
    case 'retargeted':
      return {
        icon: Route,
        text:
          `${entryStr(e, 'by') ?? 'The part below it'} was merged: its pull request now targets ` +
          (entryStr(e, 'to') ?? 'the default branch'),
        note: entryStr(e, 'from') == null ? null : `It targeted ${entryStr(e, 'from')}`,
      };
    case 'retarget_skipped':
      return {
        icon: TriangleAlert,
        text: `${entryStr(e, 'by') ?? 'The part below it'} was merged; the board did not point its pull request at the default branch`,
        note: `Reason: ${entryStr(e, 'reason') ?? '?'} · Retarget it by hand.`,
      };
    case 'retarget_failed':
      return {
        icon: TriangleAlert,
        text: `${entryStr(e, 'by') ?? 'The part below it'} was merged; GitHub refused to point its pull request at the default branch`,
        note: `GitHub said: ${entryStr(e, 'error') ?? '?'} · Retarget it by hand.`,
      };
    default:
      return { icon: Circle, text: humanize(e.kind) };
  }
}

/** A `thinking` entry: an artifact asked the next station for a model and an effort, or staff set or cleared theirs. */
/** "95% sure", from a sort's confidence. */
function sureNote(e: Entry): string | null {
  const c = e.data['confidence'];
  return typeof c === 'number' ? `${Math.round(c * 100)}% sure` : null;
}

function describeThinking(e: Entry, who: string, sure: string | null): EntryText {
  const station = stationOf(e).toLowerCase();
  const model = entryStr(e, 'model');
  const effort = entryStr(e, 'effort');
  const what = [model != null ? `model ${model}` : null, effort != null ? `effort ${effort}` : null]
    .filter(Boolean)
    .join(' and ');
  if (entryStr(e, 'by') === 'staff') {
    return what
      ? { icon: SlidersHorizontal, text: `${who} chose ${what} for the ${station}` }
      : {
          icon: SlidersHorizontal,
          text: `${who} cleared their choice for the ${station}`,
          note: "An earlier station's ask, else the workflow step, applies again.",
        };
  }
  if (entryStr(e, 'by') === 'sort') {
    const level = entryStr(e, 'complexity');
    return {
      icon: SlidersHorizontal,
      text: `The sort chose ${what || "the step's own"} for the ${station}`,
      note: [level != null ? `Complexity: ${level}` : null, sure].filter(Boolean).join(' · ') || null,
    };
  }
  const from = entryStr(e, 'from');
  return {
    icon: SlidersHorizontal,
    text: `${from == null ? 'A station' : `The ${stationLabel(from).toLowerCase()}`} asked the ${station} for ${what || "the step's own"}`,
  };
}

const linked = new Set(['forge', 'behind', 'retargeted', 'retarget_skipped', 'retarget_failed']);

/**
 * Every entry in order, an artifact as a card that opens it. With [onReviewLesson]
 * (staff), a proposed lesson offers to open its station.
 */
export function TimelineView({
  entries,
  onOpenArtifact,
  onReviewLesson,
  projectNames = {},
}: {
  entries: Entry[];
  onOpenArtifact: (id: string) => void;
  onReviewLesson?: (station: string) => void;
  projectNames?: Record<string, string>;
}) {
  if (entries.length === 0) return <p>Nothing yet.</p>;
  return (
    <ol className="timeline">
      {entries.map((entry) => {
        const d = describeEntry(entry, projectNames);
        const verdict = entryStr(entry, 'verdict');
        const color = entry.kind === 'artifact' && verdict != null ? toneColor(verdictTone(verdict)) : undefined;
        const url = entryStr(entry, 'url');
        const station = entryStr(entry, 'station');
        const Icon = d.icon;
        return (
          <li key={entry.id} className="entry" data-testid={`entry.${entry.id}`}>
            <span className="entry-icon" style={{ color }}>
              <Icon size={16} aria-hidden />
            </span>
            <div className="entry-body">
              <div>{d.text}</div>
              <div className="muted small">{formatTime(entry.at)}</div>
              {d.note && <div className="small entry-note">{d.note}</div>}
              {entry.kind === 'comment' && <MarkdownText text={entryStr(entry, 'body') ?? ''} />}
              {linked.has(entry.kind) && url != null && (
                <a className="entry-link small" href={url} target="_blank" rel="noopener noreferrer">
                  <ExternalLink size={16} aria-hidden />
                  <span className="ellipsis">{url}</span>
                </a>
              )}
              {entry.kind === 'lesson_proposed' && onReviewLesson && station != null && (
                <button
                  className="btn text compact"
                  onClick={() => onReviewLesson(station)}
                  data-testid={`lesson.review.${entry.id}`}
                >
                  Review
                </button>
              )}
              {entry.kind === 'artifact' && (
                <ArtifactEntryCard
                  entry={entry}
                  onOpen={() => {
                    const id = entryStr(entry, 'artifact_id');
                    if (id != null) onOpenArtifact(id);
                  }}
                />
              )}
            </div>
          </li>
        );
      })}
    </ol>
  );
}

/** Station, verdict, cost and summary of an `artifact` entry. */
function ArtifactEntryCard({ entry, onOpen }: { entry: Entry; onOpen: () => void }) {
  const verdict = entryStr(entry, 'verdict') ?? '?';
  const cost = entryInt(entry, 'cost_usd_micros');
  const flags = entryStrings(entry, 'flags');
  const summary = entryStr(entry, 'summary') ?? '';
  return (
    <button className="card artifact-entry" onClick={onOpen} data-testid={`artifact.${entryStr(entry, 'artifact_id')}`}>
      <span className="artifact-entry-head">
        <strong>{humanize(entryStr(entry, 'station') ?? 'station')}</strong>
        <VerdictTag verdict={verdict} />
        <span className="spacer" />
        {cost != null && <span className="small">{formatUsd(cost)}</span>}
        <ChevronRight size={18} aria-hidden />
      </span>
      {summary && <span className="artifact-entry-summary">{summary}</span>}
      {flags.length > 0 && (
        <span className="wrap">
          {flags.map((f) => (
            <Tag key={f} tone="tertiary" icon={TriangleAlert}>
              {humanize(f)}
            </Tag>
          ))}
        </span>
      )}
    </button>
  );
}
