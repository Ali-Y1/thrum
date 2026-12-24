// Insights (staff): what the board delivers (features, bugs,
// pull requests and commits), then what is open and where it waits, how long items
// take, and how each station does. Items follow the space chosen in the profile and
// the project chosen here (shared with the board); pull requests and commits are the
// repositories' own.

import { useQuery } from '@tanstack/react-query';
import {
  ChevronRight,
  ClipboardCheck,
  GitCommitHorizontal,
  GitMerge,
  Hourglass,
  Inbox,
  ListChecks,
  MessagesSquare,
  ShieldAlert,
  Timer,
  Unlink,
  ChartLine,
  RefreshCw,
  type LucideIcon,
} from 'lucide-react';
import { useState, type CSSProperties } from 'react';
import { useNavigate } from 'react-router-dom';
import {
  aiShare,
  insightsEmpty,
  kindCounts,
  openItems,
  passRate,
  percentLabel,
  stateLabel,
  stationLabel,
  waitingForYou,
  type CommitInsights,
  type Insights,
  type PullRequestInsights,
  type Reviews as ReviewInsights,
  type Spread,
  type StationStats,
  type Week,
} from '../../api/models';
import { formatCount, formatDuration, formatHours, formatTime, formatWeek } from '../../shared/lib/format';
import { AccountMenu } from '../account/account';
import {
  EmptyState,
  IconButton,
  kindIcon,
  PageTitle,
  ProjectChips,
  QueryView,
  Readable,
  Section,
  Segmented,
  StateTag,
  TopBar,
  stateTone,
  toneColor,
  verdictTone,
} from '../../shared/ui/common';
import { projectShown, useProjects, useSession } from '../../shared/providers';

const periods = [7, 30, 90];

export function InsightsScreen() {
  const session = useSession();
  const navigate = useNavigate();
  const org = session.org!;
  const [days, setDays] = useState(30);
  // The board's space; insights have no internal-only cut yet, so Internal reads as every space.
  const spaceId = session.space && session.space.id !== 'internal' ? session.space.id : null;
  const projects = useProjects(org.key);
  const project = projectShown(projects.data, session.projectFilter);
  const insights = useQuery({
    queryKey: ['insights', org.key, { days, spaceId, project }],
    queryFn: () => session.request((api) => api.insights(org.key, { days, spaceId, project })),
    enabled: !projects.isPending,
  });
  return (
    <div className="page">
      <TopBar
        title={<PageTitle title="Insights" />}
        actions={
          <>
            <IconButton icon={RefreshCw} label="Refresh" onClick={() => void insights.refetch()} />
            <AccountMenu />
          </>
        }
      />
      <div className="page-body">
        <Readable width={1100}>
          <div className="wrap insights-head">
            <Segmented
              testId="insights.period"
              value={days}
              onChange={setDays}
              options={periods.map((d) => ({ value: d, label: `${d} days` }))}
            />
            {insights.data && <span className="muted small">Last {insights.data.days} days</span>}
            {(projects.data?.length ?? 0) > 1 && (
              <span className="wrap" data-testid="insights.projects">
                <ProjectChips
                  projects={projects.data!}
                  selected={project}
                  onSelect={(slug) => session.selectProjectFilter(slug)}
                />
              </span>
            )}
          </div>
          <QueryView query={insights}>
            {(i) =>
              insightsEmpty(i) ? (
                <EmptyState
                  testId="insights.empty"
                  icon={ChartLine}
                  title="Nothing to show yet"
                  text="Insights appear once items are filed, stations run, and the repositories have pull requests and commits."
                />
              ) : (
                <InsightsContent i={i} onOpenStation={(s) => navigate(`/stations/${encodeURIComponent(s)}`)} />
              )
            }
          </QueryView>
        </Readable>
      </div>
    </div>
  );
}

function InsightsContent({ i, onOpenStation }: { i: Insights; onOpenStation: (station: string) => void }) {
  const allRepositories = (
    <span className="muted small" data-testid="insights.repositories">
      All repositories
    </span>
  );
  return (
    <div className="insights">
      <Tiles i={i} />
      <Section title="Features, bugs and tasks">
        <Kinds i={i} />
      </Section>
      <Section title="Pull requests" trailing={allRepositories}>
        <PullRequests pr={i.pullRequests} />
      </Section>
      <Section title="Commits" trailing={allRepositories}>
        <Commits commits={i.commits} />
      </Section>
      <div className="two-up">
        <Section title="Where items are">
          <WhereItemsAre open={i.open} />
        </Section>
        <Section title="What waits">
          <Waits i={i} />
        </Section>
      </div>
      <Section title="Items, last 8 weeks">
        <div className="card padded">
          <WeeklyBars
            testId="items.weeks"
            weeks={i.weeks.map((w) => w.starts)}
            series={[
              { label: 'Filed', color: 'var(--series-1)', values: i.weeks.map((w: Week) => w.filed) },
              { label: 'Done', color: 'var(--series-2)', values: i.weeks.map((w) => w.done) },
              { label: "Won't do", color: 'var(--series-other)', values: i.weeks.map((w) => w.wontDo) },
            ]}
          />
        </div>
      </Section>
      <Section title="Time in each column">
        <ColumnTimes columns={i.columnHours} />
      </Section>
      <Section title="Stations">
        <Stations stations={i.stations} onOpen={onOpenStation} />
      </Section>
      <Section title="Reviews">
        <Reviews reviews={i.reviews} />
      </Section>
    </div>
  );
}

/** A headline number with its label, an icon and a detail. */
function Tile({ label, value, icon: Icon, detail, testId }: { label: string; value: string; icon: LucideIcon; detail?: string; testId: string }) {
  return (
    <div className="card padded tile" data-testid={testId}>
      <span className="row muted small">
        <Icon size={16} aria-hidden />
        <span className="ellipsis">{label}</span>
      </span>
      <span className="tile-value">{value}</span>
      {detail && <span className="muted small clamp-2">{detail}</span>}
    </div>
  );
}

function Tiles({ i }: { i: Insights }) {
  const pr = i.pullRequests;
  const commits = i.commits;
  const features = kindCounts(i, 'feature');
  const bugs = kindCounts(i, 'bug');
  const share = aiShare(commits);
  const notConnected = 'not connected to GitHub';
  return (
    <div className="tiles">
      <Tile testId="tile.features" label="Features shipped" value={`${features.done}`} icon={kindIcon('feature')} detail={`${features.open} open`} />
      <Tile testId="tile.bugs" label="Bugs fixed" value={`${bugs.done}`} icon={kindIcon('bug')} detail={`${bugs.open} open`} />
      <Tile
        testId="tile.merged"
        label="PRs merged"
        value={pr.syncedAt ? `${pr.merged}` : '—'}
        icon={GitMerge}
        detail={pr.syncedAt ? `${pr.open} open` : notConnected}
      />
      <Tile
        testId="tile.merge"
        label="Time to merge"
        value={pr.syncedAt ? formatHours(pr.mergeHours.median) : '—'}
        icon={Timer}
        detail={
          !pr.syncedAt
            ? notConnected
            : pr.mergeHours.p90 == null
              ? 'median'
              : `median · 90% within ${formatHours(pr.mergeHours.p90)}`
        }
      />
      <Tile
        testId="tile.commits"
        label="Commits"
        value={commits.syncedAt ? `${commits.total}` : '—'}
        icon={GitCommitHorizontal}
        detail={!commits.syncedAt ? notConnected : share == null ? `none in ${i.days} days` : `${share}% with Claude`}
      />
      <Tile
        testId="tile.open"
        label="Open items"
        value={`${openItems(i)}`}
        icon={Inbox}
        detail={`${i.working} working · ${waitingForYou(i)} wait for you`}
      />
    </div>
  );
}

/** Features, bugs and tasks: open now, filed and done in the period. */
function Kinds({ i }: { i: Insights }) {
  const kinds: [string, string][] = [
    ['feature', 'Features'],
    ['bug', 'Bugs'],
    ['task', 'Tasks'],
  ];
  return (
    <div className="card padded">
      <table className="numbers">
        <thead>
          <tr>
            <th />
            <th>Open</th>
            <th>Filed</th>
            <th>Done</th>
          </tr>
        </thead>
        <tbody>
          {kinds.map(([kind, label]) => {
            const Icon = kindIcon(kind);
            const c = kindCounts(i, kind);
            return (
              <tr key={kind} data-testid={`kind.${kind}`}>
                <td>
                  <span className="row">
                    <Icon size={18} aria-hidden /> {label}
                  </span>
                </td>
                <td>{c.open}</td>
                <td>{c.filed}</td>
                <td>{c.done}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

const Stat = ({ label, value, testId }: { label: string; value: string; testId: string }) => (
  <div className="stat" data-testid={testId}>
    <span className="stat-value">{value}</span>
    <span className="muted small">{label}</span>
  </div>
);

/** Said where GitHub's numbers would be, while the board cannot read them. */
const NotConnected = ({ testId }: { testId: string }) => (
  <div className="card padded" data-testid={testId}>
    <span className="row">
      <Unlink size={20} aria-hidden />
      <span>Not connected to GitHub yet: the board needs a GitHub token (THRUM_GITHUB_TOKEN).</span>
    </span>
  </div>
);

const Synced = ({ at }: { at: Date }) => <p className="muted small">Read from GitHub {formatTime(at)}</p>;

function PullRequests({ pr }: { pr: PullRequestInsights }) {
  if (!pr.syncedAt) return <NotConnected testId="pr.notConnected" />;
  const drafts = pr.draft === 0 ? '' : ` (${pr.draft} draft${pr.draft === 1 ? '' : 's'})`;
  return (
    <div className="card padded">
      <div className="wrap stats">
        <Stat testId="pr.open" label={`open${drafts}`} value={`${pr.open}`} />
        <Stat testId="pr.opened" label="opened" value={`${pr.opened}`} />
        <Stat testId="pr.merged" label="merged" value={`${pr.merged}`} />
        <Stat testId="pr.board" label="merged, built on the board" value={`${pr.fromBoard} of ${pr.merged}`} />
        <Stat
          testId="pr.time"
          label={pr.mergeHours.p90 == null ? 'median time to merge' : `median to merge · 90% within ${formatHours(pr.mergeHours.p90)}`}
          value={formatHours(pr.mergeHours.median)}
        />
        <Stat testId="pr.lines" label="lines added / removed, merged" value={`+${formatCount(pr.additions)} / −${formatCount(pr.deletions)}`} />
      </div>
      <WeeklyBars
        testId="pr.weeks"
        weeks={pr.weeks.map((w) => w.starts)}
        series={[
          { label: 'Opened', color: 'var(--series-1)', values: pr.weeks.map((w) => w.opened) },
          { label: 'Merged', color: 'var(--series-2)', values: pr.weeks.map((w) => w.merged) },
        ]}
      />
      {pr.repositories.length > 0 && (
        <RepositoryTable
          headers={['Open', 'Opened', 'Merged']}
          rows={pr.repositories.map((r) => ({
            key: `pr.repo.${r.repository}`,
            name: r.repository,
            values: [r.open, r.opened, r.merged],
          }))}
        />
      )}
      <Synced at={pr.syncedAt} />
    </div>
  );
}

const commitColor = (kind: string) =>
  kind === 'feat' ? 'var(--series-1)' : kind === 'fix' ? 'var(--series-2)' : 'var(--series-other)';

function Commits({ commits }: { commits: CommitInsights }) {
  if (!commits.syncedAt) return <NotConnected testId="commits.notConnected" />;
  const share = aiShare(commits);
  const most = Math.max(0, ...commits.kinds.map((k) => k.count));
  return (
    <div className="card padded">
      <div className="wrap stats">
        <Stat testId="commits.total" label="commits" value={`${commits.total}`} />
        <Stat testId="commits.merges" label="of them merges" value={`${commits.merges}`} />
        <Stat testId="commits.ai" label="co-authored by Claude" value={share == null ? '—' : `${share}% · ${commits.ai}`} />
      </div>
      {share != null && (
        <div className="meter" role="meter" aria-valuenow={share} aria-valuemin={0} aria-valuemax={100} aria-label="Co-authored by Claude" data-testid="commits.aiBar">
          <span style={{ width: `${share}%` }} />
        </div>
      )}
      <WeeklyBars
        testId="commits.weeks"
        stacked
        weeks={commits.weeks.map((w) => w.starts)}
        series={[
          { label: 'feat', color: commitColor('feat'), values: commits.weeks.map((w) => w.feat) },
          { label: 'fix', color: commitColor('fix'), values: commits.weeks.map((w) => w.fix) },
          {
            label: 'other',
            color: commitColor('other'),
            values: commits.weeks.map((w) => Math.min(Math.max(w.count - w.feat - w.fix, 0), w.count)),
          },
        ]}
      />
      {commits.kinds.length > 0 && (
        <>
          <h4>By type</h4>
          {commits.kinds.map((k) => (
            <HBar
              key={k.kind}
              testId={`commit.kind.${k.kind}`}
              label={<span className="mono small">{k.kind}</span>}
              value={k.count}
              most={most}
              color={commitColor(k.kind)}
            />
          ))}
        </>
      )}
      {commits.repositories.length > 0 && (
        <RepositoryTable
          headers={['Commits']}
          rows={commits.repositories.map((r) => ({ key: `commit.repo.${r.repository}`, name: r.repository, values: [r.count] }))}
        />
      )}
      {commits.merges > 0 && <p className="muted small">Merge commits are counted in the total, not by type.</p>}
      <Synced at={commits.syncedAt} />
    </div>
  );
}

/** One row per repository, with a number per column. */
function RepositoryTable({ headers, rows }: { headers: string[]; rows: { key: string; name: string; values: number[] }[] }) {
  return (
    <table className="numbers repositories">
      <thead>
        <tr>
          <th>Repository</th>
          {headers.map((h) => (
            <th key={h}>{h}</th>
          ))}
        </tr>
      </thead>
      <tbody>
        {rows.map((r) => (
          <tr key={r.key} data-testid={r.key}>
            <td className="ellipsis">{r.name}</td>
            {r.values.map((v, n) => (
              <td key={n}>{v}</td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/** A label, a bar in proportion to [most], and the number. */
function HBar({ label, value, most, color, testId }: { label: React.ReactNode; value: number; most: number; color: string; testId: string }) {
  const width = most === 0 ? 0 : (value / most) * 100;
  return (
    <div className="hbar" data-testid={testId} title={`${value}`}>
      <span className="hbar-label">{label}</span>
      <span className="hbar-track">
        <span style={{ width: `${width}%`, minWidth: value === 0 ? 0 : 3, background: color }} />
      </span>
      <span className="hbar-value">{value}</span>
    </div>
  );
}

interface Series {
  label: string;
  color: string;
  values: number[];
}

/** Bars per week with a legend and the weeks underneath: side by side, or [stacked] into one bar a week. */
function WeeklyBars({ weeks, series, stacked = false, testId }: { weeks: Date[]; series: Series[]; stacked?: boolean; testId: string }) {
  const height = 110;
  const at = (values: number[], i: number) => values[i] ?? 0;
  let most = 0;
  weeks.forEach((_, i) => {
    const values = series.map((s) => at(s.values, i));
    const top = stacked ? values.reduce((a, b) => a + b, 0) : Math.max(0, ...values);
    most = Math.max(most, top);
  });
  const size = (v: number) => (most === 0 || v === 0 ? 0 : Math.max(3, (height * v) / most));
  return (
    <figure className="weekly" data-testid={testId}>
      <figcaption className="legend">
        {series.map((s) => (
          <span key={s.label} className="legend-entry">
            <span className="swatch" style={{ background: s.color }} />
            {s.label}
          </span>
        ))}
      </figcaption>
      <div className="weekly-plot" style={{ height }}>
        {weeks.map((w, i) => {
          const tip = `Week of ${formatWeek(w)}: ${series.map((s) => `${at(s.values, i)} ${s.label}`).join(', ')}`;
          return (
            <div key={i} className={`week${stacked ? ' stacked' : ''}`} title={tip} aria-label={tip} role="img">
              {stacked
                ? [...series].reverse().map((s) =>
                    at(s.values, i) > 0 ? (
                      <span key={s.label} className="block" style={{ height: size(at(s.values, i)), background: s.color }} />
                    ) : null,
                  )
                : series.map((s) => (
                    <span key={s.label} className="bar">
                      <span className="block" style={{ height: size(at(s.values, i)), background: s.color }} />
                    </span>
                  ))}
            </div>
          );
        })}
      </div>
      <div className="weekly-axis">
        {weeks.map((w, i) => (
          <span key={i} className="muted tiny">
            {formatWeek(w)}
          </span>
        ))}
      </div>
    </figure>
  );
}

/** One horizontal bar per open column, in the column's colour. */
function WhereItemsAre({ open }: { open: Insights['open'] }) {
  const most = Math.max(0, ...open.map((c) => c.items));
  return (
    <div className="card padded">
      {open.map((c) => (
        <HBar
          key={c.column}
          testId={`where.${c.column}`}
          label={<span className="small">{stateLabel(c.column)}</span>}
          value={c.items}
          most={most}
          color={toneColor(stateTone(c.column))}
        />
      ))}
    </div>
  );
}

function Waits({ i }: { i: Insights }) {
  const w = i.waiting;
  const chips: [string, string, number, LucideIcon][] = [
    ['reporter', 'Reporter answers', w.reporter, MessagesSquare],
    ['approval', 'Approvals', w.approval, ListChecks],
    ['held', 'Held stations', w.held, ShieldAlert],
    ['blocked', 'Blocked builds', w.blocked, Hourglass],
    ['tester', 'Tests', w.tester, ClipboardCheck],
    ['merge', 'Merges', w.merge, GitMerge],
  ];
  return (
    <div className="wrap">
      {chips.map(([key, label, count, Icon]) => (
        <span key={key} className="chip static" data-testid={`waits.${key}`}>
          <Icon size={18} style={{ color: count > 0 ? 'var(--primary)' : 'var(--on-surface-variant)' }} aria-hidden />
          {label} · {count}
        </span>
      ))}
    </div>
  );
}

/** The median and the 90th percentile of the time spent in each column. */
function ColumnTimes({ columns }: { columns: { column: string; spread: Spread }[] }) {
  if (columns.every((c) => c.spread.count === 0)) return <p className="muted small">No item has left a column yet.</p>;
  return (
    <div className="card list">
      {columns.map((c) => (
        <div key={c.column} className="list-row" data-testid={`time.${c.column}`}>
          <span className="time-state">
            <StateTag state={c.column} />
          </span>
          <span className="spacer">{c.spread.count === 0 ? 'No stay ended yet' : `${formatHours(c.spread.median)} median`}</span>
          {c.spread.count > 0 && (
            <span className="muted small">
              90% within {formatHours(c.spread.p90)} · {c.spread.count} stay{c.spread.count === 1 ? '' : 's'}
            </span>
          )}
        </div>
      ))}
    </div>
  );
}

/** Each station's runs, pass rate, send-backs, median duration and lessons; a row opens the station. */
function Stations({ stations, onOpen }: { stations: StationStats[]; onOpen: (station: string) => void }) {
  const ran = stations.filter((s) => s.runs > 0);
  if (ran.length === 0) return <p className="muted small">No station ran in this period.</p>;
  return (
    <div className="card list">
      {ran.map((s) => (
        <button key={s.station} className="list-row clickable" onClick={() => onOpen(s.station)} data-testid={`stats.${s.station}`}>
          <strong className="station-name">{stationLabel(s.station)}</strong>
          <span className="row-card-text">
            <PassBar s={s} />
            <span className="muted small">
              {[
                `${s.runs} run${s.runs === 1 ? '' : 's'}`,
                `${passRate(s)}% passed`,
                `sent back ${s.sentBack}× (${Math.round((s.sentBack * 100) / s.runs)}%)`,
                `median ${s.medianSeconds == null ? '—' : formatDuration(Math.round(s.medianSeconds))}`,
                `${s.activeLessons} lesson${s.activeLessons === 1 ? '' : 's'}`,
              ].join(' · ')}
            </span>
          </span>
          <ChevronRight size={18} aria-hidden />
        </button>
      ))}
    </div>
  );
}

const outcomeColumns = ['fixed', 'ignored', 'wrong', 'dropped', 'open', 'unknown'] as const;

/** Review runs, how often the first review passed, and what became of the findings. */
function Reviews({ reviews: r }: { reviews: ReviewInsights }) {
  const first = r.firstRound;
  const passed = first.items === 0 ? '—' : `${first.passed} / ${first.items} · ${percentLabel(first.passed / first.items)}`;
  return (
    <div className="card padded" data-testid="reviews">
      <div className="wrap stats">
        <Stat testId="reviews.runs" label="review runs" value={`${r.runs}`} />
        <Stat testId="reviews.firstRound" label="passed at the first review" value={passed} />
        <Stat testId="reviews.wrongRate" label="findings marked wrong" value={percentLabel(r.wrongRate)} />
        <Stat testId="reviews.fixedShare" label="fixed, of fixed and ignored" value={percentLabel(r.fixedShare)} />
      </div>
      <div className="wrap" data-testid="reviews.outcomes">
        {outcomeColumns.map((o) => (
          <span key={o} className="chip static" data-testid={`reviews.outcome.${o}`}>
            {o} · {r.outcomes[o]}
          </span>
        ))}
      </div>
      <table className="numbers">
        <thead>
          <tr>
            <th>Severity</th>
            <th>Findings</th>
            <th>Per review</th>
            {outcomeColumns.map((o) => (
              <th key={o}>{o.charAt(0).toUpperCase() + o.slice(1)}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {r.bySeverity.map((s) => (
            <tr key={s.severity} data-testid={`reviews.severity.${s.severity}`}>
              <td>{s.severity}</td>
              <td>{s.findings}</td>
              <td>{s.perReview == null ? '—' : s.perReview.toFixed(2)}</td>
              {outcomeColumns.map((o) => (
                <td key={o}>{s[o]}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      <p className="muted small">Open and unknown findings are in no rate.</p>
    </div>
  );
}

/** A station's runs by verdict, as one stacked bar. */
function PassBar({ s }: { s: StationStats }) {
  const parts: [number, string, string][] = [
    [s.pass, 'pass', 'passed'],
    [s.needsHuman, 'needs_human', 'needed a person'],
    [s.fail, 'fail', 'failed'],
    [s.error, 'error', 'broke'],
  ];
  const tip = parts.filter(([n]) => n > 0).map(([n, , label]) => `${n} ${label}`).join(', ');
  return (
    <span className="pass-bar" title={tip} role="img" aria-label={tip}>
      {parts.map(([count, verdict]) =>
        count > 0 ? <span key={verdict} style={{ flexGrow: count, background: toneColor(verdictTone(verdict)) } as CSSProperties} /> : null,
      )}
    </span>
  );
}
