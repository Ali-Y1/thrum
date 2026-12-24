// Epics: an epic's card on the board (its progress in words and the members
// that need you first), the epics lane that folds to a strip, the epic's page (a summary,
// the goal, the members grouped by what they wait for, the order between them, a ⋯ menu
// for close and reopen), and the "Epic:" link on a member's page. Staff see every epic; a
// reporter or tester reads their space's, over the members they see, and changes nothing. Each reader keeps an epic's members in the board's columns or groups them on its
// card, and each epic has a colour from its key.

import { useQueryClient } from '@tanstack/react-query';
import {
  ArrowLeft,
  ArrowRightLeft,
  Ban,
  Building,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Clock,
  Folder,
  Hand,
  MessageCircleQuestionMark,
  MoreHorizontal,
  Plus,
  RotateCcw,
  Target,
  Unlink,
} from 'lucide-react';
import { useLayoutEffect, useRef, useState } from 'react';
import type { ThrumApi } from '../../api/client';
import {
  awaitsStaff,
  countsLine,
  epicCounts,
  epicInColumns,
  epicStateLabel,
  groupMembers,
  humanize,
  isEpic,
  memberFromDetail,
  memberFromSummary,
  memberGroup,
  memberGroupLabels,
  memberGroups,
  membersByUrgency,
  outcomeLabel,
  stateLabel,
  stationLabel,
  untilLabel,
  waitsOnLabel,
  type EpicCounts,
  type EpicGroup,
  type EpicMember,
  type Item,
  type ItemSummary,
  type MemberView,
  type Move,
} from '../../api/models';
import { formatTime } from '../../shared/lib/format';
import { orgOf, type Session } from '../../shared/session';
import {
  EpicBar,
  EpicBarLegend,
  EpicStateTag,
  epicTone,
  IconOf,
  kindIcon,
  MarkdownText,
  Meta,
  Panel,
  Tag,
  stateTone,
  toneColor,
  type Tone,
} from '../../shared/ui/common';
import { useOpenDecisions } from '../decisions/decisions';
import { PickDialog, ReasonDialog } from '../../shared/ui/dialogs';
import { Menu, type MenuEntry } from '../../shared/ui/menu';
import { useDialog, useSession, useShowError, useToast } from '../../shared/providers';
import { TimelineView } from '../items/timeline';
import { workingShort, workingText } from '../../shared/ui/working';

// ---- Words for a member ----------------------------------------------------------------

/** A member's status: its words, its colour, and the test id's last word. */
interface Status {
  text: string;
  tone: Tone | 'warning';
  /** `held`, `waiting`, `waits`, `working`, `done` or `status`. */
  mark: string;
}

const toneStyle = (tone: Tone | 'warning') => ({ color: tone === 'warning' ? 'var(--warning)' : toneColor(tone) });

/** What a member waits for, in a few words for the board's card: `needs you`, `waits for AC-4`. */
export function shortStatus(m: MemberView): Status {
  switch (memberGroup(m)) {
    case 'done':
      return { text: m.outcome === 'wont_do' ? "won't do" : 'done', tone: 'muted', mark: 'done' };
    case 'needsYou':
      if (m.waiting?.kind === 'approval') {
        return { text: `${stationLabel(m.waiting.station ?? 'plan').toLowerCase()} to approve`, tone: 'warning', mark: 'waiting' };
      }
      if (m.waiting?.kind === 'reporter') return { text: 'your answer', tone: 'warning', mark: 'waiting' };
      if (m.waiting?.kind === 'tester') return { text: 'yours to test', tone: 'warning', mark: 'waiting' };
      return { text: 'needs you', tone: 'warning', mark: 'held' };
    case 'waiting':
      if (m.blocked || m.waiting?.on == null) {
        return {
          text: m.holding.length > 0 ? `waits for ${m.holding.map((w) => w.key).join(', ')}` : 'waits',
          tone: 'tertiary',
          mark: 'waits',
        };
      }
      return { text: `waiting for ${waitsOnLabel(m.waiting.on)}`, tone: 'muted', mark: 'waiting' };
    default:
      if (m.job) return { text: workingShort(m.job), tone: 'primary', mark: 'working' };
      if (m.working) return { text: 'working', tone: 'primary', mark: 'working' };
      return { text: `in ${stateLabel(m.state)}`, tone: 'muted', mark: 'status' };
  }
}

/** What a held station's verdict asks of you. */
function heldText(station: string, verdict: string | null): string {
  const st = `The ${stationLabel(station).toLowerCase()}`;
  switch (verdict) {
    case 'needs_human':
      return `${st} asks for a person`;
    case 'error':
      return `${st} hit an error`;
    default:
      return `${st} failed`;
  }
}

/** What holds a member, as a sentence: `Waits for AC-5 until merged, AC-6 until verified`. */
export function memberWaitsText(m: MemberView): string {
  if (m.holding.length === 0) return 'Its build waits';
  return `Waits for ${m.holding.map((w) => `${w.key} ${untilLabel(w.until)}`).join(', ')}`;
}

/** A member's status for the epic's page, one line in words: `In Plan · The triage asks for a person`. */
export function longStatus(m: MemberView): Status {
  const where = `In ${stateLabel(m.state)}`;
  const parts = m.parts > 0 ? ` · ${m.parts} part${m.parts === 1 ? '' : 's'}` : '';
  const s = (text: string, tone: Tone | 'warning', mark: string): Status => ({ text: `${text}${parts}`, tone, mark });
  switch (memberGroup(m)) {
    case 'done':
      return s(`Closed as ${outcomeLabel(m.outcome ?? 'done').toLowerCase()}`, 'muted', 'done');
    case 'needsYou': {
      const w = m.waiting;
      if (w?.kind === 'approval') {
        return s(`${where} · Its ${stationLabel(w.station ?? 'plan').toLowerCase()} waits for your approval`, 'warning', 'waiting');
      }
      if (w?.kind === 'reporter') return s(`${where} · Waits for your answer`, 'warning', 'waiting');
      if (w?.kind === 'tester') return s(`${where} · Waits for your test`, 'warning', 'waiting');
      if (w?.kind === 'held') return s(`${where} · ${heldText(w.station ?? 'station', w.verdict)}`, 'warning', 'waiting');
      // One of its parts is held.
      return s(`${where} · A part of it needs you`, 'warning', 'waiting');
    }
    case 'waiting': {
      const w = m.waiting;
      if (m.blocked || w?.on == null) return s(`${where} · ${memberWaitsText(m)}`, 'tertiary', 'waits');
      if (w.kind === 'held') {
        return s(`${where} · ${heldText(w.station ?? 'station', w.verdict)}, waiting for staff`, 'muted', 'waiting');
      }
      if (w.kind === 'approval') {
        return s(`${where} · Its ${stationLabel(w.station ?? 'plan').toLowerCase()} waits for staff's approval`, 'muted', 'waiting');
      }
      if (w.kind === 'reporter') return s(`${where} · Waiting for the reporter to answer`, 'muted', 'waiting');
      return s(`${where} · Waiting for ${waitsOnLabel(w.on)}`, 'muted', 'waiting');
    }
    default:
      if (m.job) return s(workingText(m.job), 'primary', 'working');
      if (m.working) return s(`${where} · A station works on it`, 'primary', 'working');
      return s(`${where} · Nothing holds it`, 'muted', 'status');
  }
}

/** `9 need you · 1 moving · 0 of 10 done`, "need you" in the warning colour. */
function CountsLine({ counts: c, testId }: { counts: EpicCounts; testId?: string }) {
  const text = countsLine(c);
  if (c.needYou === 0) {
    return (
      <span className="epic-line" data-testid={testId}>
        {text}
      </span>
    );
  }
  const head = `${c.needYou} need${c.needYou === 1 ? 's' : ''} you`;
  return (
    <span className="epic-line" data-testid={testId}>
      <span className="strong" style={toneStyle('warning')}>
        {head}
      </span>
      {text.slice(head.length)}
    </span>
  );
}

// ---- The board ----------------------------------------------------------------------

/** At most this many members show on a card; "+N more" opens the epic. */
export const cardRows = 5;

/** Below this width the lane starts folded, until the device remembers a choice. */
const narrowLane = 600;

/** An epic's colour: a small square before its key. */
export function EpicSwatch({ epicKey, testId }: { epicKey: string; testId?: string }) {
  const tone = epicTone(epicKey);
  return <span className="swatch epic-swatch" style={{ background: toneColor(tone) }} data-tone={tone} data-testid={testId} aria-hidden />;
}

/**
 * The epics above the board's columns: a lane of cards as tall as its tallest card,
 * scrolled sideways when they do not fit; a single epic takes the width. It folds to
 * one strip of headers, and the device remembers the choice (`thrum.epics-folded`).
 * [onInColumns]: each card offers "In columns", and the head "All in columns"
 * and "Group all", one write for every epic shown. [onBack]: the board shows one epic;
 * the head leads back to all of them.
 */
export function EpicsLane({
  groups,
  onOpen,
  showProject = false,
  onInColumns,
  onBack,
}: {
  groups: EpicGroup[];
  onOpen: (key: string) => void;
  showProject?: boolean;
  onInColumns?: (choice: Record<string, boolean>) => void;
  onBack?: () => void;
}) {
  const session = useSession();
  if (groups.length === 0) return null;
  const narrow = typeof window !== 'undefined' && window.innerWidth < narrowLane;
  const folded = session.epicsFolded ?? narrow;
  const single = groups.length === 1;
  const every = (on: boolean) => Object.fromEntries(groups.map((g) => [g.epic.key, on]));
  const allIn = groups.every((g) => epicInColumns(g.epic));
  const allGrouped = groups.every((g) => !epicInColumns(g.epic));
  return (
    <section
      className={`epics-lane${folded ? ' folded' : ''}${single ? ' single' : ''}`}
      aria-label="Epics"
      data-testid="board.epics"
    >
      <div className="epics-lane-head">
        <button
          type="button"
          className="epics-toggle"
          aria-expanded={!folded}
          title={folded ? 'Show the epic cards' : 'Fold the epics to a strip'}
          onClick={() => session.setEpicsFolded(!folded)}
          data-testid="board.epics.toggle"
        >
          <Target size={16} aria-hidden />
          <h2>Epics</h2>
          <span className="muted small">{groups.length}</span>
          {folded ? <ChevronDown size={18} aria-hidden /> : <ChevronUp size={18} aria-hidden />}
        </button>
        {folded && (
          <div className="epics-strip" data-testid="board.epics.strip">
            {groups.map((g) => (
              <EpicHead key={g.epic.key} group={g} onOpen={onOpen} />
            ))}
          </div>
        )}
        {(onBack || onInColumns) && (
          <div className="epics-lane-actions">
            {onBack && (
              <button type="button" className="btn text epics-lane-action" onClick={onBack} data-testid="board.epics.back">
                <ArrowLeft size={16} aria-hidden /> Back to all epics
              </button>
            )}
            {onInColumns && (
              <>
                <button
                  type="button"
                  className="btn text epics-lane-action"
                  disabled={allIn}
                  title="Every epic's cards stand in their columns"
                  onClick={() => onInColumns(every(true))}
                  data-testid="board.epics.allInColumns"
                >
                  All in columns
                </button>
                <button
                  type="button"
                  className="btn text epics-lane-action"
                  disabled={allGrouped}
                  title="Every epic's cards stay on its card"
                  onClick={() => onInColumns(every(false))}
                  data-testid="board.epics.groupAll"
                >
                  Group all
                </button>
              </>
            )}
          </div>
        )}
      </div>
      {!folded && (
        <div className="epics-lane-cards" data-testid="board.epics.lane">
          {groups.map((g) => (
            <EpicCard
              key={g.epic.key}
              group={g}
              onOpen={onOpen}
              showProject={showProject}
              wide={single}
              onInColumns={onInColumns ? (on) => onInColumns({ [g.epic.key]: on }) : undefined}
            />
          ))}
        </div>
      )}
    </section>
  );
}

/** An epic folded into the strip: key, title, its bar and who it needs. */
function EpicHead({ group: { epic, members }, onOpen }: { group: EpicGroup; onOpen: (key: string) => void }) {
  const counts = epicCounts(epic.progress, members.map(memberFromSummary));
  return (
    <button type="button" className="epic-head" onClick={() => onOpen(epic.key)} data-testid={`card.epic.${epic.key}.head`}>
      <EpicSwatch epicKey={epic.key} testId={`card.epic.${epic.key}.head.colour`} />
      <span className="mono muted small strong">{epic.key}</span>
      <span className="small strong ellipsis epic-head-title">{epic.title}</span>
      {epic.progress && <EpicBar progress={epic.progress} />}
      {counts.needYou > 0 && (
        <span className="small strong" style={toneStyle('warning')}>
          {counts.needYou} need{counts.needYou === 1 ? 's' : ''} you
        </span>
      )}
    </button>
  );
}

/**
 * An epic's card: key, title and state; a bar with a segment per column; one line
 * in words; then up to five members, those that need you first, and "+N more".
 * Nothing scrolls inside it. [wide]: the members sit beside the summary.
 * [onInColumns]: an "In columns" switch; while on, the card says how many of
 * its cards stand in the columns instead of listing them.
 */
export function EpicCard({
  group: { epic, members },
  onOpen,
  showProject = false,
  wide = false,
  onInColumns,
}: {
  group: EpicGroup;
  onOpen: (key: string) => void;
  showProject?: boolean;
  wide?: boolean;
  onInColumns?: (on: boolean) => void;
}) {
  const id = `card.epic.${epic.key}`;
  const views = members.map(memberFromSummary);
  const counts = epicCounts(epic.progress, views);
  const inColumns = onInColumns != null && epicInColumns(epic);
  const shown = inColumns ? [] : membersByUrgency(views).slice(0, cardRows);
  const more = inColumns ? 0 : Math.max(counts.total, views.length) - shown.length;
  return (
    <div
      role="button"
      tabIndex={0}
      className={`card item-card epic-card clickable${wide ? ' wide' : ''}`}
      onClick={() => onOpen(epic.key)}
      onKeyDown={(e) => {
        if (e.key === 'Enter' && e.target === e.currentTarget) onOpen(epic.key);
      }}
      data-testid={id}
    >
      <div className="epic-card-summary">
        <div className="item-card-head">
          <span className="mono muted small strong epic-card-key">
            <EpicSwatch epicKey={epic.key} testId={`${id}.colour`} />
            {epic.key}
          </span>
          <span data-testid={`${id}.state`}>
            <EpicStateTag state={epic.state} />
          </span>
        </div>
        <div className="epic-card-title">{epic.title}</div>
        {showProject && (
          <div className="wrap">
            <Tag icon={Folder}>{epic.project.name}</Tag>
          </div>
        )}
        {epic.progress && <EpicBar progress={epic.progress} testId={`${id}.bar`} />}
        <span className="small">
          <CountsLine counts={counts} testId={`${id}.progress`} />
        </span>
        {onInColumns && <ColumnsSwitch epicKey={epic.key} on={inColumns} onChange={onInColumns} testId={`${id}.inColumns`} />}
      </div>
      {inColumns && (
        <div className="epic-card-members">
          <span className="small muted epic-card-in-columns" data-testid={`${id}.inColumns.line`}>
            {members.length} card{members.length === 1 ? '' : 's'} in the columns
          </span>
        </div>
      )}
      {(shown.length > 0 || more > 0) && (
        <div className="epic-card-members">
          {shown.map((m) => (
            <MemberCardRow key={m.key} member={m} testId={`${id}.member.${m.key}`} onOpen={() => onOpen(m.key)} />
          ))}
          {more > 0 && (
            <button
              type="button"
              className="epic-card-more small strong"
              onClick={(e) => {
                e.stopPropagation();
                onOpen(epic.key);
              }}
              data-testid={`${id}.more`}
            >
              +{more} more
            </button>
          )}
        </div>
      )}
    </div>
  );
}

/** "In columns" on an epic's card; it never opens the epic. */
function ColumnsSwitch({
  epicKey,
  on,
  onChange,
  testId,
}: {
  epicKey: string;
  on: boolean;
  onChange: (on: boolean) => void;
  testId: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={`${epicKey} in columns`}
      title={on ? 'Its cards stand in their columns; turn off to group them on this card' : 'Its cards are on this card; turn on to put them in their columns'}
      className="epic-columns-switch"
      onClick={(e) => {
        e.stopPropagation();
        onChange(!on);
      }}
      onKeyDown={(e) => e.stopPropagation()}
      data-testid={testId}
    >
      <span className="switch-track" aria-hidden />
      In columns
    </button>
  );
}

/** One member on an epic's card: key, title on one line, and its status in a few words. */
function MemberCardRow({ member: m, testId, onOpen }: { member: MemberView; testId: string; onOpen: () => void }) {
  const status = shortStatus(m);
  return (
    <button
      type="button"
      className="epic-member-row"
      title={`${m.key} ${m.title}: ${status.text}`}
      onClick={(e) => {
        e.stopPropagation();
        onOpen();
      }}
      data-testid={testId}
    >
      <span className="mono muted small strong">{m.key}</span>
      <span className="small ellipsis epic-member-title">{m.title}</span>
      <span className="small strong epic-member-status" style={toneStyle(status.tone)} data-testid={`${testId}.${status.mark}`}>
        {status.text}
      </span>
    </button>
  );
}

// ---- The epic's page ----------------------------------------------------------------------

/** What the epic's page does: open an item, an artifact or the decisions, and its writes. */
export interface EpicActions {
  open: (key: string) => void;
  openArtifact: (id: string) => void;
  openDecisions: () => void;
  addMember: () => void;
  removeMember: (memberKey: string) => void;
  moveMember: (memberKey: string) => void;
}

/** The moves the board offers on an epic: close (as won't do) while it is not, open when it is. */
export const epicMoves = (epic: Item): Move[] => epic.moves.filter((m) => m.to === 'close' || m.to === 'open');

/**
 * The epic's ⋯ menu in the page's bar: close as won't do and reopen, as the board's
 * moves offer them. Nothing when it offers none.
 */
export function EpicMenu({ epic, busy, onClose, onReopen }: { epic: Item; busy: boolean; onClose: () => void; onReopen: () => void }) {
  const entries: MenuEntry[] = epicMoves(epic).map((m) =>
    m.to === 'open'
      ? { label: 'Reopen', detail: 'It takes members again', icon: RotateCcw, onSelect: busy ? undefined : onReopen, testId: 'epic.reopen' }
      : {
          label: "Close as won't do",
          detail: 'Asks why; its members stay as they are',
          icon: Ban,
          onSelect: busy ? undefined : onClose,
          testId: 'epic.close',
        },
  );
  if (entries.length === 0) return null;
  return <Menu icon={MoreHorizontal} label="More for this epic" entries={entries} testId="epic.menu" />;
}

/**
 * The goal without a leading "Goal:" (plain, bold, or a heading), since the section
 * is titled Goal already.
 */
export function goalText(body: string): string {
  return body
    .replace(/^\s*#{1,6}\s*goal\s*:?\s*\n/i, '')
    .replace(/^\s*(?:\*\*|__)?\s*goal\s*(?::\s*(?:\*\*|__)|(?:\*\*|__)\s*:|:)\s*/i, '')
    .trim();
}

/**
 * The epic's page: a summary (state, the bar, the line, who needs you), the goal,
 * the members grouped by what they wait for, the order between them and the
 * timeline. It runs no station, so it has no station sections and no conversation.
 */
export function EpicContent({
  epic,
  staff = true,
  busy,
  projectNames,
  on,
}: {
  epic: Item;
  /** Staff change it; a reporter or tester reads it. */
  staff?: boolean;
  busy: boolean;
  projectNames: Record<string, string>;
  on: EpicActions;
}) {
  const members = epic.members;
  const views = members.map(memberFromDetail);
  const counts = epicCounts(epic.progress, views);
  const groups = groupMembers(views);
  const wontDo = epic.state === 'wont_do';
  const keys = new Set(members.map((m) => m.key));
  const decisions = useOpenDecisions(orgOf(epic.key));
  const openDecisions = (decisions.data ?? []).filter((d) => keys.has(d.item.key) && awaitsStaff(d)).length;
  const first = groups.needsYou[0];
  const goal = goalText(epic.body);
  return (
    <div className="item-detail">
      <div className="wrap">
        <span className="mono muted small strong">{epic.key}</span>
        <Tag icon={Target}>Epic</Tag>
      </div>
      <h2 className="item-title">{epic.title}</h2>
      <div className="wrap meta-row" data-testid="item.meta">
        <Meta icon={Folder} testId="item.project">
          {epic.project.name}
        </Meta>
        <Meta icon={Building} testId="item.space">
          {epic.space?.name ?? 'Internal'}
        </Meta>
        <Meta icon={Clock}>filed {formatTime(epic.createdAt)}</Meta>
      </div>
      <div className="card padded epic-summary" data-testid="epic.summary">
        <div className="wrap">
          <span data-testid="epic.state">
            <EpicStateTag state={epic.state} />
          </span>
          <CountsLine counts={counts} testId="epic.progress" />
        </div>
        {epic.progress && epic.progress.total > 0 && (
          <>
            <EpicBar progress={epic.progress} thick testId="epic.bar" />
            <EpicBarLegend progress={epic.progress} />
          </>
        )}
        <p className="muted small">
          {wontDo
            ? "Closed by hand as won't do. It reopens only by hand."
            : epic.state === 'done'
              ? 'Every member is closed. It reopens by itself when a member reopens or one is added.'
              : 'Open until every member is closed.'}
        </p>
        {!staff && (
          <p className="muted small" data-testid="epic.readOnly">
            You can follow this goal here; the members you see are yours. Staff change the epic.
          </p>
        )}
        {counts.needYou > 0 && (
          <div className="callout warning" data-testid="epic.needsYou">
            <Hand size={18} aria-hidden />
            <span className="callout-text">
              <span className="strong">
                {counts.needYou} need{counts.needYou === 1 ? 's' : ''} you
              </span>
              <span className="small">
                {staff
                  ? 'A station stopped on them, or they wait for your approval or your answer.'
                  : 'They wait for your answer or your test.'}
              </span>
            </span>
            <span className="wrap">
              {first && (
                <button className="btn tonal" onClick={() => on.open(first.key)} data-testid="epic.needsYou.first">
                  Start with {first.key} <ChevronRight size={16} aria-hidden />
                </button>
              )}
              {staff && openDecisions > 0 && (
                <button className="btn text" onClick={on.openDecisions} data-testid="epic.needsYou.decisions">
                  <MessageCircleQuestionMark size={16} aria-hidden /> {openDecisions} decision{openDecisions === 1 ? '' : 's'} to answer
                </button>
              )}
            </span>
          </div>
        )}
      </div>
      <Panel title="Goal" testId="epic.goal">
        {goal ? <MarkdownText text={goal} /> : <p className="muted small">No goal written.</p>}
      </Panel>
      <Panel
        title="Members"
        count={members.length}
        testId="epic.members"
        trailing={
          staff ? (
            <button
              className="btn outlined compact"
              disabled={busy || wontDo}
              title={wontDo ? 'Reopen it first' : undefined}
              onClick={on.addMember}
              data-testid="epic.add"
            >
              <Plus size={18} aria-hidden /> Add a member
            </button>
          ) : undefined
        }
      >
        {staff && wontDo && <p className="muted small">A won&apos;t-do epic takes no members: reopen it first.</p>}
        {members.length === 0 ? (
          <p className="muted small">
            {staff ? `No members yet. Add the items of ${epic.project.name} that serve this goal.` : 'None of yours yet.'}
          </p>
        ) : (
          memberGroups
            .filter((g) => groups[g].length > 0)
            .map((g) => (
              <div key={g} className="epic-group" data-testid={`epic.group.${g}`}>
                <h4 className="epic-group-head">
                  {memberGroupLabels[g]} <span className="muted">{groups[g].length}</span>
                </h4>
                <div className="card list">
                  {groups[g].map((m) => (
                    <MemberRow
                      key={m.key}
                      member={m}
                      staff={staff}
                      busy={busy}
                      onOpen={() => on.open(m.key)}
                      onRemove={() => on.removeMember(m.key)}
                      onMove={() => on.moveMember(m.key)}
                    />
                  ))}
                </div>
              </div>
            ))
        )}
      </Panel>
      {members.length > 0 && (
        <Panel title="Order" testId="epic.order">
          <EpicOrder members={members} onOpen={on.open} />
        </Panel>
      )}
      <Panel title="Timeline">
        <TimelineView entries={epic.timeline} onOpenArtifact={on.openArtifact} projectNames={projectNames} />
      </Panel>
    </div>
  );
}

/** A member on the epic's page: kind, key, the title on up to two lines, one status line; ⋯ moves or removes it. */
function MemberRow({
  member: m,
  staff,
  busy,
  onOpen,
  onRemove,
  onMove,
}: {
  member: MemberView;
  staff: boolean;
  busy: boolean;
  onOpen: () => void;
  onRemove: () => void;
  onMove: () => void;
}) {
  const status = longStatus(m);
  return (
    <div className="list-row epic-member" data-testid={`epic.member.${m.key}`}>
      <button className="list-row-main" onClick={onOpen}>
        <IconOf icon={kindIcon(m.kind)} size={20} />
        <span className="row-card-text">
          <span className="clamp-2">
            <span className="mono small strong">{m.key}</span> {m.title}
          </span>
          <span className="small" style={toneStyle(status.tone)} data-testid={`epic.member.${m.key}.${status.mark}`}>
            {status.text}
          </span>
        </span>
      </button>
      {staff && (
        <Menu
          icon={MoreHorizontal}
          label={`More for ${m.key}`}
          testId={`epic.member.${m.key}.menu`}
          entries={[
            {
              label: 'Move to another epic',
              detail: 'Asks why it leaves this one',
              icon: ArrowRightLeft,
              onSelect: busy ? undefined : onMove,
              testId: `epic.move.${m.key}`,
            },
            {
              label: 'Remove from epic',
              detail: 'Asks why; the item stays on the board',
              icon: Unlink,
              onSelect: busy ? undefined : onRemove,
              testId: `epic.remove.${m.key}`,
            },
          ]}
        />
      )}
    </div>
  );
}

// ---- The order between members ------------------------------------------------------

/** The members' order: the linked ones by depth (roots first), and those linked to none. */
export interface OrderLayout {
  /** Layer 0 waits for no member; each later layer waits for one in an earlier one. */
  layers: string[][];
  /** Members that wait for no member and that no member waits for. */
  unlinked: string[];
}

/**
 * Lays out the waits between an epic's members: a member's depth is the longest
 * chain of members it waits for; a wait on an item outside the epic, or a circle,
 * counts as none. In a layer the members keep board order, except that a dependent
 * sits under the members it waits for.
 */
export function layoutOrder(members: EpicMember[]): OrderLayout {
  const index = new Map(members.map((m, i) => [m.key, i]));
  const parents = new Map(members.map((m) => [m.key, [...new Set(m.waits.map((w) => w.key).filter((k) => index.has(k) && k !== m.key))]]));
  const linked = new Set<string>();
  for (const [k, ps] of parents) {
    if (ps.length > 0) linked.add(k);
    for (const p of ps) linked.add(p);
  }
  const depth = new Map<string, number>();
  const visit = (key: string, path: Set<string>): number => {
    const known = depth.get(key);
    if (known != null) return known;
    if (path.has(key)) return 0;
    path.add(key);
    let d = 0;
    for (const p of parents.get(key) ?? []) d = Math.max(d, visit(p, path) + 1);
    path.delete(key);
    depth.set(key, d);
    return d;
  };
  const layers: string[][] = [];
  for (const m of members) {
    if (!linked.has(m.key)) continue;
    const d = visit(m.key, new Set());
    (layers[d] ??= []).push(m.key);
  }
  const dense = layers.filter((l) => l != null);
  // Under its parents: sort each layer by where its parents stand in the layers above.
  const place = new Map<string, number>();
  dense.forEach((layer, li) => {
    if (li > 0) {
      const weight = (k: string) => {
        const ps = (parents.get(k) ?? []).filter((p) => place.has(p));
        return ps.length === 0 ? Infinity : ps.reduce((sum, p) => sum + place.get(p)!, 0) / ps.length;
      };
      layer.sort((a, b) => weight(a) - weight(b) || index.get(a)! - index.get(b)!);
    }
    layer.forEach((k, i) => place.set(k, i));
  });
  return { layers: dense, unlinked: members.filter((m) => !linked.has(m.key)).map((m) => m.key) };
}

interface Edge {
  from: string;
  to: string;
  until: string;
  met: boolean;
}

/**
 * The order between an epic's members: the linked ones in rows by depth, roots on
 * top, a short arrow from each to the members that wait for it; a dependent's card
 * says what it waits for and until when. The others are listed apart.
 */
function EpicOrder({ members, onOpen }: { members: EpicMember[]; onOpen: (key: string) => void }) {
  const { layers, unlinked } = layoutOrder(members);
  const byKey = new Map(members.map((m) => [m.key, m]));
  const edges: Edge[] = layers.flat().flatMap((k) =>
    byKey
      .get(k)!
      .waits.filter((w) => byKey.has(w.key) && w.key !== k)
      .map((w) => ({ from: w.key, to: k, until: w.until, met: w.reached })),
  );
  const box = useRef<HTMLDivElement>(null);
  const [paths, setPaths] = useState<Record<string, string>>({});
  const [size, setSize] = useState({ w: 0, h: 0 });
  const signature = edges.map((e) => `${e.from}>${e.to}`).join(',') + '|' + layers.map((l) => l.join(',')).join('/');
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => {
      const origin = el.getBoundingClientRect();
      const rect = (key: string) => el.querySelector(`[data-node="${CSS.escape(key)}"]`)?.getBoundingClientRect();
      const next: Record<string, string> = {};
      for (const e of edges) {
        const a = rect(e.from);
        const b = rect(e.to);
        if (!a || !b) continue;
        const x1 = a.left + a.width / 2 - origin.left;
        const y1 = a.bottom - origin.top;
        const x2 = b.left + b.width / 2 - origin.left;
        const y2 = b.top - origin.top - 1;
        const bend = Math.max(8, (y2 - y1) / 2);
        next[`${e.from}>${e.to}`] = `M ${x1} ${y1} C ${x1} ${y1 + bend}, ${x2} ${y2 - bend}, ${x2} ${y2}`;
      }
      setPaths(next);
      setSize({ w: origin.width, h: origin.height });
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
    // The layout changes only with the members' links.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [signature]);

  if (layers.length === 0) {
    return (
      <p className="muted small" data-testid="epic.graph.none">
        No member waits for another: they can go in any order.
      </p>
    );
  }
  return (
    <>
      <p className="muted small">
        Top to bottom: an arrow runs from a member to the one that waits for it, and that card says until when.
      </p>
      <div className="epic-order" ref={box} data-testid="epic.graph">
        <svg className="epic-order-edges" width={size.w} height={size.h} aria-hidden>
          <defs>
            {(['met', 'wait'] as const).map((k) => (
              <marker key={k} id={`epic-order-${k}`} viewBox="0 0 8 8" refX="7" refY="4" markerWidth="7" markerHeight="7" orient="auto">
                <path d="M 0 0 L 8 4 L 0 8 Z" style={{ fill: k === 'met' ? 'var(--primary)' : 'var(--tertiary)' }} />
              </marker>
            ))}
          </defs>
          {edges.map((e) => {
            const id = `${e.from}>${e.to}`;
            return (
              <g key={id} data-testid={`edge.${id}`} data-met={e.met} data-stack={e.until === 'stack'} data-until={e.until}>
                <path
                  d={paths[id] ?? ''}
                  fill="none"
                  stroke={e.met ? 'var(--primary)' : 'var(--tertiary)'}
                  strokeWidth={2}
                  strokeDasharray={e.until === 'stack' ? '6 4' : undefined}
                  markerEnd={`url(#epic-order-${e.met ? 'met' : 'wait'})`}
                />
              </g>
            );
          })}
        </svg>
        {layers.map((layer, i) => (
          <div key={i} className="epic-order-layer" data-testid={`epic.order.layer.${i}`}>
            {layer.map((k) => (
              <OrderNode key={k} member={byKey.get(k)!} members={byKey} onOpen={() => onOpen(k)} />
            ))}
          </div>
        ))}
      </div>
      {unlinked.length > 0 && (
        <div className="epic-order-unlinked" data-testid="epic.order.unlinked">
          <h4>No order: these can go in any order</h4>
          <div className="card list">
            {unlinked.map((k) => (
              <button key={k} className="list-row clickable" onClick={() => onOpen(k)} data-testid={`epic.order.unlinked.${k}`}>
                <span className="ellipsis">
                  <span className="mono small strong">{k}</span> {byKey.get(k)!.title}
                </span>
              </button>
            ))}
          </div>
        </div>
      )}
    </>
  );
}

/** A member in the order view: key, column, the title on two lines, kind and parts, and what it waits for. */
function OrderNode({ member: m, members, onOpen }: { member: EpicMember; members: Map<string, EpicMember>; onOpen: () => void }) {
  const after = m.waits.filter((w) => members.has(w.key) && w.key !== m.key);
  const byUntil = new Map<string, string[]>();
  for (const w of after) byUntil.set(w.until, [...(byUntil.get(w.until) ?? []), w.key]);
  const state = m.outcome ? outcomeLabel(m.outcome) : stateLabel(m.state);
  return (
    <button type="button" className="card order-node" data-node={m.key} onClick={onOpen} data-testid={`graph.node.${m.key}`}>
      <span className="order-node-head">
        <span className="mono small strong">{m.key}</span>
        <span className="small strong" style={{ color: toneColor(m.outcome ? 'outline' : stateTone(m.state)) }}>
          {state}
        </span>
      </span>
      <span className="order-node-title" title={m.title}>
        {m.title}
      </span>
      <span className="order-node-foot muted small">
        <IconOf icon={kindIcon(m.kind)} size={14} />
        <span className="ellipsis">
          {humanize(m.kind)}
          {m.parts > 0 ? ` · ${m.parts} part${m.parts === 1 ? '' : 's'}` : ''}
        </span>
      </span>
      {byUntil.size > 0 && (
        <span className="order-node-after small" data-testid={`graph.after.${m.key}`}>
          after{' '}
          {[...byUntil]
            .map(([until, ks]) => `${ks.join(', ')} ${until === 'stack' ? 'passes its build' : untilLabel(until)}`)
            .join('; ')}
        </span>
      )}
    </button>
  );
}

// ---- A member's page -------------------------------------------------------------------

/**
 * "Epic: AC-25 <title>" on a member's page, which opens the epic; staff change it or
 * take the item out. An item in no epic offers staff to join one (not a part, not an
 * epic). A reporter or tester sees the link only (the board sends `epic` to
 * them only for an epic of their space).
 */
export function ItemEpic({
  item,
  staff = true,
  busy,
  onOpen,
  onSet,
  onRemove,
}: {
  item: Item;
  staff?: boolean;
  busy: boolean;
  onOpen: (key: string) => void;
  onSet: () => void;
  onRemove: () => void;
}) {
  if (isEpic(item) || item.partOf != null) return null;
  const epic = item.epic;
  if (epic == null && !staff) return null;
  if (epic == null) {
    return (
      <div className="wrap">
        <button className="btn text" disabled={busy} onClick={onSet} data-testid="item.epic.set">
          <Target size={18} aria-hidden /> Add to an epic
        </button>
      </div>
    );
  }
  return (
    <div className="epic-link">
      <button className="card row-card" onClick={() => onOpen(epic.key)} data-testid="item.epic">
        <Target size={20} aria-hidden />
        <span className="row-card-text">
          <span>
            Epic: <span className="mono strong">{epic.key}</span> {epic.title}
          </span>
          <span className="small muted">It keeps its own plan, spec, build and stations; the epic shows the goal.</span>
        </span>
        <ChevronRight size={20} aria-hidden />
      </button>
      {staff && (
        <div className="wrap">
          <button className="btn text" disabled={busy} onClick={onSet} data-testid="item.epic.set">
            Change the epic
          </button>
          <button className="btn text" disabled={busy} onClick={onRemove} data-testid="item.epic.remove">
            <Unlink size={16} aria-hidden /> Take it out
          </button>
        </div>
      )}
    </div>
  );
}

// ---- The writes ----------------------------------------------------------------------

/**
 * The epic writes of the item page, each asking what it needs first (a member, an
 * epic, a reason). [act] runs a write whose answer replaces the item shown; [run]
 * one that answers another item.
 */
export function useEpicWrites(
  session: Session,
  act: (call: (api: ThrumApi) => Promise<Item>) => Promise<boolean>,
  run: (call: () => Promise<unknown>) => Promise<boolean>,
) {
  const dialog = useDialog();
  const toast = useToast();
  const showError = useShowError();
  const queries = useQueryClient();

  const reason = (title: string, hint: string, action: string, fieldTestId?: string) =>
    dialog<string>((close) => <ReasonDialog title={title} hint={hint} action={action} close={close} fieldTestId={fieldTestId} />);

  /** The items of [item]'s project, as the board lists them; `epic: 'none'` those free to join an epic. */
  const projectItems = (item: Item, epic?: 'none') =>
    session.request((api) => api.listItems(orgOf(item.key), { project: item.project.slug, epic }));

  const pick = (title: string, note: string, options: ItemSummary[], testId: string, detail: (i: ItemSummary) => string) =>
    dialog<{ value: string }>((close) => (
      <PickDialog
        title={title}
        note={note}
        back
        close={close}
        options={options.map((i) => ({
          value: i.key,
          label: (
            <>
              <span className="mono strong">{i.key}</span> {i.title}
            </>
          ),
          detail: detail(i),
          icon: <IconOf icon={kindIcon(i.kind)} size={20} />,
          testId: `${testId}.${i.key}`,
        }))}
      />
    ));

  /** A write on a member changed its epic too: read the epics again. */
  const refreshEpics = (...keys: (string | null | undefined)[]) => {
    for (const k of keys) if (k) void queries.invalidateQueries({ queryKey: ['item', k] });
  };

  /** Asks for an item of the epic's project in no epic, and adds it. */
  const addMember = async (epic: Item) => {
    let list: ItemSummary[];
    try {
      // The board leaves out epics, items in an epic and parts.
      list = await projectItems(epic, 'none');
    } catch (e) {
      await showError(e);
      return;
    }
    if (list.length === 0) {
      toast(`Every item of ${epic.project.name} is in an epic already.`);
      return;
    }
    const chosen = await pick(
      `Add a member to ${epic.key}`,
      `Items of ${epic.project.name} in no epic.`,
      list,
      'epic.pick',
      (i) => (i.outcome ? `Closed as ${outcomeLabel(i.outcome).toLowerCase()}` : `In ${stateLabel(i.state)}`),
    );
    if (!chosen) return;
    await run(async () => {
      const member = await session.request((api) => api.setEpic(chosen.value, epic.key));
      queries.setQueryData(['item', member.key], member);
      await queries.invalidateQueries({ queryKey: ['item', epic.key] });
      void queries.invalidateQueries({ queryKey: ['items', orgOf(epic.key)] });
    });
  };

  /** Takes [memberKey] out of the epic, with a reason. */
  const removeMember = async (epic: Item, memberKey: string) => {
    const why = await reason(
      `Take ${memberKey} out of ${epic.key}`,
      'Why it no longer serves this goal',
      'Take it out',
      'epic.remove.reason',
    );
    if (why == null) return;
    await run(async () => {
      const member = await session.request((api) => api.removeFromEpic(memberKey, why));
      queries.setQueryData(['item', member.key], member);
      await queries.invalidateQueries({ queryKey: ['item', epic.key] });
      void queries.invalidateQueries({ queryKey: ['items', orgOf(epic.key)] });
    });
  };

  /** Moves [memberKey] from this epic to another open epic of its project: one request, with a reason. */
  const moveMember = async (epic: Item, memberKey: string) => {
    let list: ItemSummary[];
    try {
      list = await projectItems(epic);
    } catch (e) {
      await showError(e);
      return;
    }
    const epics = list.filter((i) => isEpic(i) && i.state !== 'wont_do' && i.key !== epic.key);
    if (epics.length === 0) {
      toast(`${epic.project.name} has no other open epic.`);
      return;
    }
    const chosen = await pick(
      `Move ${memberKey} to another epic`,
      `Open epics of ${epic.project.name}.`,
      epics,
      'epic.choose',
      (i) => (i.progress ? countsLine(epicCounts(i.progress, [])) : epicStateLabel(i.state)),
    );
    if (!chosen) return;
    const why = await reason(
      `Take ${memberKey} out of ${epic.key}`,
      `Why it leaves ${epic.key} for ${chosen.value}`,
      'Move it',
      'epic.remove.reason',
    );
    if (why == null) return;
    await run(async () => {
      const member = await session.request((api) => api.setEpic(memberKey, chosen.value, why));
      queries.setQueryData(['item', member.key], member);
      await queries.invalidateQueries({ queryKey: ['item', epic.key] });
      void queries.invalidateQueries({ queryKey: ['item', chosen.value] });
      void queries.invalidateQueries({ queryKey: ['items', orgOf(epic.key)] });
    });
  };

  const close = async (epic: Item) => {
    const why = await reason(`Close ${epic.key} as won't do`, 'Why the goal will not be reached', 'Close');
    if (why == null) return;
    await act((api) => api.move(epic.key, 'close', why));
  };

  const reopen = (epic: Item) => act((api) => api.move(epic.key, 'open'));

  /** A member's page: asks for an open epic of its project; a change leaves the old one first, with a reason. */
  const setEpic = async (item: Item) => {
    let list: ItemSummary[];
    try {
      list = await projectItems(item);
    } catch (e) {
      await showError(e);
      return;
    }
    const epics = list.filter((i) => isEpic(i) && i.state !== 'wont_do' && i.key !== item.epic?.key);
    if (epics.length === 0) {
      toast(
        item.epic == null
          ? `${item.project.name} has no open epic. File one with New item.`
          : `${item.project.name} has no other open epic.`,
      );
      return;
    }
    const chosen = await pick(
      item.epic == null ? `Add ${item.key} to an epic` : `Move ${item.key} to another epic`,
      `Open epics of ${item.project.name}.`,
      epics,
      'epic.choose',
      (i) => (i.progress ? countsLine(epicCounts(i.progress, [])) : epicStateLabel(i.state)),
    );
    if (!chosen) return;
    const old = item.epic?.key ?? null;
    let why: string | undefined;
    if (old != null) {
      why = await reason(`Take ${item.key} out of ${old}`, `Why it leaves ${old} for ${chosen.value}`, 'Move it', 'epic.remove.reason');
      if (why == null) return;
    }
    // One request: the board moves it out of the old epic and into the new one.
    await act((api) => api.setEpic(item.key, chosen.value, why));
    refreshEpics(old, chosen.value);
  };

  /** A member's page: takes it out of its epic, with a reason. */
  const removeEpic = async (item: Item) => {
    const old = item.epic?.key;
    if (old == null) return;
    const why = await reason(`Take ${item.key} out of ${old}`, 'Why it no longer serves that goal', 'Take it out', 'epic.remove.reason');
    if (why == null) return;
    await act((api) => api.removeFromEpic(item.key, why));
    refreshEpics(old);
  };

  return { addMember, removeMember, moveMember, close, reopen, setEpic, removeEpic };
}
