// Staff settings: pages in groups beside a side
// nav, each with its one-line purpose: the org's name with its spaces, members, projects with
// their repositories; the workflow as a pipeline, the stations with their
// definitions and lessons, the sort file; the chat file, search,
// context; and how the org reaches GitHub.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ArrowRight,
  Archive,
  BookOpen,
  Building,
  Clock,
  Cpu,
  Folder,
  FolderGit2,
  FolderInput,
  Gauge,
  GitBranch,
  KeyRound,
  LogIn,
  Map as MapIcon,
  MessagesSquare,
  Pencil,
  Plug,
  Plus,
  RotateCcw,
  Route,
  Search,
  Sparkles,
  Stethoscope,
  Trash,
  type LucideIcon,
  Users,
  Workflow,
} from 'lucide-react';
import { useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { Link, NavLink, Navigate, useParams } from 'react-router-dom';
import {
  displayName,
  humanize,
  isProjectSlug,
  lifecycleStates,
  projectSwitches,
  roles,
  stateLabel,
  stationLabel,
  stationsIn,
  withStationThinking,
  type Member,
  type Space,
  type Org,
  type OrgDetail,
  type Project,
  type ProjectSwitch,
  type Repository,
  type StationStep,
} from '../../api/models';
import { formatDuration, formatUsd } from '../../shared/lib/format';
import { passwordProblem, passwordRule } from '../../shared/lib/passwords';
import { AccountMenu } from '../account/account';
import {
  Fold,
  IconButton,
  PageTitle,
  Panel,
  QueryView,
  Readable,
  Stat,
  stateTone,
  Tag,
  toneColor,
  TopBar,
} from '../../shared/ui/common';
import { ConfirmDialog, DialogShell, Field, FormDialog, projectPicker, SelectField, ThinkingDialog, type FormFieldSpec } from '../../shared/ui/dialogs';
import { Toggle } from '../../shared/ui/forms';
import { useBusy, useDialog, useProjectsChanged, useSession, useShowError, useToast } from '../../shared/providers';
import { GitHubTab } from './github';
import { ContextNeedsYou, ContextTab } from './context';
import { SearchTab } from './embeddings';
import { SortNeedsYou, SortTab } from './sort';
import { ChatTab, MemberChatLimitsDialog, type MemberChatLimitsInput } from '../chat/chat-settings';
import { StationsTab } from './stations';
import { ConnectionScreen, ConnectionsScreen } from '../connections/connections';
import { RunnersScreen } from '../runners/runners';
import { SecretsScreen } from '../secrets/secrets';

interface Page {
  slug: string;
  label: string;
  icon: LucideIcon;
  /** What the page is for, in a line. */
  purpose: string;
}

const groups: { label: string; pages: Page[] }[] = [
  {
    label: 'Organization',
    pages: [
      { slug: 'spaces', label: 'Spaces', icon: Building, purpose: 'Your organization, and the outside companies that report to it.' },
      { slug: 'members', label: 'Members', icon: Users, purpose: 'Who uses this board, and in what role.' },
      { slug: 'projects', label: 'Projects', icon: Folder, purpose: 'Group repositories; every item belongs to one project.' },
      { slug: 'secrets', label: 'Secrets', icon: KeyRound, purpose: 'Tokens and keys the board, its stations and connections use; sealed once saved.' },
    ],
  },
  {
    label: 'Automation',
    pages: [
      { slug: 'workflow', label: 'Workflow', icon: Workflow, purpose: 'What runs in each column, on which model, and who moves items on.' },
      { slug: 'stations', label: 'Stations', icon: Route, purpose: 'What each station is told, and what it learnt from you.' },
      { slug: 'sort', label: 'Sort', icon: Sparkles, purpose: 'Jev labels each item, sets its priority and picks its thinking.' },
      { slug: 'runners', label: 'Runners', icon: Cpu, purpose: 'The machines that take the stations’ jobs, their labels and health.' },
    ],
  },
  {
    label: 'Assistants',
    pages: [
      { slug: 'chat', label: 'Chat', icon: MessagesSquare, purpose: "Each member's assistant: its models, tiers and limits." },
      { slug: 'search', label: 'Search', icon: Search, purpose: 'How the board finds related items.' },
      { slug: 'context', label: 'Context', icon: BookOpen, purpose: 'What every station reads before it works.' },
    ],
  },
  {
    label: 'Integrations',
    pages: [
      { slug: 'github', label: 'GitHub', icon: GitBranch, purpose: 'How the board reads repositories and pull requests.' },
      { slug: 'connections', label: 'Connections', icon: Plug, purpose: 'MCP servers the agents may use, and who may call which tool.' },
    ],
  },
];

const pages = groups.flatMap((g) => g.pages);

export function SettingsScreen() {
  const { tab, sub } = useParams();
  const session = useSession();
  const org = session.org!;
  if (!tab) return <Navigate to="/settings/spaces" replace />;
  const page = pages.find((p) => p.slug === tab);
  return (
    <div className="page">
      <TopBar title={<PageTitle title="Settings" />} actions={<AccountMenu />} />
      <div className="page-body settings">
        <SettingsNav tab={tab} orgKey={org.key} />
        {/* Keyed: a new page plays its entrance. */}
        <div className="settings-main" key={tab}>
          {page && (
            <header className="settings-head">
              <span className="settings-mark">
                <page.icon size={20} aria-hidden />
              </span>
              <span className="row-card-text">
                <h2>{page.label}</h2>
                <span className="muted small">{page.purpose}</span>
              </span>
            </header>
          )}
          {tab === 'spaces' && <SpacesTab org={org} />}
          {tab === 'members' && <MembersTab org={org} />}
          {tab === 'projects' && <ProjectsTab org={org} />}
          {tab === 'workflow' && <WorkflowTab org={org} />}
          {tab === 'stations' && <StationsTab orgKey={org.key} />}
          {tab === 'sort' && <SortTab orgKey={org.key} />}
          {tab === 'chat' && <ChatTab orgKey={org.key} />}
          {tab === 'search' && <SearchTab orgKey={org.key} />}
          {tab === 'context' && <ContextTab orgKey={org.key} />}
          {tab === 'github' && <GitHubTab key={org.key} org={org} />}
          {tab === 'secrets' && <SecretsScreen embedded />}
          {tab === 'runners' && <RunnersScreen embedded />}
          {tab === 'connections' && (sub ? <ConnectionScreen embedded name={sub} /> : <ConnectionsScreen embedded />)}
        </div>
      </div>
    </div>
  );
}

/** The pages in their groups; a pill slides to the one open. A row of links on a narrow screen. */
function SettingsNav({ tab, orgKey }: { tab: string; orgKey: string }) {
  const nav = useRef<HTMLElement>(null);
  const [pill, setPill] = useState<CSSProperties | null>(null);
  useLayoutEffect(() => {
    const place = () => {
      const link = nav.current?.querySelector<HTMLElement>('a.active');
      if (!link) return;
      setPill({
        transform: `translate(${link.offsetLeft}px, ${link.offsetTop}px)`,
        width: link.offsetWidth,
        height: link.offsetHeight,
      });
    };
    place();
    window.addEventListener('resize', place);
    return () => window.removeEventListener('resize', place);
  }, [tab]);
  return (
    <nav className="settings-nav" aria-label="Settings" ref={nav}>
      {pill && <span className="settings-pill" style={pill} />}
      {groups.map((g) => (
        <div key={g.label} className="settings-group">
          <span className="settings-group-name">{g.label}</span>
          {g.pages.map((p) => (
            <NavLink key={p.slug} to={`/settings/${p.slug}`} className="settings-link" data-testid={`tab.${p.slug}`}>
              <p.icon size={16} aria-hidden />
              <span>{p.label}</span>
              {p.slug === 'sort' && <SortNeedsYou orgKey={orgKey} />}
              {p.slug === 'context' && <ContextNeedsYou orgKey={orgKey} />}
            </NavLink>
          ))}
        </div>
      ))}
    </nav>
  );
}

/** A panel that lists [values], with its "Add" button in the header. */
function ListTab<T>({
  title,
  values,
  header,
  addLabel,
  onAdd,
  empty,
  children,
}: {
  title: string;
  values: T[];
  header?: ReactNode;
  addLabel: string;
  onAdd: () => void;
  empty: string;
  children: (value: T) => ReactNode;
}) {
  return (
    <Readable>
      {header}
      <Panel
        title={title}
        count={values.length}
        flush
        trailing={
          <button className="btn tonal compact" onClick={onAdd}>
            <Plus size={16} aria-hidden /> {addLabel}
          </button>
        }
      >
        <div className="set-list">
          {values.length === 0 && <p className="muted small side-note">{empty}</p>}
          {values.map(children)}
        </div>
      </Panel>
    </Readable>
  );
}

/** Runs a write and shows its error; true when it went through. */
function usePost() {
  const showError = useShowError();
  return async (call: () => Promise<unknown>): Promise<boolean> => {
    try {
      await call();
      return true;
    } catch (e) {
      await showError(e);
      return false;
    }
  };
}

// ---- Spaces ---------------------------------------------------------------------

function SpacesTab({ org }: { org: Org }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const post = usePost();
  const spaces = useQuery({
    queryKey: ['spaces', org.key],
    queryFn: () => session.request((api) => api.listSpaces(org.key)),
  });
  const reload = () => void queries.invalidateQueries({ queryKey: ['spaces', org.key] });

  const add = async () => {
    const values = await dialog<Record<string, string>>((close) => (
      <FormDialog
        title="Add space"
        close={close}
        fields={[
          { name: 'name', label: 'Name', required: true },
          { name: 'external_id', label: "External id (the product's own id)" },
        ]}
      />
    ));
    if (!values) return;
    if (await post(() => session.request((api) => api.createSpace(org.key, values['name'], values['external_id'])))) reload();
  };

  /** Asks first, then removes the space; its items become internal. */
  const remove = async (c: Space) => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title={`Remove ${c.name}?`}
        body="Its items become internal: staff still see them, its reporters and testers no longer do. A space that still has members cannot be removed."
        action="Remove"
        close={close}
        testId="space.remove.confirm"
      />
    ));
    if (!ok) return;
    const removed = await post(() => session.request((api) => api.deleteSpace(org.key, c.id)));
    if (!removed) return;
    // Staff looking at that space now look at every one.
    if (session.space?.id === c.id) session.selectSpace(null);
    reload();
  };

  return (
    <QueryView query={spaces}>
      {(list) => (
        <ListTab
          title="Spaces"
          values={list}
          header={<OrgHeader />}
          addLabel="Add space"
          onAdd={() => void add()}
          empty="No space yet. Items staff file are internal."
        >
          {(c) => (
            <div key={c.id} className="set-row">
              <span className="set-icon">
                <Building size={17} aria-hidden />
              </span>
              <span className="row-card-text">
                <span>{c.name}</span>
                {c.externalId && <span className="small muted">External id: {c.externalId}</span>}
              </span>
              <span className="set-actions">
                <IconButton icon={Trash} size={17} label="Remove" onClick={() => void remove(c)} testId={`space.remove.${c.id}`} />
              </span>
            </div>
          )}
        </ListTab>
      )}
    </QueryView>
  );
}

const TRIAGE_IDLE_MIN = 60;
const TRIAGE_IDLE_MAX = 86_400;

/** A whole number of seconds a triage may wait, or the sentence that says why not. */
const triageIdleError = (v: string) => {
  const n = Number(v);
  return Number.isInteger(n) && n >= TRIAGE_IDLE_MIN && n <= TRIAGE_IDLE_MAX
    ? null
    : `A whole number of seconds from ${TRIAGE_IDLE_MIN} to ${TRIAGE_IDLE_MAX}.`;
};

const CLOSED_DAYS_MIN = 1;
const CLOSED_DAYS_MAX = 365;

/** A whole number of days a closed item stays on the board, or the sentence that says why not. */
const closedDaysError = (v: string) => {
  const n = Number(v);
  return Number.isInteger(n) && n >= CLOSED_DAYS_MIN && n <= CLOSED_DAYS_MAX
    ? null
    : `A whole number of days from ${CLOSED_DAYS_MIN} to ${CLOSED_DAYS_MAX}.`;
};

/**
 * The org's name and key; staff rename it. The key, and so every item key, stays.
 * Also how long its triage conversation waits for a person, or the board's default,
 * and how many days a closed item stays on the board.
 */
function OrgHeader() {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const post = usePost();
  const showError = useShowError();
  const org = session.org;
  const detail = useQuery({
    queryKey: ['org', org?.key],
    queryFn: () => session.request((api) => api.getOrg(org!.key)),
    enabled: org != null,
  });
  if (!org) return null;
  const editIdle = async (d: OrgDetail) => {
    const values = await dialog<Record<string, string>>((close) => (
      <FormDialog
        title="Triage idle time"
        submitLabel="Save"
        close={close}
        fields={[
          {
            name: 'seconds',
            label: `Seconds (${TRIAGE_IDLE_MIN}–${TRIAGE_IDLE_MAX}; empty: the board default, ${d.triageIdleDefaultSeconds})`,
            initial: d.triageIdleSeconds == null ? '' : String(d.triageIdleSeconds),
            validator: triageIdleError,
          },
        ]}
      />
    ));
    if (!values) return;
    const seconds = values['seconds'] ? Number(values['seconds']) : null;
    if (await post(() => session.request((api) => api.setTriageIdle(org.key, seconds)))) {
      void queries.invalidateQueries({ queryKey: ['org', org.key] });
    }
  };
  const editClosedDays = async (d: OrgDetail) => {
    const values = await dialog<Record<string, string>>((close) => (
      <FormDialog
        title="Closed items on the board"
        submitLabel="Save"
        close={close}
        fields={[
          {
            name: 'days',
            label: `Days (${CLOSED_DAYS_MIN}–${CLOSED_DAYS_MAX}; empty: the board default, ${d.closedDaysDefault})`,
            initial: d.closedDaysOwn == null ? '' : String(d.closedDaysOwn),
            validator: closedDaysError,
          },
        ]}
      />
    ));
    if (!values) return;
    const days = values['days'] ? Number(values['days']) : null;
    if (await post(() => session.request((api) => api.setClosedDays(org.key, days)))) {
      void queries.invalidateQueries({ queryKey: ['org', org.key] });
      // The board reads the window from the org list.
      await session.reloadOrgs().catch(showError);
    }
  };
  const rename = async () => {
    const values = await dialog<Record<string, string>>((close) => (
      <FormDialog
        title="Rename the organization"
        submitLabel="Save"
        close={close}
        fields={[{ name: 'name', label: 'Name', required: true, initial: org.name }]}
      />
    ));
    if (!values) return;
    const done = await post(() => session.request((api) => api.renameOrg(org.key, values['name'])));
    // The org list and every page title show the new name.
    if (done) await session.reloadOrgs().catch(showError);
  };
  return (
    <Panel title="Organization" flush>
      <div className="set-list">
        <div className="set-row org-header" data-testid="org.header">
          <span className="avatar">{org.name.charAt(0).toUpperCase()}</span>
          <span className="row-card-text">
            <span className="strong">{org.name}</span>
            <span className="small muted">Item keys keep this key when the name changes.</span>
          </span>
          <Tag>{org.key}</Tag>
          <span className="set-actions">
            <IconButton icon={Pencil} size={17} label="Rename" onClick={() => void rename()} testId="org.rename" />
          </span>
        </div>
        {detail.data && (
          <div className="set-row" data-testid="org.triageIdle">
            <span className="set-icon">
              <Clock size={17} aria-hidden />
            </span>
            <span className="row-card-text">
              <span>
                Triage waits {formatDuration(detail.data.triageIdleSeconds ?? detail.data.triageIdleDefaultSeconds)}
                {detail.data.triageIdleSeconds == null ? ' (the board default)' : ''}
              </span>
              <span className="small muted">For the reporter's answer, before the item waits in Needs info.</span>
            </span>
            <span className="set-actions">
              <IconButton
                icon={Pencil}
                size={17}
                label="Change the triage idle time"
                onClick={() => void editIdle(detail.data)}
                testId="org.triageIdle.edit"
              />
            </span>
          </div>
        )}
        {detail.data && (
          <div className="set-row" data-testid="org.closedDays">
            <span className="set-icon">
              <Archive size={17} aria-hidden />
            </span>
            <span className="row-card-text">
              <span>
                Closed items stay on the board {detail.data.closedDaysOwn ?? detail.data.closedDaysDefault} days
                {detail.data.closedDaysOwn == null ? ' (the board default)' : ''}
              </span>
              <span className="small muted">After that, and for done and won't do epics, the board's "Show closed" shows them.</span>
            </span>
            <span className="set-actions">
              <IconButton
                icon={Pencil}
                size={17}
                label="Change how long closed items stay"
                onClick={() => void editClosedDays(detail.data)}
                testId="org.closedDays.edit"
              />
            </span>
          </div>
        )}
      </div>
    </Panel>
  );
}

// ---- Members ---------------------------------------------------------------------

interface NewMember {
  email: string;
  name: string | null;
  password: string | null;
  role: string;
  spaceId: string | null;
}

function MembersTab({ org }: { org: Org }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const post = usePost();
  const showError = useShowError();
  const toast = useToast();
  const members = useQuery({
    queryKey: ['members', org.key],
    queryFn: () => session.request((api) => api.listMembers(org.key)),
  });
  const add = async () => {
    let spaces: Space[];
    try {
      spaces = await session.request((api) => api.listSpaces(org.key));
    } catch (e) {
      await showError(e);
      return;
    }
    const input = await dialog<NewMember>((close) => <MemberDialog spaces={spaces} close={close} />);
    if (!input) return;
    if (await post(() => session.request((api) => api.addMember(org.key, input)))) {
      void queries.invalidateQueries({ queryKey: ['members', org.key] });
    }
  };
  const remove = async (m: Member) => {
    const name = displayName(m.user);
    const yourself = m.user.id === session.user?.id;
    const sure = await dialog<boolean>((close) => (
      <ConfirmDialog
        title={yourself ? `Leave ${org.name}?` : `Remove ${name}?`}
        body={
          yourself
            ? 'You are signed out everywhere, and any job you hold goes back to the queue. What you wrote stays.'
            : 'It ends their sessions and gives back any job they hold, to be queued again. What they wrote stays.'
        }
        action={yourself ? 'Leave' : 'Remove'}
        close={close}
        testId="member.remove.confirm"
      />
    ));
    if (!sure) return;
    if (await post(() => session.request((api) => api.removeMember(org.key, m.user.id)))) {
      void queries.invalidateQueries({ queryKey: ['members', org.key] });
      toast(`${name} removed.`);
    }
  };
  // A member's chat limits: read first, so the dialog shows what applies now.
  const limits = async (m: Member) => {
    let current;
    try {
      current = await session.request((api) => api.memberChatLimits(org.key, m.user.id));
    } catch (e) {
      await showError(e);
      return;
    }
    const input = await dialog<MemberChatLimitsInput>((close) => (
      <MemberChatLimitsDialog name={displayName(m.user)} limits={current} close={close} />
    ));
    if (!input) return;
    if (await post(() => session.request((api) => api.setMemberChatLimits(org.key, m.user.id, input)))) {
      toast(`Chat limits of ${displayName(m.user)} saved.`);
    }
  };
  return (
    <QueryView query={members}>
      {(list) => (
        <ListTab title="Members" values={list} addLabel="Add member" onAdd={() => void add()} empty="No member yet.">
          {(m) => (
            <div key={m.user.id} className="set-row">
              <span className="avatar">{displayName(m.user).charAt(0).toUpperCase()}</span>
              <span className="row-card-text">
                <span>{displayName(m.user)}</span>
                <span className="small muted ellipsis">{m.user.email}</span>
              </span>
              {m.space && <Tag icon={Building}>{m.space.name}</Tag>}
              <Tag tone="primary">{humanize(m.role)}</Tag>
              <span className="set-actions">
                <IconButton
                  icon={Gauge}
                  size={17}
                  label={`Chat limits of ${displayName(m.user)}`}
                  onClick={() => void limits(m)}
                  testId={`member.${m.user.email}.limits`}
                />
                <IconButton
                  icon={Trash}
                  size={17}
                  label={`Remove ${displayName(m.user)}`}
                  onClick={() => void remove(m)}
                  testId={`member.${m.user.email}.remove`}
                />
              </span>
            </div>
          )}
        </ListTab>
      )}
    </QueryView>
  );
}

function MemberDialog({ spaces, close }: { spaces: Space[]; close: (value?: NewMember) => void }) {
  const [email, setEmail] = useState('');
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [role, setRole] = useState('reporter');
  const [spaceId, setSpaceId] = useState('');
  const [errors, setErrors] = useState<{ email?: string | null; password?: string | null; space?: string | null }>({});
  const needsSpace = role !== 'staff';
  const submit = () => {
    const found = {
      email: email.trim() ? null : 'An email is required.',
      // Empty is fine: someone who already has an account needs none.
      password: password ? passwordProblem(password) : null,
      space: needsSpace && !spaceId ? 'Reporters and testers need a space.' : null,
    };
    setErrors(found);
    if (found.email || found.password || found.space) return;
    close({
      email: email.trim(),
      name: name.trim() || null,
      password: password || null,
      role,
      spaceId: needsSpace ? spaceId : null,
    });
  };
  return (
    <DialogShell
      title="Add member"
      width={440}
      onSubmit={submit}
      actions={
        <>
          <button type="button" className="btn text" onClick={() => close()}>
            Back
          </button>
          <button type="submit" className="btn filled" data-testid="member.add">
            Add
          </button>
        </>
      }
    >
      <Field label="Email" type="email" value={email} onChange={setEmail} error={errors.email} autoFocus testId="member.email" />
      <Field label="Name" value={name} onChange={setName} helper="Required for a new user" testId="member.name" />
      <Field
        label="Password"
        type="password"
        value={password}
        onChange={setPassword}
        helper={`Required for a new user. ${passwordRule}`}
        error={errors.password}
        autoComplete="new-password"
        testId="member.password"
      />
      <SelectField
        label="Role"
        value={role}
        onChange={(r) => {
          setRole(r);
          if (r === 'staff') setSpaceId('');
        }}
        testId="member.role"
        options={roles.map((r) => ({ value: r, label: humanize(r) }))}
      />
      {needsSpace && (
        <SelectField
          label="Space"
          value={spaceId}
          onChange={setSpaceId}
          error={errors.space}
          testId="member.space"
          options={[{ value: '', label: 'Pick the space' }, ...spaces.map((c) => ({ value: c.id, label: c.name }))]}
        />
      )}
    </DialogShell>
  );
}

// ---- Projects ----------------------------------------------------------------------

const slugError = (slug: string) =>
  isProjectSlug(slug) ? null : 'Lowercase letters, digits and single hyphens, at most 40 characters.';

/**
 * The org's projects, each with its repositories: add a project, rename
 * one, add a repository to one; move a repository to another project, remove an
 * empty project. Each also shows its switches, the ones `thrumctl project show`
 * prints, and a change of one is saved at once.
 */
function ProjectsTab({ org }: { org: Org }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const post = usePost();
  const projectsChanged = useProjectsChanged();
  /** The switch being saved, as `slug.field`: it waits for the board's answer. */
  const [saving, setSaving] = useState<string | null>(null);

  /** Switches one setting of a project; the project the board answers replaces the one shown. */
  const setSwitch = async (p: Project, field: ProjectSwitch, value: boolean) => {
    if (saving != null) return;
    setSaving(`${p.slug}.${field}`);
    await post(async () => {
      const saved = await session.request((api) => api.setProjectSettings(org.key, p.slug, { [field]: value }));
      queries.setQueryData<Project[]>(['projects', org.key], (list) =>
        list?.map((o) => (o.slug === p.slug ? saved : o)),
      );
    });
    setSaving(null);
  };
  const projects = useQuery({
    queryKey: ['projects', org.key],
    queryFn: () => session.request((api) => api.listProjects(org.key)),
  });

  /** Runs a write, then tells the board's filter and the new item's picker the projects changed. */
  const write = async (call: () => Promise<unknown>) => {
    const done = await post(call);
    if (done) await projectsChanged(org.key);
    return done;
  };
  const form = (title: string, fields: FormFieldSpec[], submitLabel?: string) =>
    dialog<Record<string, string>>((close) => (
      <FormDialog title={title} fields={fields} submitLabel={submitLabel} close={close} />
    ));

  const add = async () => {
    const values = await form('Add project', [
      { name: 'slug', label: 'Slug (lowercase-kebab-case)', required: true, validator: slugError },
      { name: 'name', label: 'Name', required: true },
    ]);
    if (!values) return;
    await write(() => session.request((api) => api.createProject(org.key, values['slug'], values['name'])));
  };

  const rename = async (p: Project) => {
    const values = await form(
      `Rename ${p.slug}`,
      [
        { name: 'name', label: 'Name', required: true, initial: p.name },
        { name: 'slug', label: 'Slug', required: true, initial: p.slug, validator: slugError },
      ],
      'Save',
    );
    if (!values) return;
    await write(() => session.request((api) => api.renameProject(org.key, p.slug, values['name'], values['slug'])));
  };

  const addRepository = async (p: Project) => {
    const values = await form(`Add a repository to ${p.name}`, [
      { name: 'name', label: 'Name', required: true },
      { name: 'url', label: 'URL', required: true },
      { name: 'github_full_name', label: 'GitHub full name (owner/name)' },
    ]);
    if (!values) return;
    await write(() =>
      session.request((api) =>
        api.addRepository(org.key, p.slug, {
          name: values['name'],
          url: values['url'],
          githubFullName: values['github_full_name'],
        }),
      ),
    );
  };

  /** Sets (or, with [remove], removes) the doctor of one repository. */
  const editDoctor = async (p: Project, r: Repository, remove = false) => {
    const now = p.doctor[r.name];
    let setting = null;
    if (!remove) {
      const values = await form(
        `Doctor of ${r.name}`,
        [
          { name: 'url', label: 'Address that says what commit stage runs (http or https)', required: true, initial: now?.url ?? '', validator: doctorUrlError },
          { name: 'pointer', label: 'JSON pointer to the commit', required: true, initial: now?.pointer ?? '/git_sha', validator: pointerError },
          { name: 'label', label: 'What it is called (stage when empty)', initial: now?.label ?? '' },
        ],
        'Save',
      );
      if (!values) return;
      setting = { url: values['url'], pointer: values['pointer'], label: values['label'] || null };
    }
    await post(async () => {
      const saved = await session.request((api) => api.setProjectDoctor(org.key, p.slug, r.name, setting));
      queries.setQueryData<Project[]>(['projects', org.key], (list) => list?.map((o) => (o.slug === p.slug ? saved : o)));
    });
  };

  const moveRepository = async (p: Project, r: Repository, all: Project[]) => {
    const others = all.filter((o) => o.slug !== p.slug);
    if (others.length === 0) return;
    const target = await dialog(
      projectPicker(
        `Move ${r.name} to another project`,
        others,
        `Refused while an open item of ${p.name} has a part that changes it.`,
      ),
    );
    if (!target) return;
    await write(() => session.request((api) => api.moveRepository(org.key, r.id, target.value.slug)));
  };

  /** Asks first, then removes the project; the board refuses one that holds items or repositories, or the last. */
  const remove = async (p: Project) => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title={`Remove ${p.name}?`}
        body="Only an empty project can be removed: move its items and its repositories to another project first."
        action="Remove"
        close={close}
        testId="project.remove.confirm"
      />
    ));
    if (!ok) return;
    const removed = await write(() => session.request((api) => api.deleteProject(org.key, p.slug)));
    // A board that showed only that project now shows them all.
    if (removed && session.projectFilter === p.slug) session.selectProjectFilter(null);
  };

  return (
    <QueryView query={projects}>
      {(list) => (
        <ListTab title="Projects" values={list} addLabel="Add project" onAdd={() => void add()} empty="No project yet.">
          {(p) => {
            const only = list.length === 1;
            return (
              <div key={p.slug} className="project-card" data-testid={`project.${p.slug}`}>
                <div className="set-row">
                  <span className="set-icon">
                    <Folder size={17} aria-hidden />
                  </span>
                  <span className="row-card-text">
                    <span className="strong">{p.name}</span>
                    <span className="small muted mono">{p.slug}</span>
                  </span>
                  <span className="set-actions">
                    <IconButton icon={Pencil} size={17} label="Rename" onClick={() => void rename(p)} testId={`project.rename.${p.slug}`} />
                    <IconButton
                      icon={Trash}
                      size={17}
                      label={only ? 'The only project cannot be removed: every item needs one' : 'Remove project'}
                      disabled={only}
                      onClick={() => void remove(p)}
                      testId={`project.remove.${p.slug}`}
                    />
                  </span>
                </div>
                {p.repositories.length === 0 && <p className="small muted repo-none">No repository yet.</p>}
                {p.repositories.map((r) => (
                  <div key={r.id} className="set-row repo-row" data-testid={`repository.${r.name}`}>
                    <FolderGit2 size={17} aria-hidden />
                    <a className="row-card-text" href={r.url} target="_blank" rel="noopener noreferrer">
                      <span>{r.name}</span>
                      <span className="small muted ellipsis">{r.githubFullName ?? r.url}</span>
                    </a>
                    <DoctorLine
                      setting={p.doctor[r.name] ?? null}
                      testId={`repository.${r.name}.doctor`}
                      onEdit={() => void editDoctor(p, r)}
                      onRemove={() => void editDoctor(p, r, true)}
                    />
                    {!only && (
                      <span className="set-actions">
                        <IconButton
                          icon={FolderInput}
                          size={17}
                          label="Move to project…"
                          onClick={() => void moveRepository(p, r, list)}
                          testId={`repository.move.${r.name}`}
                        />
                      </span>
                    )}
                  </div>
                ))}
                <div className="project-settings" data-testid={`project.settings.${p.slug}`}>
                  {projectSwitches.map((s) => (
                    <Toggle
                      key={s.field}
                      label={s.label}
                      helper={s.explain(p)}
                      checked={p[s.field]}
                      disabled={saving != null}
                      onChange={(value) => void setSwitch(p, s.field, value)}
                      testId={`project.${p.slug}.${s.field}`}
                    />
                  ))}
                </div>
                <div className="project-actions">
                  <button className="btn text compact" onClick={() => void addRepository(p)} data-testid={`project.addRepository.${p.slug}`}>
                    <Plus size={16} aria-hidden /> Add repository
                  </button>
                  <Link to={`/feature-map/${encodeURIComponent(p.slug)}`} className="btn text compact" data-testid={`project.featureMap.${p.slug}`}>
                    <MapIcon size={16} aria-hidden /> Feature map
                  </Link>
                </div>
              </div>
            );
          }}
        </ListTab>
      )}
    </QueryView>
  );
}

/** An http(s) address, as the board takes a doctor's. */
const doctorUrlError = (v: string): string | null => {
  try {
    const u = new URL(v);
    return u.protocol === 'http:' || u.protocol === 'https:' ? null : 'An http or https address.';
  } catch {
    return 'An http or https address.';
  }
};

/** A JSON pointer: empty, or `/`-separated (`/git_sha`). */
const pointerError = (v: string): string | null =>
  v.startsWith('/') && !/~[^01]|~$/.test(v) ? null : 'A JSON pointer starts with /, as /git_sha.';

/**
 * A repository's doctor: where its stage says what commit it runs, read before verify
 * drives anything; edited as a form.
 */
function DoctorLine({
  setting,
  testId,
  onEdit,
  onRemove,
}: {
  setting: { url: string; pointer: string; label?: string | null } | null;
  testId: string;
  onEdit: () => void;
  onRemove: () => void;
}) {
  return (
    <span className="set-actions doctor-line" data-testid={testId}>
      {setting ? (
        <>
          <span className="small muted ellipsis" title={`${setting.url}#${setting.pointer}`}>
            <Stethoscope size={13} aria-hidden /> {setting.label || 'stage'}: {setting.url} {setting.pointer}
          </span>
          <IconButton icon={Pencil} size={15} label="Change the doctor" onClick={onEdit} testId={`${testId}.edit`} />
          <IconButton icon={Trash} size={15} label="Remove the doctor" onClick={onRemove} testId={`${testId}.remove`} />
        </>
      ) : (
        <button type="button" className="btn text compact" onClick={onEdit} data-testid={`${testId}.add`}>
          <Stethoscope size={14} aria-hidden /> Doctor
        </button>
      )}
    </span>
  );
}

// ---- Workflow ----------------------------------------------------------------------

function WorkflowTab({ org }: { org: Org }) {
  const session = useSession();
  const queries = useQueryClient();
  const dialog = useDialog();
  const { busy, run } = useBusy();
  const key = ['org', org.key];
  const detail = useQuery({
    queryKey: key,
    queryFn: () => session.request((api) => api.getOrg(org.key)),
  });
  const show = (saved: OrgDetail) => {
    queries.setQueryData(key, saved);
    void queries.invalidateQueries({ queryKey: ['stations', org.key] });
  };

  /** Sets the model and effort of every step of a station, then shows the saved workflow. */
  const think = async (d: OrgDetail, step: StationStep) => {
    const chosen = await dialog<[string | null, string | null]>((close) => <ThinkingDialog step={step} close={close} />);
    if (!chosen || !d.workflowJson) return;
    const raw = d.workflowJson;
    await run(async () =>
      show(await session.request((api) => api.putWorkflow(org.key, withStationThinking(raw, step.station, chosen[0], chosen[1])))),
    );
  };

  /** Replaces the org's workflow with the standard one. */
  const reset = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title="Use the standard workflow?"
        body="The organization gets the standard life cycle: a conversation validates each report, then a plan and a spec staff approve, then the build. Items keep their state."
        action="Use it"
        close={close}
      />
    ));
    if (!ok) return;
    await run(async () => {
      const standard = await session.request((api) => api.standardWorkflow());
      show(await session.request((api) => api.putWorkflow(org.key, standard)));
    });
  };

  return (
    <QueryView query={detail}>
      {(d) => {
        const wf = d.workflow;
        const spent = d.spentThisMonthUsdMicros;
        const cap = d.monthlyCapUsdMicros;
        return (
          <Readable>
            <div className="stats">
              <Stat
                label="Spent this month"
                value={spent == null ? 'unknown' : formatUsd(spent)}
                used={spent != null && cap > 0 ? spent / cap : undefined}
                testId="workflow.spent"
              />
              <Stat label="Monthly cap" value={cap === 0 ? 'none' : formatUsd(cap)} testId="workflow.cap" />
            </div>
            {wf == null ? (
              <p>No workflow returned.</p>
            ) : (
              <>
                <Panel
                  title="Pipeline"
                  trailing={
                    <button className="btn outlined compact" disabled={busy} onClick={() => void reset()} data-testid="workflow.reset">
                      <RotateCcw size={16} aria-hidden /> Use the standard workflow
                    </button>
                  }
                >
                  <p className="row small muted">
                    <LogIn size={15} aria-hidden /> Filed by {wf.filedBy.map(humanize).join(', ')}; a filed item enters{' '}
                    {stateLabel(lifecycleStates[0])}. Press a station to choose its model and effort.
                  </p>
                  <div className="pipeline">
                    {lifecycleStates.map((column) => {
                      const steps = stationsIn(wf, column);
                      return (
                        <div
                          key={column}
                          className="pipe-column"
                          style={{ '--tone': toneColor(stateTone(column)) } as CSSProperties}
                          data-testid={`column.stations.${column}`}
                        >
                          <h4>{stateLabel(column)}</h4>
                          {steps.length === 0 && <span className="small muted">No station</span>}
                          {steps.map((step) => (
                            <button
                              key={step.station}
                              className="pipe-step"
                              disabled={busy}
                              title={step.runnerLabels.length > 0 ? `Runner labels: ${step.runnerLabels.join(', ')}` : undefined}
                              onClick={() => void think(d, step)}
                              data-testid={`thinking.${step.station}`}
                            >
                              <span className="strong">{stationLabel(step.station)}</span>
                              <span className="tiny muted">
                                {step.model ?? 'default'} · {step.effort ?? 'default'}
                              </span>
                            </button>
                          ))}
                        </div>
                      );
                    })}
                  </div>
                </Panel>
                <Fold label="Moves between columns" icon={ArrowRight} count={wf.moves.length} testId="workflow.moves">
                  <div className="table-scroll">
                    <table className="moves">
                      <thead>
                        <tr>
                          <th>Move</th>
                          <th>Moved by</th>
                          <th>Needs</th>
                        </tr>
                      </thead>
                      <tbody>
                        {wf.moves.map((m) => (
                          <tr key={`${m.from}-${m.to}`}>
                            <td className="strong">
                              {stateLabel(m.from)} → {stateLabel(m.to)}
                            </td>
                            <td>{m.movedBy.map(humanize).join(', ')}</td>
                            <td className="muted">
                              {[
                                m.requires.length > 0 ? `A passed ${m.requires.map(stationLabel).join(', ').toLowerCase()}` : null,
                                m.reason ? 'A reason' : null,
                              ]
                                .filter(Boolean)
                                .join(' · ') || '—'}
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                </Fold>
              </>
            )}
          </Readable>
        );
      }}
    </QueryView>
  );
}
