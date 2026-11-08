import { type Json, bool, intOrNull, obj, str, strOrNull, time, timeOrNull } from './decode';

// ---- Root context -----------------------------------------------------

/** One version of a root context. */
export interface ContextDoc {
  /** null before the first save. */
  version: number | null;
  /** null when there is none, or it was cleared. */
  body: string | null;
  createdAt: Date | null;
  createdBy: string | null;
}

export interface ContextView {
  org: ContextDoc;
  projects: { slug: string; name: string; context: ContextDoc }[];
  openProposals: number;
}

export interface ContextProposal {
  id: string;
  status: 'proposed' | 'accepted' | 'rejected' | 'stale';
  baseVersion: number;
  body: string;
  reasons: { change: string; reason: string }[];
  costUsdMicros: number;
  createdAt: Date;
  decidedBy: string | null;
  edited: boolean;
  acceptedVersion: number | null;
}

const decodeContextDoc = (j: Json): ContextDoc => ({
  version: intOrNull(j, 'version'),
  body: strOrNull(j, 'body'),
  createdAt: timeOrNull(j, 'created_at'),
  createdBy: strOrNull(j, 'created_by'),
});

export const decodeContextView = (j: Json): ContextView => ({
  org: decodeContextDoc(obj(j, 'org', 'ContextView')),
  projects: (Array.isArray(j['projects']) ? (j['projects'] as Json[]) : []).map((p) => ({
    slug: str(p, 'slug', 'ProjectContext'),
    name: str(p, 'name', 'ProjectContext'),
    context: decodeContextDoc(obj(p, 'context', 'ProjectContext')),
  })),
  openProposals: intOrNull(j, 'open_proposals') ?? 0,
});

export const decodeContextProposal = (j: Json): ContextProposal => {
  const status = str(j, 'status', 'ContextProposal');
  return {
    id: str(j, 'id', 'ContextProposal'),
    status: status === 'accepted' || status === 'rejected' || status === 'stale' ? status : 'proposed',
    baseVersion: intOrNull(j, 'base_version') ?? 0,
    body: str(j, 'body', 'ContextProposal'),
    reasons: (Array.isArray(j['reasons']) ? (j['reasons'] as Json[]) : []).map((r) => ({
      change: strOrNull(r, 'change') ?? '',
      reason: strOrNull(r, 'reason') ?? '',
    })),
    costUsdMicros: intOrNull(j, 'cost_usd_micros') ?? 0,
    createdAt: time(j, 'created_at', 'ContextProposal'),
    decidedBy: strOrNull(j, 'decided_by'),
    edited: bool(j, 'edited'),
    acceptedVersion: intOrNull(j, 'accepted_version'),
  };
};
