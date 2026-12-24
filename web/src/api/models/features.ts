import { type Json, bool, intOrNull, list, objOrNull, str, strings, strOrNull, time, timeOrNull } from './decode';
import { idOf } from './chat';
import { type SurveySettings } from './feature-map';
import { n0 } from './insights';
import { humanize } from './lifecycle';

// ---- Features, the doctor, upkeep ---------------------

/** What a verify run found of one sub-feature; `untested` when none reported one yet. */
export const subFeatureStatuses = ['proved', 'failed', 'unreachable', 'not_run'] as const;
export type SubFeatureStatus = (typeof subFeatureStatuses)[number] | 'untested';

const statusLabels: Record<SubFeatureStatus, string> = {
  proved: 'proved',
  failed: 'failed',
  unreachable: 'unreachable',
  not_run: 'not run',
  untested: 'not tested yet',
};

export const subFeatureStatusLabel = (s: string): string => statusLabels[s as SubFeatureStatus] ?? humanize(s);

const asStatus = (s: string | null): SubFeatureStatus =>
  (subFeatureStatuses as readonly string[]).includes(s ?? '') ? (s as SubFeatureStatus) : 'not_run';

/** docs/api.md `Problem`: what is wrong with a feature file, at its line (0: the file). */
export interface FeatureProblem {
  line: number;
  message: string;
}

const decodeFeatureProblem = (j: Json): FeatureProblem => ({
  line: intOrNull(j, 'line') ?? 0,
  message: str(j, 'message', 'FeatureProblem'),
});

/** `line 12: …`, or the message alone for the file as a whole. */
export const problemText = (p: FeatureProblem): string => (p.line > 0 ? `line ${p.line}: ${p.message}` : p.message);

/** An evidence file of a result: one of the artifact's files. */
export interface Evidence {
  name: string;
  mediaType: string;
  bytes: number;
}

const decodeEvidence = (j: Json): Evidence => ({
  name: str(j, 'name', 'Evidence'),
  mediaType: strOrNull(j, 'media_type') ?? 'application/octet-stream',
  bytes: n0(j, 'bytes'),
});

/** docs/api.md `FeatureResult`: one sub-feature's result of one verify run. */
export interface FeatureResult {
  subFeature: string;
  status: SubFeatureStatus;
  at: Date;
  item: string | null;
  artifactId: string | null;
  entryPoints: string[];
  evidence: Evidence[];
  requests: string[];
  secondView: string | null;
  reason: string | null;
}

export const decodeFeatureResult = (j: Json): FeatureResult => ({
  subFeature: str(j, 'sub_feature', 'FeatureResult'),
  status: asStatus(strOrNull(j, 'status')),
  at: time(j, 'at', 'FeatureResult'),
  item: strOrNull(j, 'item'),
  artifactId: strOrNull(j, 'artifact_id'),
  entryPoints: strings(j, 'entry_points'),
  evidence: list(j, 'evidence', decodeEvidence),
  requests: strings(j, 'requests'),
  secondView: strOrNull(j, 'second_view'),
  reason: strOrNull(j, 'reason'),
});

/** docs/api.md `SubFeature`: a unit verify reports on, with its last result. */
export interface SubFeature {
  id: string;
  text: string;
  last: FeatureResult | null;
  lastProved: { at: Date; item: string | null } | null;
  /** Newest first; only from a feature's own read. */
  history: FeatureResult[] | null;
}

const decodeSubFeature = (j: Json): SubFeature => {
  const last = objOrNull(j, 'last');
  const proved = objOrNull(j, 'last_proved');
  return {
    id: str(j, 'id', 'SubFeature'),
    text: strOrNull(j, 'text') ?? '',
    last: last ? decodeFeatureResult(last) : null,
    lastProved: proved ? { at: time(proved, 'at', 'SubFeature.last_proved'), item: strOrNull(proved, 'item') } : null,
    history: Array.isArray(j['history']) ? list(j, 'history', decodeFeatureResult) : null,
  };
};

/** A sub-feature's status as a dot shows it: its last result's, or not tested yet. */
export const subFeatureStatus = (s: SubFeature): SubFeatureStatus => s.last?.status ?? 'untested';

/** A gotcha or a drift a verify run proposed for a feature's file. */
export interface FeatureNote {
  kind: string;
  text: string;
  item: string | null;
  at: Date | null;
}

const decodeFeatureNote = (j: Json): FeatureNote => ({
  kind: strOrNull(j, 'kind') ?? 'drift',
  text: strOrNull(j, 'text') ?? '',
  item: strOrNull(j, 'item'),
  at: timeOrNull(j, 'at'),
});

/** docs/api.md `Feature`: one feature file of a repository, as the board read it. */
export interface Feature {
  repository: string;
  id: string;
  path: string;
  /** The file on GitHub at the commit read. */
  url: string | null;
  title: string;
  area: string | null;
  summary: string | null;
  /** The map entries it uses; `title` null when the map has no such entry. */
  screens: { slug: string; title: string | null }[];
  subFeatures: SubFeature[];
  entryPoints: string[];
  /** A file with any is not used. */
  problems: FeatureProblem[];
  warnings: string[];
  sha: string;
  readAt: Date | null;
  /** Only from a feature's own read. */
  text: string | null;
  notes: FeatureNote[] | null;
}

export const decodeFeature = (j: Json): Feature => ({
  repository: str(j, 'repository', 'Feature'),
  id: str(j, 'id', 'Feature'),
  path: strOrNull(j, 'path') ?? '',
  url: strOrNull(j, 'url'),
  title: strOrNull(j, 'title') ?? str(j, 'id', 'Feature'),
  area: strOrNull(j, 'area'),
  summary: strOrNull(j, 'summary'),
  screens: list(j, 'screens', (s) => ({ slug: str(s, 'slug', 'Feature.screens'), title: strOrNull(s, 'title') })),
  subFeatures: list(j, 'sub_features', decodeSubFeature),
  entryPoints: strings(j, 'entry_points'),
  problems: list(j, 'problems', decodeFeatureProblem),
  warnings: strings(j, 'warnings'),
  sha: strOrNull(j, 'sha') ?? '',
  readAt: timeOrNull(j, 'read_at'),
  text: strOrNull(j, 'text'),
  notes: Array.isArray(j['notes']) ? list(j, 'notes', decodeFeatureNote) : null,
});

/** docs/api.md `FeatureSource`: what the board last read of one repository's features. */
export interface FeatureSource {
  repository: string;
  githubFullName: string | null;
  branch: string | null;
  sha: string | null;
  readAt: Date | null;
  trigger: string | null;
  error: string | null;
  errorAt: Date | null;
  readmeProblems: FeatureProblem[];
  ignored: string[];
}

const decodeFeatureSource = (j: Json): FeatureSource => ({
  repository: str(j, 'repository', 'FeatureSource'),
  githubFullName: strOrNull(j, 'github_full_name'),
  branch: strOrNull(j, 'branch'),
  sha: strOrNull(j, 'sha'),
  readAt: timeOrNull(j, 'read_at'),
  trigger: strOrNull(j, 'trigger'),
  error: strOrNull(j, 'error'),
  errorAt: timeOrNull(j, 'error_at'),
  readmeProblems: list(j, 'readme_problems', decodeFeatureProblem),
  ignored: strings(j, 'ignored'),
});

/** docs/api.md `UpkeepRun`: one upkeep of a project's feature files. */
export interface UpkeepRun {
  id: string;
  project: string;
  status: string;
  trigger: string;
  startedBy: string | null;
  /** `clean`, `changed` or `blocked`, once it reported. */
  outcome: string | null;
  summary: string | null;
  report: string | null;
  /** The draft pull requests it opened, never merged. */
  pullRequests: { repository: string; url: string; branch: string | null }[];
  /** Regressions and uncovered surfaces, for staff to file. */
  findings: { feature: string | null; repository: string | null; text: string; source: string | null }[];
  cause: string | null;
  costUsdMicros: number;
  createdAt: Date;
  startedAt: Date | null;
  finishedAt: Date | null;
}

export const decodeUpkeepRun = (j: Json): UpkeepRun => ({
  id: idOf(j, 'id', 'UpkeepRun'),
  project: strOrNull(j, 'project') ?? '',
  status: str(j, 'status', 'UpkeepRun'),
  trigger: strOrNull(j, 'trigger') ?? 'manual',
  startedBy: strOrNull(j, 'started_by'),
  outcome: strOrNull(j, 'outcome'),
  summary: strOrNull(j, 'summary'),
  report: strOrNull(j, 'report'),
  pullRequests: list(j, 'pull_requests', (p) => ({
    repository: strOrNull(p, 'repository') ?? '',
    url: str(p, 'url', 'UpkeepRun.pull_requests'),
    branch: strOrNull(p, 'branch'),
  })),
  findings: list(j, 'findings', (f) => ({
    feature: strOrNull(f, 'feature'),
    repository: strOrNull(f, 'repository'),
    text: strOrNull(f, 'text') ?? '',
    source: strOrNull(f, 'source'),
  })),
  cause: strOrNull(j, 'cause'),
  costUsdMicros: n0(j, 'cost_usd_micros'),
  createdAt: time(j, 'created_at', 'UpkeepRun'),
  startedAt: timeOrNull(j, 'started_at'),
  finishedAt: timeOrNull(j, 'finished_at'),
});

/** docs/api.md `Upkeep`: its settings (the survey's type) and how it stands. */
export interface Upkeep {
  settings: SurveySettings;
  scheduleText: string;
  nextAt: Date | null;
  last: UpkeepRun | null;
  browser: boolean;
}

export const decodeUpkeep = (j: Json | null): Upkeep => {
  const u = j ?? {};
  const last = objOrNull(u, 'last');
  return {
    settings: (objOrNull(u, 'settings') ?? {}) as SurveySettings,
    scheduleText: strOrNull(u, 'schedule_text') ?? '',
    nextAt: timeOrNull(u, 'next_at'),
    last: last ? decodeUpkeepRun(last) : null,
    browser: bool(u, 'browser'),
  };
};

/** docs/api.md `Features`: a project's features as the board last read them. */
export interface Features {
  project: string;
  projectName: string;
  sources: FeatureSource[];
  features: Feature[];
  counts: {
    features: number;
    withProblems: number;
    proved: number;
    failed: number;
    unreachable: number;
    notRun: number;
    untested: number;
  };
  upkeep: Upkeep;
}

export const decodeFeatures = (j: Json): Features => {
  const c = objOrNull(j, 'counts') ?? {};
  const features = list(j, 'features', decodeFeature);
  return {
    project: str(j, 'project', 'Features'),
    projectName: strOrNull(j, 'project_name') ?? str(j, 'project', 'Features'),
    sources: list(j, 'sources', decodeFeatureSource),
    features,
    counts: {
      features: intOrNull(c, 'features') ?? features.length,
      withProblems: n0(c, 'with_problems'),
      proved: n0(c, 'proved'),
      failed: n0(c, 'failed'),
      unreachable: n0(c, 'unreachable'),
      notRun: n0(c, 'not_run'),
      untested: n0(c, 'untested'),
    },
    upkeep: decodeUpkeep(objOrNull(j, 'upkeep')),
  };
};

/** The features by area, in the board's order; one with no area last, under "Other". */
export function featuresByArea(features: Feature[]): { area: string; features: Feature[] }[] {
  const out: { area: string; features: Feature[] }[] = [];
  for (const f of features) {
    const area = f.area ?? 'Other';
    const group = out.find((g) => g.area === area);
    if (group) group.features.push(f);
    else out.push({ area, features: [f] });
  }
  return out;
}

/** docs/api.md `DeployWait`: what an item's verify waits for. */
export interface DeployWait {
  /** `waiting` (queued again for `nextAt`) or `held` (given up after 6 hours: staff's). */
  state: string;
  text: string;
  waiting: string[];
  since: Date | null;
  nextAt: Date | null;
  attempts: number;
}

const decodeDeployWait = (j: Json): DeployWait => ({
  state: strOrNull(j, 'state') ?? 'waiting',
  text: strOrNull(j, 'text') ?? '',
  waiting: strings(j, 'waiting'),
  since: timeOrNull(j, 'since'),
  nextAt: timeOrNull(j, 'next_at'),
  attempts: n0(j, 'attempts'),
});

/** One sub-feature's result of one verify run, with its feature. */
export interface RunResult extends FeatureResult {
  feature: string;
  repository: string;
}

/** What one verify run of an item reported of its features. */
export interface FeatureRun {
  artifactId: string;
  at: Date;
  results: RunResult[];
  notes: { feature: string; kind: string; text: string }[];
  leftOut: string[];
}

const decodeFeatureRun = (j: Json): FeatureRun => ({
  artifactId: str(j, 'artifact_id', 'FeatureRun'),
  at: time(j, 'at', 'FeatureRun'),
  results: list(j, 'results', (r) => ({
    ...decodeFeatureResult(r),
    feature: str(r, 'feature', 'RunResult'),
    repository: strOrNull(r, 'repository') ?? '',
  })),
  notes: list(j, 'notes', (n) => ({
    feature: strOrNull(n, 'feature') ?? '',
    kind: strOrNull(n, 'kind') ?? 'drift',
    text: strOrNull(n, 'text') ?? '',
  })),
  leftOut: strings(j, 'left_out'),
});

/** docs/api.md `ItemFeatures`: what an item's spec named, what its verify runs proved, what it waits for. */
export interface ItemFeatures {
  named: {
    id: string;
    repository: string | null;
    change: string;
    subFeatures: string[];
    title: string | null;
  }[];
  /** Newest first. */
  runs: FeatureRun[];
  deploy: DeployWait | null;
}

export const decodeItemFeatures = (j: Json): ItemFeatures => {
  const deploy = objOrNull(j, 'deploy');
  return {
    named: list(j, 'named', (n) => ({
      id: str(n, 'id', 'ItemFeatures.named'),
      repository: strOrNull(n, 'repository'),
      change: strOrNull(n, 'change') ?? 'uses',
      subFeatures: strings(n, 'sub_features'),
      title: strOrNull(n, 'title'),
    })),
    runs: list(j, 'runs', decodeFeatureRun),
    deploy: deploy ? decodeDeployWait(deploy) : null,
  };
};

/** Whether an item's features have anything to show. */
export const hasItemFeatures = (f: ItemFeatures): boolean => f.named.length > 0 || f.runs.length > 0 || f.deploy != null;

/** What a spec's change does to a feature, in words. */
export const featureChangeLabel = (change: string): string =>
  ({ add: 'adds it', change: 'changes it', remove: 'removes it', uses: 'uses it' })[change] ?? change;
