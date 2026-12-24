// Features, staff only: what the product's repositories say it does, each feature
// with its sub-features and what verify last proved of each; the doctor's wait for a deploy; the
// upkeep that keeps the feature files honest.
//
// - [FeaturesTab]: the Feature map page's Features tab. The repositories read, Refresh, the
//   upkeep, and the features by area: a dot per sub-feature (proved, failed, unreachable, not
//   run, not tested yet), when it was last proved and by which item, its problems, its file and
//   the map's screens it uses. A feature opens in place with its text, each sub-feature's
//   results with their evidence, and the notes verify runs proposed. The pictures of its last
//   results are a slideshow: what the feature looks like now.
// - [ItemFeatures]: the item page's and a verify artifact's Features section: what the spec
//   named, what each verify run proved, and "waiting for deploy" while the doctor holds it.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  ChevronDown,
  ChevronRight,
  CircleAlert,
  ExternalLink,
  FileText,
  GitPullRequest,
  Hourglass,
  Images,
  ListChecks,
  Play,
  RefreshCw,
  TriangleAlert,
  Wrench,
} from 'lucide-react';
import { useState } from 'react';
import { Link } from 'react-router-dom';
import { ApiError } from '../../api/client';
import {
  featureChangeLabel,
  featuresByArea,
  hasItemFeatures,
  isPicture,
  isVideo,
  problemText,
  subFeatureStatus,
  subFeatureStatusLabel,
  type Evidence,
  type Feature,
  type FeatureResult,
  type Features,
  type FileRef,
  type ItemFeatures as ItemFeaturesModel,
  type SubFeature,
  type SubFeatureStatus,
  type Upkeep,
  type UpkeepRun,
} from '../../api/models';
import { formatShortAge, formatTime, formatUntil, formatUsd } from '../../shared/lib/format';
import { EvidenceVideo } from '../items/artifact';
import { EmptyState, Panel, QueryView, Stat, Tag } from '../../shared/ui/common';
import { ScheduleForm } from './feature-map';
import { errorMessage, useBusy, useSession, useToast } from '../../shared/providers';
import { RunStatus } from '../routines/routines';
import { PictureGrid, Slideshow, useArtifactSlide, useSlideshow, type Slide } from './slideshow';

export const featuresKey = (orgKey: string, project: string) => ['features', orgKey, project];
const featureKey = (orgKey: string, project: string, repository: string, id: string) => [
  'feature',
  orgKey,
  project,
  repository,
  id,
];
export const itemFeaturesKey = (itemKey: string) => ['item-features', itemKey];

const shortSha = (sha: string | null) => (sha ? sha.slice(0, 7) : '—');

// ---- Status dots --------------------------------------------------------------------------

/** One sub-feature's status as a dot: proved green, failed red, unreachable amber, not run grey, not tested hollow. */
export function StatusDot({ status, label, testId }: { status: SubFeatureStatus; label?: string; testId?: string }) {
  const said = label ? `${label}: ${subFeatureStatusLabel(status)}` : subFeatureStatusLabel(status);
  return <span className={`feature-dot feature-dot-${status}`} role="img" aria-label={said} title={said} data-testid={testId} />;
}

/** The legend of the dots. */
function DotLegend() {
  const shown: SubFeatureStatus[] = ['proved', 'failed', 'unreachable', 'not_run', 'untested'];
  return (
    <div className="wrap small muted feature-legend" data-testid="features.legend">
      {shown.map((s) => (
        <span key={s} className="wrap tight">
          <StatusDot status={s} /> {subFeatureStatusLabel(s)}
        </span>
      ))}
    </div>
  );
}

// ---- The Features tab ---------------------------------------------------------------------

export function FeaturesTab({ orgKey, project, active }: { orgKey: string; project: string; active: boolean }) {
  const session = useSession();
  const features = useQuery({
    queryKey: featuresKey(orgKey, project),
    queryFn: () => session.request((api) => api.getFeatures(orgKey, project)),
    // Read when the tab is first shown: it may read GitHub first.
    enabled: active,
    refetchInterval: (q) => {
      const last = q.state.data?.upkeep.last;
      return last && (last.status === 'queued' || last.status === 'running') ? 15_000 : false;
    },
  });
  return <QueryView query={features}>{(f) => <FeaturesPage orgKey={orgKey} features={f} />}</QueryView>;
}

function FeaturesPage({ orgKey, features: f }: { orgKey: string; features: Features }) {
  const session = useSession();
  const queries = useQueryClient();
  const toast = useToast();
  const { busy, run } = useBusy();
  const refresh = () =>
    run(async () => {
      const read = await session.request((api) => api.refreshFeatures(orgKey, f.project));
      queries.setQueryData(featuresKey(orgKey, f.project), read);
      toast('Read again from each repository’s default branch.');
    });
  return (
    <div className="stack" data-testid="features">
      <div className="routine-head">
        <p className="small muted">
          What the product’s repositories say it does: one file per feature in <code>.thrum/features/</code> on each
          default branch, reviewed with the code. Verify drives each feature an item touches and reports on every
          sub-feature.
        </p>
        <button className="btn tonal compact" disabled={busy} onClick={() => void refresh()} data-testid="features.refresh">
          <RefreshCw size={16} aria-hidden /> Refresh
        </button>
      </div>
      <div className="stats" data-testid="features.counts">
        <Stat label="Features" value={f.counts.features} testId="features.count.features" />
        <Stat label="Proved" value={f.counts.proved} testId="features.count.proved" />
        <Stat label="Failed" value={f.counts.failed} testId="features.count.failed" />
        <Stat label="Unreachable" value={f.counts.unreachable} testId="features.count.unreachable" />
        <Stat label="Not tested yet" value={f.counts.untested} testId="features.count.untested" />
        <Stat label="With problems" value={f.counts.withProblems} testId="features.count.problems" />
      </div>
      <Sources features={f} />
      <UpkeepPanel orgKey={orgKey} project={f.project} upkeep={f.upkeep} />
      {f.features.length === 0 ? (
        <EmptyState
          testId="features.empty"
          icon={ListChecks}
          title="No feature yet"
          text="A repository defines its features in .thrum/features/<slug>.md on its default branch; the board reads them on a push, on Refresh, and when they are an hour old."
        />
      ) : (
        <>
          <DotLegend />
          {featuresByArea(f.features).map((g) => (
            <Panel key={g.area} title={g.area} count={g.features.length} flush testId={`features.area.${g.area}`}>
              {g.features.map((feature) => (
                <FeatureRow key={`${feature.repository}/${feature.id}`} orgKey={orgKey} project={f.project} feature={feature} />
              ))}
            </Panel>
          ))}
        </>
      )}
    </div>
  );
}

/** Each repository: the commit read, when, and why the last read failed. */
function Sources({ features: f }: { features: Features }) {
  return (
    <Panel title="Repositories" icon={FileText} count={f.sources.length} flush testId="features.sources">
      {f.sources.length === 0 && <p className="small muted padded">The project has no repository.</p>}
      {f.sources.map((s) => (
        <div key={s.repository} className="set-row feature-source" data-testid={`features.source.${s.repository}`}>
          <span className="row-card-text">
            <span className="strong">{s.repository}</span>
            <span className="small muted">
              {s.githubFullName == null
                ? 'No GitHub name: the board cannot read it.'
                : s.sha
                  ? `${s.branch ?? 'default branch'} at ${shortSha(s.sha)}${s.readAt ? ` · read ${formatShortAge(s.readAt)}` : ''}${s.trigger ? ` (${s.trigger})` : ''}`
                  : 'Not read yet.'}
            </span>
            {s.error && (
              <span className="small error-text" data-testid={`features.source.${s.repository}.error`}>
                {s.error}
              </span>
            )}
            {s.readmeProblems.map((p, i) => (
              <span key={i} className="small error-text">
                README.md {problemText(p)}
              </span>
            ))}
            {s.ignored.length > 0 && <span className="small muted">Not read: {s.ignored.join('; ')}</span>}
          </span>
        </div>
      ))}
    </Panel>
  );
}

/**
 * What a feature looks like now: the pictures of each sub-feature's last result, in
 * the file's order of sub-features, each said with the sub-features it shows and the item
 * whose verify saved it. A picture that shows several sub-features comes once.
 */
function useFeatureSlides(f: Feature): Slide[] {
  const slide = useArtifactSlide();
  const shown = new Map<string, { subFeatures: string[]; make: (note: string) => Slide; said: string }>();
  for (const s of f.subFeatures) {
    const r = s.last;
    if (!r?.artifactId) continue;
    const artifactId = r.artifactId;
    for (const e of r.evidence.filter((e) => isPicture(e.mediaType))) {
      const key = `${artifactId}/${e.name}`;
      const known = shown.get(key);
      if (known) known.subFeatures.push(s.id);
      else
        shown.set(key, {
          subFeatures: [s.id],
          make: (note) => slide(artifactId, e, { note }),
          said: `${r.item ? `${r.item}, ` : ''}${formatShortAge(r.at)}`,
        });
    }
  }
  return [...shown.values()].map((p) => p.make(`${p.subFeatures.join(', ')} · ${p.said}`));
}

/** A feature: its dots, last proof, problems and file; open, its detail. */
function FeatureRow({ orgKey, project, feature: f }: { orgKey: string; project: string; feature: Feature }) {
  const [open, setOpen] = useState(false);
  const slides = useFeatureSlides(f);
  const show = useSlideshow();
  const id = `feature.${f.repository}.${f.id}`;
  const proved = f.subFeatures
    .map((s) => s.lastProved)
    .filter((p): p is NonNullable<SubFeature['lastProved']> => p != null)
    .sort((a, b) => b.at.getTime() - a.at.getTime())[0];
  return (
    <div className={`feature-row${open ? ' open' : ''}`} data-testid={id}>
      <button
        type="button"
        className="feature-head"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
        data-testid={`${id}.toggle`}
      >
        {open ? <ChevronDown size={16} aria-hidden /> : <ChevronRight size={16} aria-hidden />}
        <span className="row-card-text">
          <span className="strong">{f.title}</span>
          <span className="small muted mono">
            {f.repository} · {f.id}
          </span>
        </span>
        <span className="feature-dots" data-testid={`${id}.dots`}>
          {f.subFeatures.map((s) => (
            <StatusDot key={s.id} status={subFeatureStatus(s)} label={s.id} testId={`${id}.dot.${s.id}`} />
          ))}
        </span>
        {f.problems.length > 0 && (
          <Tag tone="error" icon={TriangleAlert} testId={`${id}.problems-count`}>
            {f.problems.length} {f.problems.length === 1 ? 'problem' : 'problems'}
          </Tag>
        )}
        <span className="small muted feature-proved" data-testid={`${id}.proved`}>
          {proved ? `Proved ${formatShortAge(proved.at)}${proved.item ? ` by ${proved.item}` : ''}` : 'Never proved'}
        </span>
      </button>
      <div className="feature-facts">
        {f.problems.length > 0 && (
          <ul className="plain small error-text" data-testid={`${id}.problems`}>
            {f.problems.map((p, i) => (
              <li key={i}>
                {f.path} {problemText(p)}
              </li>
            ))}
          </ul>
        )}
        {f.warnings.length > 0 && (
          <ul className="plain small feature-warnings" data-testid={`${id}.warnings`}>
            {f.warnings.map((w) => (
              <li key={w}>
                <CircleAlert size={13} aria-hidden /> {w}
              </li>
            ))}
          </ul>
        )}
        <div className="wrap small">
          {slides.length > 0 && (
            <button type="button" className="btn text compact" onClick={() => show(slides)} data-testid={`${id}.pictures`}>
              <Images size={14} aria-hidden /> {slides.length} {slides.length === 1 ? 'picture' : 'pictures'}
            </button>
          )}
          {f.url && (
            <a href={f.url} target="_blank" rel="noopener noreferrer" data-testid={`${id}.file`}>
              <ExternalLink size={13} aria-hidden /> {f.path}
            </a>
          )}
          {f.screens.length > 0 && (
            <span className="wrap tight" data-testid={`${id}.screens`}>
              Screens:
              {f.screens.map((s) =>
                s.title ? (
                  <Link key={s.slug} to={`/feature-map/${encodeURIComponent(project)}?entry=${encodeURIComponent(s.slug)}`}>
                    {s.title}
                  </Link>
                ) : (
                  <span key={s.slug} className="muted" title="The feature map has no such screen">
                    {s.slug} (not on the map)
                  </span>
                ),
              )}
            </span>
          )}
        </div>
        {f.summary && <p className="small">{f.summary}</p>}
      </div>
      {open && <FeatureDetail orgKey={orgKey} project={project} feature={f} slides={slides} testId={`${id}.detail`} />}
    </div>
  );
}

/** A feature in full: each sub-feature's results with their evidence, its entry points, the notes, the file. */
function FeatureDetail({
  orgKey,
  project,
  feature: f,
  slides,
  testId,
}: {
  orgKey: string;
  project: string;
  feature: Feature;
  slides: Slide[];
  testId: string;
}) {
  const session = useSession();
  const [text, setText] = useState(false);
  const detail = useQuery({
    queryKey: featureKey(orgKey, project, f.repository, f.id),
    queryFn: () => session.request((api) => api.getFeature(orgKey, project, f.id, f.repository)),
  });
  return (
    <div className="feature-detail" data-testid={testId}>
      {slides.length > 0 && (
        <div className="stack tight">
          <h4 className="map-subhead">What it looks like</h4>
          <Slideshow slides={slides} testId={`${testId}.slides`} />
        </div>
      )}
      <QueryView query={detail}>
        {(d) => (
          <div className="stack">
            {d.entryPoints.length > 0 && (
              <div>
                <h4 className="map-subhead">How to get to it</h4>
                <ul className="plain small">
                  {d.entryPoints.map((e) => (
                    <li key={e}>{e}</li>
                  ))}
                </ul>
              </div>
            )}
            <div className="stack tight">
              <h4 className="map-subhead">Sub-features</h4>
              {d.subFeatures.length === 0 && <p className="small muted">None: the file has problems.</p>}
              {d.subFeatures.map((s) => (
                <div key={s.id} className="feature-sub" data-testid={`${testId}.sub.${s.id}`}>
                  <div className="wrap tight">
                    <StatusDot status={subFeatureStatus(s)} label={s.id} />
                    <span className="mono strong">{s.id}</span>
                    <span className="small">{s.text}</span>
                  </div>
                  {(s.history ?? []).length === 0 ? (
                    <p className="small muted">No verify reported on it yet.</p>
                  ) : (
                    <ul className="plain feature-history">
                      {(s.history ?? []).map((r, i) => (
                        <li key={i}>
                          <ResultLine result={r} testId={`${testId}.sub.${s.id}.result.${i}`} />
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              ))}
            </div>
            {(d.notes ?? []).length > 0 && (
              <div data-testid={`${testId}.notes`}>
                <h4 className="map-subhead">Proposed by verify runs</h4>
                <ul className="plain small">
                  {(d.notes ?? []).map((n, i) => (
                    <li key={i}>
                      <Tag tone={n.kind === 'drift' ? 'tertiary' : 'secondary'}>{n.kind}</Tag> {n.text}
                      {n.item && (
                        <>
                          {' '}
                          <Link to={`/items/${encodeURIComponent(n.item)}`}>{n.item}</Link>
                        </>
                      )}
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {d.text && (
              <div>
                <button
                  type="button"
                  className="btn text compact"
                  aria-expanded={text}
                  onClick={() => setText((o) => !o)}
                  data-testid={`${testId}.text-toggle`}
                >
                  {text ? <ChevronDown size={16} aria-hidden /> : <ChevronRight size={16} aria-hidden />} The file at{' '}
                  {shortSha(d.sha)}
                </button>
                {text && (
                  <pre className="feature-text" data-testid={`${testId}.text`}>
                    {d.text}
                  </pre>
                )}
              </div>
            )}
          </div>
        )}
      </QueryView>
    </div>
  );
}

const fileOf = (e: Evidence): FileRef => ({ name: e.name, mediaType: e.mediaType, bytes: e.bytes, sha256: '' });

/** One result: its status, when and by which item, the entry points, why, the second view and the evidence. */
function ResultLine({ result: r, testId }: { result: FeatureResult; testId: string }) {
  return (
    <div className="feature-result" data-testid={testId}>
      <div className="wrap tight small">
        <StatusDot status={r.status} />
        <span className="strong">{subFeatureStatusLabel(r.status)}</span>
        <span className="muted" title={formatTime(r.at)}>
          {formatShortAge(r.at)}
        </span>
        {r.item && (
          <Link to={`/items/${encodeURIComponent(r.item)}`} data-testid={`${testId}.item`}>
            {r.item}
          </Link>
        )}
        {r.artifactId && (
          <Link to={`/artifacts/${encodeURIComponent(r.artifactId)}`} className="muted">
            the run
          </Link>
        )}
      </div>
      {r.entryPoints.length > 0 && <p className="small muted">Through: {r.entryPoints.join('; ')}</p>}
      {r.reason && <p className="small">{r.reason}</p>}
      {r.secondView && <p className="small">Second view: {r.secondView}</p>}
      {r.requests.length > 0 && <p className="small muted mono">Requests: {r.requests.join(', ')}</p>}
      {r.artifactId && r.evidence.length > 0 && <EvidenceFiles artifactId={r.artifactId} evidence={r.evidence} />}
    </div>
  );
}

/** A result's evidence: pictures and recordings inline, other files by name. */
function EvidenceFiles({ artifactId, evidence }: { artifactId: string; evidence: Evidence[] }) {
  const slide = useArtifactSlide();
  return (
    <div className="stack tight">
      <PictureGrid slides={evidence.filter((e) => isPicture(e.mediaType)).map((e) => slide(artifactId, e))} />
      {evidence
        .filter((e) => isVideo(e.mediaType))
        .map((e) => (
          <EvidenceVideo key={e.name} artifactId={artifactId} file={fileOf(e)} />
        ))}
      {evidence
        .filter((e) => !isPicture(e.mediaType) && !isVideo(e.mediaType))
        .map((e) => (
          <span key={e.name} className="small mono muted">
            {e.name}
          </span>
        ))}
    </div>
  );
}

// ---- Upkeep --------------------------------------------------------------------

const outcomeTone = (o: string) => (o === 'clean' ? 'verdict-pass' : o === 'changed' ? 'primary' : 'error');

function UpkeepPanel({ orgKey, project, upkeep }: { orgKey: string; project: string; upkeep: Upkeep }) {
  const session = useSession();
  const queries = useQueryClient();
  const toast = useToast();
  const { busy, run } = useBusy();
  const [refusal, setRefusal] = useState<string | null>(null);
  const [settings, setSettings] = useState(false);
  const now = () =>
    run(async () => {
      setRefusal(null);
      try {
        const started = await session.request((api) => api.startUpkeep(orgKey, project));
        queries.setQueryData<Features>(featuresKey(orgKey, project), (f) =>
          f ? { ...f, upkeep: { ...f.upkeep, last: started } } : f,
        );
        toast('Queued for a runner that runs upkeeps.');
      } catch (e) {
        if (e instanceof ApiError && (e.status === 409 || e.status === 422)) {
          setRefusal(errorMessage(e));
          return;
        }
        throw e;
      }
    });
  const last = upkeep.last;
  return (
    <Panel
      title="Upkeep"
      icon={Wrench}
      testId="upkeep.panel"
      trailing={
        <button className="btn tonal compact" disabled={busy} onClick={() => void now()} data-testid="upkeep.now">
          <Play size={16} aria-hidden /> Upkeep now
        </button>
      }
    >
      <div className="stack">
        <p className="small muted">
          An upkeep reads each repository’s source and drives each feature once, then proposes corrected or new feature
          files as a draft pull request for you to review. It never changes product code; a regression it finds is listed
          here for you to file.
        </p>
        {refusal && (
          <p className="error-text" role="alert" data-testid="upkeep.refused">
            {refusal}
          </p>
        )}
        {last ? <UpkeepLine run={last} /> : <p className="small muted" data-testid="upkeep.last">No upkeep yet.</p>}
        <button
          type="button"
          className="btn text compact"
          aria-expanded={settings}
          onClick={() => setSettings((o) => !o)}
          data-testid="upkeep.settings-toggle"
        >
          {settings ? <ChevronDown size={16} aria-hidden /> : <ChevronRight size={16} aria-hidden />} Schedule and budget
          {upkeep.scheduleText ? ` (${upkeep.scheduleText})` : ' (by hand only)'}
        </button>
        {settings && (
          <ScheduleForm
            key={JSON.stringify(upkeep.settings)}
            settings={upkeep.settings}
            when={{ scheduleText: upkeep.scheduleText, nextAt: upkeep.nextAt }}
            budgetLabel="Most an upkeep may cost"
            budgetHelper="An upkeep stops when it reaches it."
            testId="upkeep"
            onSave={async (sent) => {
              const saved = await session.request((api) => api.putUpkeepSettings(orgKey, project, sent));
              queries.setQueryData<Features>(featuresKey(orgKey, project), (f) => (f ? { ...f, upkeep: saved } : f));
            }}
          />
        )}
      </div>
    </Panel>
  );
}

function UpkeepLine({ run: r }: { run: UpkeepRun }) {
  const said =
    r.summary ??
    (r.status === 'queued' ? 'Waiting for a runner that runs upkeeps.' : r.status === 'running' ? 'A runner is at it now.' : null);
  return (
    <div className="survey-line" data-testid="upkeep.last">
      <div className="survey-line-head">
        <RunStatus status={r.status} />
        {r.outcome && (
          <Tag tone={outcomeTone(r.outcome)} testId="upkeep.outcome">
            {r.outcome}
          </Tag>
        )}
        <span className="survey-said">
          {said && <span>{said}</span>}
          <span className="small muted">
            {r.trigger === 'manual' ? `By hand${r.startedBy ? ` (${r.startedBy})` : ''}` : 'On schedule'} ·{' '}
            <span title={formatTime(r.createdAt)}>{formatShortAge(r.createdAt)}</span>
            {r.costUsdMicros > 0 && ` · ${formatUsd(r.costUsdMicros)}`}
          </span>
        </span>
      </div>
      {r.cause && <p className="error-text small">{r.cause}</p>}
      {r.pullRequests.map((p) => (
        <a key={p.url} href={p.url} target="_blank" rel="noopener noreferrer" className="small" data-testid="upkeep.pull">
          <GitPullRequest size={13} aria-hidden /> Draft pull request{p.repository ? ` in ${p.repository}` : ''}
          {p.branch ? ` (${p.branch})` : ''}
        </a>
      ))}
      {r.findings.length > 0 && (
        <ul className="plain small" data-testid="upkeep.findings">
          {r.findings.map((f, i) => (
            <li key={i}>
              <CircleAlert size={13} aria-hidden /> {f.feature && <span className="mono">{f.feature}: </span>}
              {f.text}
              {f.source && <span className="muted mono"> ({f.source})</span>}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

// ---- One item's features ------------------------------------------------------------------

/**
 * What the item's spec named of the project's features, what its verify runs proved, and what
 * its verify waits for. Staff only; nothing when there is nothing to say or the board cannot
 * tell. With [artifactId], only that verify run's results.
 */
export function ItemFeatures({ itemKey, artifactId }: { itemKey: string; artifactId?: string }) {
  const session = useSession();
  const features = useQuery({
    queryKey: itemFeaturesKey(itemKey),
    queryFn: () => session.request((api) => api.getItemFeatures(itemKey)),
    enabled: session.isStaff,
    retry: false,
  });
  const f = features.data;
  if (!session.isStaff || !f || !hasItemFeatures(f)) return null;
  const runs = artifactId ? f.runs.filter((r) => r.artifactId === artifactId) : f.runs;
  if (artifactId && runs.length === 0 && !f.deploy) return null;
  return (
    <Panel title="Features" icon={ListChecks} testId={artifactId ? 'artifact.features' : 'item.features'}>
      <ItemFeaturesBody features={f} runs={runs} showNamed={!artifactId} />
    </Panel>
  );
}

function ItemFeaturesBody({
  features: f,
  runs,
  showNamed,
}: {
  features: ItemFeaturesModel;
  runs: ItemFeaturesModel['runs'];
  showNamed: boolean;
}) {
  const [all, setAll] = useState(false);
  const shown = all ? runs : runs.slice(0, 1);
  return (
    <div className="stack">
      {f.deploy && <DeployWaitLine wait={f.deploy} />}
      {showNamed && f.named.length > 0 && (
        <div data-testid="item.features.named">
          <h4 className="map-subhead">What the spec names</h4>
          <ul className="plain small">
            {f.named.map((n) => (
              <li key={`${n.repository ?? ''}/${n.id}`} data-testid={`item.features.named.${n.id}`}>
                <span className="strong">{n.title ?? n.id}</span> <span className="muted mono">({n.id})</span>: the change{' '}
                {featureChangeLabel(n.change)}
                {n.subFeatures.length > 0 ? `, ${n.subFeatures.join(', ')}` : ''}
                {n.title == null && <span className="muted"> · no repository defines it</span>}
              </li>
            ))}
          </ul>
        </div>
      )}
      {shown.map((run) => {
        const byFeature = new Map<string, typeof run.results>();
        for (const r of run.results) {
          const key = `${r.repository}/${r.feature}`;
          byFeature.set(key, [...(byFeature.get(key) ?? []), r]);
        }
        return (
          <div key={run.artifactId} className="stack tight" data-testid={`item.features.run.${run.artifactId}`}>
            <h4 className="map-subhead">
              Verify, {formatShortAge(run.at)}{' '}
              {showNamed && (
                <Link to={`/artifacts/${encodeURIComponent(run.artifactId)}`} className="small">
                  the run
                </Link>
              )}
            </h4>
            {[...byFeature.entries()].map(([key, results]) => (
              <div key={key} className="feature-sub">
                <span className="mono strong small">{key}</span>
                <ul className="plain">
                  {results.map((r) => (
                    <li key={r.subFeature} data-testid={`item.features.result.${r.feature}.${r.subFeature}`}>
                      <div className="wrap tight small">
                        <span className="mono">{r.subFeature}</span>
                      </div>
                      <ResultLine result={r} testId={`item.features.result.${r.feature}.${r.subFeature}.line`} />
                    </li>
                  ))}
                </ul>
              </div>
            ))}
            {run.notes.length > 0 && (
              <ul className="plain small" data-testid={`item.features.run.${run.artifactId}.notes`}>
                {run.notes.map((n, i) => (
                  <li key={i}>
                    <Tag tone={n.kind === 'drift' ? 'tertiary' : 'secondary'}>{n.kind}</Tag> <span className="mono">{n.feature}</span>:{' '}
                    {n.text}
                  </li>
                ))}
              </ul>
            )}
            {run.leftOut.length > 0 && <p className="small muted">Left out of its report: {run.leftOut.join('; ')}</p>}
          </div>
        );
      })}
      {runs.length > 1 && (
        <button type="button" className="btn text compact" onClick={() => setAll((a) => !a)} data-testid="item.features.all">
          {all ? 'Only the last run' : `All ${runs.length} runs`}
        </button>
      )}
    </div>
  );
}

/** "waiting for deploy of api#12 (stage runs 372c9eb)", with when it looks again, or held for staff. */
export function DeployWaitLine({ wait }: { wait: NonNullable<ItemFeaturesModel['deploy']> }) {
  return (
    <p className="callout small" data-testid="item.features.deploy">
      <Hourglass size={16} aria-hidden />{' '}
      {wait.state === 'held' ? (
        <>
          <strong>Held for staff:</strong> {wait.text}
          {wait.since ? ` since ${formatTime(wait.since)}` : ''}. Run verify again once it is deployed.
        </>
      ) : (
        <>
          <span className="strong">{capitalize(wait.text)}</span>
          {wait.nextAt ? `; verify looks again ${formatUntil(wait.nextAt)}` : ''}
          {wait.attempts > 1 ? ` (checked ${wait.attempts} times)` : ''}.
        </>
      )}
    </p>
  );
}

const capitalize = (s: string) => (s ? s.charAt(0).toUpperCase() + s.slice(1) : s);
