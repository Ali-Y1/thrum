// Connections, staff only: the org's MCP servers (a Grafana, a GitHub, a Sentry),
// saved once and granted to station kinds, the board chat and routines. The list with the
// presets to start from (`#/settings/connections`, a page of the settings), and one
// connection as a form (`#/settings/connections/:name`, `#/settings/connections/new?template=grafana`): how to reach it, what it offers once checked, and who
// may use which of its tools. Its token is an org secret it names as ${NAME}.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  Activity,
  AppWindow,
  Bug,
  CircleAlert,
  CircleCheck,
  CircleDashed,
  Copy,
  GitBranch,
  Globe,
  LoaderCircle,
  Plug,
  Plus,
  RefreshCw,
  Save,
  ShieldCheck,
  Terminal,
  Trash,
  type LucideIcon,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { Link, useNavigate, useParams, useSearchParams } from 'react-router-dom';
import {
  humanize,
  stationKinds,
  type Connection,
  type ConnectionBody,
  type ConnectionServer,
  type ConnectionTool,
  type Json,
  type StationGrant,
} from '../../api/models';
import { formatTime } from '../../shared/lib/format';
import { BackButton } from '../../shared/ui/back';
import { EmptyState, IconButton, QueryView, Readable, Tag } from '../../shared/ui/common';
import { ConfirmDialog, Field } from '../../shared/ui/dialogs';
import { FormGrid, FormSection, JsonFileBar, KeyValueList, MultiChips, StringList, Toggle } from '../../shared/ui/forms';
import { useBusy, useDialog, useSession, useToast } from '../../shared/providers';
import { ScreenFrame } from '../account/screen-frame';

export const connectionsKey = (orgKey: string) => ['connections', orgKey];

/** The org's connections, for the pages that pick one (a routine's form). */
/** Where the connections live: a page of the settings. */
export const connectionsPath = '/settings/connections';

export function useConnections(orgKey: string) {
  const session = useSession();
  return useQuery({
    queryKey: connectionsKey(orgKey),
    queryFn: () => session.request((api) => api.listConnections(orgKey)),
    enabled: session.isStaff,
  });
}

interface Template {
  key: string;
  name: string;
  icon: LucideIcon;
  blurb: string;
  body: ConnectionBody;
}

/**
 * The browser preset's command: Playwright's MCP server at a pinned version, a
 * fresh in-memory profile each run, snapshots only when asked (so no page files pile up
 * among the evidence), and its files in the job's THRUM_OUT_DIR, which the runner fills in.
 */
export const browserArgs = [
  '-y',
  '@playwright/mcp@0.0.84',
  '--browser=chromium',
  '--headless',
  '--isolated',
  '--caps=devtools',
  '--snapshot-mode=none',
  '--output-dir=${THRUM_OUT_DIR}',
];

/** What verify may do with the browser: look, act, screenshot and record; never run code. */
export const browserTools = [
  'browser_navigate',
  'browser_navigate_back',
  'browser_snapshot',
  'browser_find',
  'browser_click',
  'browser_hover',
  'browser_type',
  'browser_fill_form',
  'browser_select_option',
  'browser_press_key',
  'browser_handle_dialog',
  'browser_wait_for',
  'browser_tabs',
  'browser_resize',
  'browser_close',
  'browser_console_messages',
  'browser_network_requests',
  'browser_network_request',
  'browser_take_screenshot',
  'browser_start_video',
  'browser_stop_video',
  'browser_video_chapter',
];

/** What a new connection can start from; every field stays editable. */
export const templates: Template[] = [
  {
    key: 'grafana',
    name: 'grafana',
    icon: Activity,
    blurb: 'Logs, metrics and traces (Loki, Prometheus, Tempo) through Grafana’s MCP server.',
    body: {
      title: 'Grafana',
      description: 'Production logs, metrics and traces.',
      template: 'grafana',
      server: {
        type: 'stdio',
        command: 'mcp-grafana',
        args: [],
        env: { GRAFANA_URL: 'https://your-stack.grafana.net', GRAFANA_SERVICE_ACCOUNT_TOKEN: '${GRAFANA_TOKEN}' },
      },
      grants: { stations: [] },
    },
  },
  {
    key: 'github',
    name: 'github',
    icon: GitBranch,
    blurb: 'Repositories, issues and pull requests through GitHub’s hosted MCP server.',
    body: {
      title: 'GitHub',
      description: 'Repositories, issues and pull requests.',
      template: 'github',
      server: { type: 'http', url: 'https://api.githubcopilot.com/mcp/', headers: { Authorization: 'Bearer ${GITHUB_TOKEN}' } },
      grants: { stations: [] },
    },
  },
  {
    key: 'sentry',
    name: 'sentry',
    icon: Bug,
    blurb: 'Errors and their stack traces through Sentry’s hosted MCP server.',
    body: {
      title: 'Sentry',
      description: 'Production errors and their stack traces.',
      template: 'sentry',
      server: { type: 'http', url: 'https://mcp.sentry.dev/mcp', headers: { Authorization: 'Bearer ${SENTRY_TOKEN}' } },
      grants: { stations: [] },
    },
  },
  {
    key: 'browser',
    name: 'browser',
    icon: AppWindow,
    blurb: 'A headless browser on the runner (Playwright’s MCP server), for the verify station to prove a change in the web app with screenshots and recordings.',
    body: {
      title: 'Browser',
      description:
        'A headless Chromium on the runner, to use stage’s web app as a person would. Screenshots and recordings saved by their full path in THRUM_OUT_DIR are attached to your answer.',
      template: 'browser',
      server: { type: 'stdio', command: 'npx', args: browserArgs, env: {} },
      grants: { stations: [{ station: 'verify', tools: browserTools }] },
    },
  },
  {
    key: 'http',
    name: '',
    icon: Globe,
    blurb: 'Any MCP server reached over HTTP.',
    body: { title: '', server: { type: 'http', url: '', headers: {} }, grants: { stations: [] } },
  },
  {
    key: 'stdio',
    name: '',
    icon: Terminal,
    blurb: 'An MCP server started as a command on a runner that may start commands.',
    body: { title: '', server: { type: 'stdio', command: '', args: [], env: {} }, grants: { stations: [] } },
  },
];

const iconOf = (c: { template: string | null; kind: string }): LucideIcon =>
  templates.find((t) => t.key === c.template)?.icon ?? (c.kind === 'stdio' ? Terminal : Globe);

/** Who may use a connection, in words. */
function usedBy(c: Connection): string {
  const who = [
    ...(c.body.grants?.stations ?? []).map((g) => humanize(g.station)),
    ...(c.body.grants?.chat ? [`chat (${c.body.grants.chat.roles.join(', ')})`] : []),
    ...c.routines.map((r) => `routine ${r}`),
  ];
  return who.length === 0 ? 'Nobody yet' : who.join(', ');
}

export function HealthTag({ c }: { c: Pick<Connection, 'health' | 'healthMessage'> }) {
  const [icon, tone, label] =
    c.health === 'ok'
      ? [CircleCheck, 'primary' as const, 'Works']
      : c.health === 'failed'
        ? [CircleAlert, 'error' as const, 'Failing']
        : c.health === 'checking'
          ? [LoaderCircle, 'tertiary' as const, 'Checking']
          : [CircleDashed, 'muted' as const, 'Not checked'];
  return (
    <Tag tone={tone} icon={icon} title={c.healthMessage ?? undefined} testId="connection.health">
      {label}
    </Tag>
  );
}

export function ConnectionsScreen({ embedded = false }: { embedded?: boolean }) {
  const session = useSession();
  const navigate = useNavigate();
  const org = session.org!;
  const list = useConnections(org.key);
  return (
    <ScreenFrame
      embedded={embedded}
      title="Connections"
      actions={
        <>
          <IconButton icon={Plus} label="New connection" onClick={() => navigate(`${connectionsPath}/new`)} testId="connections.new" />
          <IconButton icon={RefreshCw} label="Refresh" onClick={() => void list.refetch()} />
        </>
      }
    >
        <Readable width={980}>
          <p className="muted lead">
            A connection is an MCP server the board’s agents may use: a Grafana for logs, a GitHub, a Sentry. Save it
            once, check what it offers, then choose which stations, chats and routines may call which of its tools. Its
            token stays an org secret.
          </p>
          <QueryView query={list}>
            {(rows) => (
              <div className="stack">
                {rows.length > 0 && (
                  <div className="tile-grid" data-testid="connections.list">
                    {rows.map((c) => {
                      const Icon = iconOf(c);
                      return (
                        <Link
                          key={c.name}
                          to={`${connectionsPath}/${encodeURIComponent(c.name)}`}
                          className="tile"
                          data-testid={`connection.${c.name}`}
                        >
                          <div className="tile-head">
                            <span className="tile-icon">
                              <Icon size={20} aria-hidden />
                            </span>
                            <span className="tile-title">
                              <strong>{c.title}</strong>
                              <span className="muted small mono">{c.name}</span>
                            </span>
                            <HealthTag c={c} />
                          </div>
                          {c.description && <p className="small">{c.description}</p>}
                          <div className="tile-foot small muted">
                            <span>{c.kind === 'stdio' ? 'Command' : 'HTTP'}</span>
                            {c.tools && <span>{c.tools.length} tools</span>}
                            {!c.enabled && <span>Off</span>}
                            <span>Used by: {usedBy(c)}</span>
                          </div>
                        </Link>
                      );
                    })}
                  </div>
                )}
                {rows.length === 0 && (
                  <EmptyState icon={Plug} title="No connections yet" text="Start from one of these; every field stays yours to change." />
                )}
                <h3 className="section-title">Add a connection</h3>
                <div className="tile-grid" data-testid="connections.templates">
                  {templates.map((t) => (
                    <Link
                      key={t.key}
                      to={`${connectionsPath}/new?template=${t.key}`}
                      className="tile tile-add"
                      data-testid={`template.${t.key}`}
                    >
                      <div className="tile-head">
                        <span className="tile-icon">
                          <t.icon size={20} aria-hidden />
                        </span>
                        <strong>{t.body.title || (t.key === 'http' ? 'HTTP server' : 'Command')}</strong>
                      </div>
                      <p className="small muted">{t.blurb}</p>
                    </Link>
                  ))}
                </div>
              </div>
            )}
          </QueryView>
        </Readable>
    </ScreenFrame>
  );
}

export function ConnectionScreen({ embedded = false, name: given }: { embedded?: boolean; name?: string }) {
  const session = useSession();
  const org = session.org!;
  const params = useParams();
  const name = given ?? params.name ?? 'new';
  const creating = name === 'new';
  const one = useQuery({
    queryKey: ['connection', org.key, name],
    queryFn: () => session.request((api) => api.getConnection(org.key, name)),
    enabled: !creating,
  });
  return (
    <ScreenFrame
      embedded={embedded}
      leading={<BackButton fallback={connectionsPath} />}
      title={creating ? 'New connection' : (one.data?.title ?? name)}
    >
        <Readable width={900}>
          {creating ? (
            <ConnectionForm orgKey={org.key} existing={null} />
          ) : (
            <QueryView query={one}>{(c) => <ConnectionForm key={c.updatedAt.getTime()} orgKey={org.key} existing={c} />}</QueryView>
          )}
        </Readable>
    </ScreenFrame>
  );
}

/** A credential-looking header or variable with a value in clear: the board refuses it. */
const holdsCredential = (key: string) =>
  ['authorization', 'token', 'secret', 'password', 'api-key', 'api_key', 'apikey', 'cookie'].some((w) =>
    key.toLowerCase().includes(w),
  );

/**
 * What an uploaded file holds as a connection: a connection's own body, Claude Code's
 * `{ "mcpServers": { name: server } }` (its first server), or one server.
 */
export function fromJson(json: Json): { name?: string; body: ConnectionBody } | null {
  const toServer = (s: Json): ConnectionServer | null => {
    if (typeof s['url'] === 'string') {
      return { type: 'http', url: s['url'], headers: (s['headers'] as Record<string, string>) ?? {} };
    }
    if (typeof s['command'] === 'string') {
      return {
        type: 'stdio',
        command: s['command'],
        args: Array.isArray(s['args']) ? (s['args'] as unknown[]).map(String) : [],
        env: (s['env'] as Record<string, string>) ?? {},
      };
    }
    return null;
  };
  if (json['server'] && typeof json['server'] === 'object') return { body: json as unknown as ConnectionBody };
  const servers = json['mcpServers'];
  if (servers && typeof servers === 'object' && !Array.isArray(servers)) {
    const [first] = Object.entries(servers as Record<string, Json>);
    if (!first) return null;
    const server = toServer(first[1]);
    return server ? { name: first[0], body: { title: first[0], server, grants: { stations: [] } } } : null;
  }
  const server = toServer(json);
  return server ? { body: { title: '', server, grants: { stations: [] } } } : null;
}

function ConnectionForm({ orgKey, existing }: { orgKey: string; existing: Connection | null }) {
  const session = useSession();
  const navigate = useNavigate();
  const queries = useQueryClient();
  const dialog = useDialog();
  const toast = useToast();
  const { busy, run } = useBusy();
  const [params] = useSearchParams();
  const template = templates.find((t) => t.key === params.get('template'));
  const [name, setName] = useState(existing?.name ?? template?.name ?? '');
  const [body, setBody] = useState<ConnectionBody>(existing?.body ?? template?.body ?? templates[3]!.body);
  // Remounts the fields an upload replaced.
  const [version, setVersion] = useState(0);
  const [problem, setProblem] = useState<string | null>(null);
  const secrets = useQuery({
    queryKey: ['secrets', orgKey],
    queryFn: () => session.request((api) => api.listSecrets(orgKey)),
  });
  const marked = (secrets.data ?? []).filter((s) => s.connections).map((s) => s.name);
  const server = body.server;
  const set = (patch: Partial<ConnectionBody>) => setBody((b) => ({ ...b, ...patch }));
  const setServer = (s: ConnectionServer) => set({ server: s });
  const grants = body.grants ?? { stations: [] };
  const setGrants = (g: NonNullable<ConnectionBody['grants']>) => set({ grants: g });
  const catalog: ConnectionTool[] | null = existing?.tools ?? null;
  const clearValues = useMemo(() => {
    const pairs = server.type === 'http' ? Object.entries(server.headers ?? {}) : Object.entries(server.env ?? {});
    return pairs.filter(([k, v]) => holdsCredential(k) && !v.includes('${')).map(([k]) => k);
  }, [server]);

  const refresh = () => {
    void queries.invalidateQueries({ queryKey: connectionsKey(orgKey) });
    void queries.invalidateQueries({ queryKey: ['connection', orgKey] });
  };

  const save = () => {
    const target = existing?.name ?? name.trim();
    if (!/^[a-z0-9][a-z0-9-]{0,31}$/.test(target) || target === 'thrum') {
      setProblem('A name is lower-case letters, digits and -, such as grafana-prod; not thrum.');
      return;
    }
    setProblem(null);
    void run(async () => {
      await session.request((api) => api.putConnection(orgKey, target, body));
      refresh();
      toast('Saved.');
      if (!existing) navigate(`${connectionsPath}/${encodeURIComponent(target)}`, { replace: true });
    });
  };

  const check = () =>
    run(async () => {
      const c = await session.request((api) => api.checkConnection(orgKey, existing!.name));
      queries.setQueryData(['connection', orgKey, existing!.name], c);
      refresh();
      toast(c.health === 'ok' ? `It works: ${c.tools?.length ?? 0} tools.` : c.health === 'checking' ? 'A runner will check it.' : 'The check failed.');
    });

  const remove = async () => {
    const ok = await dialog<boolean>((close) => (
      <ConfirmDialog
        title={`Delete ${existing!.name}?`}
        body="No station, chat or routine gets it any more. A routine that names it must drop it first."
        action="Delete"
        close={close}
        testId="connection.delete.confirm"
      />
    ));
    if (!ok) return;
    await run(async () => {
      await session.request((api) => api.deleteConnection(orgKey, existing!.name));
      refresh();
      navigate(connectionsPath, { replace: true });
    });
  };

  const stationGrant = (kind: string) => grants.stations?.find((g) => g.station === kind);
  const setStation = (kind: string, g: StationGrant | null) =>
    setGrants({
      ...grants,
      stations: [...(grants.stations ?? []).filter((x) => x.station !== kind), ...(g ? [g] : [])].sort(
        (a, b) => stationKinds.indexOf(a.station as never) - stationKinds.indexOf(b.station as never),
      ),
    });

  return (
    <div className="stack" key={version}>
      {existing && (
        <div className="wrap" data-testid="connection.summary">
          <HealthTag c={existing} />
          <Tag>{existing.kind === 'stdio' ? 'Command' : 'HTTP'}</Tag>
          {existing.checkedAt && <Tag>Checked {formatTime(existing.checkedAt)}</Tag>}
          {existing.updatedBy && <Tag>Saved by {existing.updatedBy}</Tag>}
        </div>
      )}

      <FormSection title="What it is" description="How people and agents will know it.">
        <FormGrid>
          <Field label="Title" value={body.title} onChange={(v) => set({ title: v })} hint="Grafana" testId="connection.title" />
          {existing ? (
            <Field label="Name" value={existing.name} onChange={() => {}} helper="Its tools are named mcp__<name>__<tool>; it cannot change." mono />
          ) : (
            <Field
              label="Name"
              value={name}
              onChange={(v) => setName(v.toLowerCase())}
              hint="grafana"
              helper="Lower-case letters, digits and -. Its tools are named mcp__<name>__<tool>."
              testId="connection.name"
            />
          )}
        </FormGrid>
        <Field
          label="What agents use it for"
          value={body.description ?? ''}
          onChange={(v) => set({ description: v })}
          multiline
          rows={2}
          hint="Production logs, metrics and traces of the api and web services."
          helper="Agents read this line in their prompt."
          testId="connection.description"
        />
        <Toggle label="On" checked={body.enabled ?? true} onChange={(v) => set({ enabled: v })} helper="Off, no run gets it." testId="connection.enabled" />
      </FormSection>

      <FormSection
        title="How to reach it"
        description={
          server.type === 'stdio'
            ? 'A command the runner starts. Only runners started with --mcp-commands run it.'
            : 'An MCP server the runner reaches over HTTP.'
        }
      >
        <div className="segmented" role="radiogroup" aria-label="Kind">
          {(['http', 'stdio'] as const).map((k) => (
            <button
              key={k}
              type="button"
              role="radio"
              aria-checked={server.type === k}
              className={server.type === k ? 'selected' : ''}
              onClick={() =>
                server.type !== k &&
                setServer(k === 'http' ? { type: 'http', url: '', headers: {} } : { type: 'stdio', command: '', args: [], env: {} })
              }
              data-testid={`connection.kind.${k}`}
            >
              {k === 'http' ? 'HTTP server' : 'Command'}
            </button>
          ))}
        </div>
        {server.type === 'http' ? (
          <>
            <Field
              label="URL"
              value={server.url}
              onChange={(v) => setServer({ ...server, url: v })}
              hint="https://mcp.example.com/mcp"
              testId="connection.url"
            />
            <KeyValueList
              key={`h-${version}`}
              label="Headers"
              value={server.headers ?? {}}
              onChange={(h) => setServer({ ...server, headers: h })}
              keyHint="Authorization"
              valueHint="Bearer ${GRAFANA_TOKEN}"
              addLabel="Add a header"
              testId="connection.headers"
            />
          </>
        ) : (
          <>
            <Field
              label="Command"
              value={server.command}
              onChange={(v) => setServer({ ...server, command: v })}
              hint="mcp-grafana"
              helper="On the runner's PATH: a binary, npx or uvx."
              mono
              testId="connection.command"
            />
            <StringList
              key={`a-${version}`}
              label="Arguments"
              values={server.args ?? []}
              onChange={(a) => setServer({ ...server, args: a })}
              placeholder="Type one and press Enter"
              mono
              testId="connection.args"
            />
            <KeyValueList
              key={`e-${version}`}
              label="Environment"
              value={server.env ?? {}}
              onChange={(e) => setServer({ ...server, env: e })}
              keyHint="GRAFANA_URL"
              valueHint="https://your-stack.grafana.net"
              addLabel="Add a variable"
              testId="connection.env"
            />
          </>
        )}
        <div className="callout" data-testid="connection.secrets">
          <ShieldCheck size={18} aria-hidden />
          <div className="stack tight">
            <span className="small">
              Put a token in an org secret marked “Connections may name it”, then write its name as{' '}
              <span className="mono">{'${NAME}'}</span> in a value. A value is never stored in clear.
            </span>
            {marked.length > 0 ? (
              <div className="wrap">
                {marked.map((n) => (
                  <button
                    key={n}
                    type="button"
                    className="chip mono"
                    title="Copy"
                    onClick={() => {
                      void navigator.clipboard?.writeText(`\${${n}}`);
                      toast(`Copied \${${n}}.`);
                    }}
                  >
                    <Copy size={14} aria-hidden /> {`\${${n}}`}
                  </button>
                ))}
              </div>
            ) : (
              <span className="small muted">No secret is marked for connections yet.</span>
            )}
            <Link to="/settings/secrets" className="small">
              Open Secrets
            </Link>
          </div>
        </div>
        {clearValues.length > 0 && (
          <p className="error-text" role="alert" data-testid="connection.clear">
            {clearValues.join(', ')} {clearValues.length === 1 ? 'holds' : 'hold'} a credential in clear: set it as a secret
            and write {'${NAME}'}.
          </p>
        )}
      </FormSection>

      {existing && (
        <FormSection
          title="What it offers"
          description="The board asks the server for its tools: an HTTP server at once, a command on a runner that may start commands."
          actions={
            <button type="button" className="btn outlined" disabled={busy} onClick={() => void check()} data-testid="connection.check">
              <RefreshCw size={16} aria-hidden /> Check now
            </button>
          }
          testId="connection.tools"
        >
          {existing.healthMessage && (
            <p className={existing.health === 'failed' ? 'error-text' : 'small muted'}>{existing.healthMessage}</p>
          )}
          {catalog == null ? (
            <p className="small muted">Not checked yet: check it to see its tools and to pick them below.</p>
          ) : (
            <div className="tool-list">
              {catalog.map((t) => (
                <div key={t.name} className="tool-row">
                  <span className="mono">{t.name}</span>
                  <span className="small muted">{t.description}</span>
                </div>
              ))}
            </div>
          )}
        </FormSection>
      )}

      <FormSection
        title="Who may use it"
        description="Each station kind, the chat of a role, and each routine gets only what you grant here (or in the routine)."
        testId="connection.grants"
      >
        <div className="grant-list">
          {stationKinds.map((kind) => {
            const g = stationGrant(kind);
            return (
              <div key={kind} className="grant-row" data-testid={`grant.${kind}`}>
                <Toggle
                  label={humanize(kind)}
                  checked={g != null}
                  onChange={(on) => setStation(kind, on ? { station: kind, tools: [] } : null)}
                  testId={`grant.${kind}.on`}
                />
                {g && (
                  <ToolPicker
                    catalog={catalog}
                    tools={g.tools ?? []}
                    onChange={(tools) => setStation(kind, { station: kind, tools })}
                    testId={`grant.${kind}.tools`}
                  />
                )}
              </div>
            );
          })}
          <div className="grant-row" data-testid="grant.chat">
            <Toggle
              label="Board chat"
              checked={grants.chat != null}
              onChange={(on) => setGrants({ ...grants, chat: on ? { roles: ['staff'], tools: [] } : undefined })}
              helper="The chat runs with its person's access; give reporters a server only if they may read what it holds."
              testId="grant.chat.on"
            />
            {grants.chat && (
              <>
                <MultiChips
                  label="For"
                  options={[
                    { value: 'staff', label: 'Staff' },
                    { value: 'tester', label: 'Testers' },
                    { value: 'reporter', label: 'Reporters' },
                  ]}
                  values={grants.chat.roles}
                  onChange={(roles) => setGrants({ ...grants, chat: { ...grants.chat!, roles } })}
                  testId="grant.chat.roles"
                />
                <ToolPicker
                  catalog={catalog}
                  tools={grants.chat.tools ?? []}
                  onChange={(tools) => setGrants({ ...grants, chat: { ...grants.chat!, tools } })}
                  testId="grant.chat.tools"
                />
              </>
            )}
          </div>
          {existing && existing.routines.length > 0 && (
            <div className="grant-row">
              <span className="field-label">Routines</span>
              <div className="wrap">
                {existing.routines.map((r) => (
                  <Link key={r} to={`/routines/${encodeURIComponent(r)}`} className="chip">
                    {r}
                  </Link>
                ))}
              </div>
              <span className="field-helper">A routine picks its connections and their tools in its own settings.</span>
            </div>
          )}
        </div>
      </FormSection>

      {problem && (
        <p className="error-text" role="alert">
          {problem}
        </p>
      )}
      <div className="form-actions">
        <div className="wrap">
          <button className="btn filled" disabled={busy} onClick={save} data-testid="connection.save">
            <Save size={18} aria-hidden /> Save
          </button>
          {existing && (
            <button className="btn text" disabled={busy} onClick={() => void remove()} data-testid="connection.delete">
              <Trash size={18} aria-hidden /> Delete
            </button>
          )}
        </div>
        <JsonFileBar
          value={body as unknown as Json}
          fileName={`${existing?.name ?? (name || 'connection')}.connection.json`}
          onLoad={(json) => {
            const read = fromJson(json);
            if (!read) {
              setProblem('That file holds no connection: a connection, Claude Code’s mcpServers, or one server.');
              return;
            }
            setProblem(null);
            setBody(read.body);
            if (!existing && read.name) setName(read.name.toLowerCase().replace(/[^a-z0-9-]/g, '-'));
            setVersion((v) => v + 1);
            toast('Loaded into the form: check it, then save.');
          }}
          onError={setProblem}
          testId="connection.json"
        />
      </div>
    </div>
  );
}

/** Every tool, or some: the checked catalog's names as chips, else names typed in. */
export function ToolPicker({
  catalog,
  tools,
  onChange,
  testId,
}: {
  catalog: ConnectionTool[] | null;
  tools: string[];
  onChange: (tools: string[]) => void;
  testId?: string;
}) {
  const all = tools.length === 0;
  return (
    <div className="stack tight" data-testid={testId}>
      <div className="wrap">
        <button type="button" className={`chip${all ? ' selected' : ''}`} onClick={() => onChange([])} data-testid={testId ? `${testId}.all` : undefined}>
          Every tool
        </button>
        <button
          type="button"
          className={`chip${!all ? ' selected' : ''}`}
          onClick={() => all && catalog?.[0] && onChange([catalog[0].name])}
          disabled={all && !catalog?.length}
          title={all && !catalog?.length ? 'Check the connection first, or type tool names below' : undefined}
          data-testid={testId ? `${testId}.some` : undefined}
        >
          Only some
        </button>
      </div>
      {catalog && catalog.length > 0 ? (
        !all && (
          <MultiChips
            options={catalog.map((t) => ({ value: t.name, label: t.name, title: t.description }))}
            values={tools}
            onChange={onChange}
            testId={testId ? `${testId}.pick` : undefined}
          />
        )
      ) : (
        <StringList
          label="Tool names (empty: every tool)"
          values={tools}
          onChange={onChange}
          placeholder="query_loki_logs"
          mono
          testId={testId ? `${testId}.names` : undefined}
        />
      )}
    </div>
  );
}

/**
 * A station's side of the grants: every connection of the org, with a switch that grants it to
 * station kind [station] and the tools it may call. Each change saves that connection's grants
 * at once; the connection's own page shows the same.
 */
export function StationConnections({ orgKey, station }: { orgKey: string; station: string }) {
  const session = useSession();
  const queries = useQueryClient();
  const toast = useToast();
  const { busy, run } = useBusy();
  const list = useConnections(orgKey);
  const grant = (c: Connection, g: StationGrant | null) =>
    run(async () => {
      const grants = c.body.grants ?? { stations: [] };
      const stations = [...(grants.stations ?? []).filter((x) => x.station !== station), ...(g ? [g] : [])].sort(
        (a, b) => stationKinds.indexOf(a.station as never) - stationKinds.indexOf(b.station as never),
      );
      const saved = await session.request((api) => api.putConnection(orgKey, c.name, { ...c.body, grants: { ...grants, stations } }));
      queries.setQueryData(connectionsKey(orgKey), (old: Connection[] | undefined) =>
        old?.map((x) => (x.name === saved.name ? saved : x)),
      );
      void queries.invalidateQueries({ queryKey: ['connection', orgKey, c.name] });
      toast(g ? `${c.title}: granted to ${humanize(station)}.` : `${c.title}: no longer for ${humanize(station)}.`);
    });
  return (
    <QueryView query={list}>
      {(rows) =>
        rows.length === 0 ? (
          <p className="small muted" data-testid="station.connections.empty">
            The org has no connections yet. <Link to={connectionsPath}>Add one</Link> (a Grafana, a GitHub, a Sentry), then
            grant it here.
          </p>
        ) : (
          <div className="grant-list" data-testid="station.connections">
            {rows.map((c) => {
              const g = c.body.grants?.stations?.find((x) => x.station === station);
              return (
                <div key={c.name} className="grant-row" data-testid={`station.connection.${c.name}`}>
                  <div className="wrap">
                    <Toggle
                      label={c.title}
                      helper={[
                        c.name,
                        c.kind === 'stdio' ? 'command: only on runners with --mcp-commands' : 'HTTP',
                        c.enabled ? null : 'off',
                        c.description || null,
                      ]
                        .filter(Boolean)
                        .join(' · ')}
                      checked={g != null}
                      onChange={(on) => {
                        if (!busy) void grant(c, on ? { station, tools: [] } : null);
                      }}
                      testId={`station.connection.${c.name}.on`}
                    />
                    <HealthTag c={c} />
                    <Link to={`/connections/${encodeURIComponent(c.name)}`} className="small">
                      Open
                    </Link>
                  </div>
                  {g && (
                    <ToolPicker
                      catalog={c.tools}
                      tools={g.tools ?? []}
                      onChange={(tools) => {
                        if (!busy) void grant(c, { station, tools });
                      }}
                      testId={`station.connection.${c.name}.tools`}
                    />
                  )}
                </div>
              );
            })}
          </div>
        )
      }
    </QueryView>
  );
}
