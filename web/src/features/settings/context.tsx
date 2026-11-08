// Root context: what every station of the organization reads before it works, the
// org's and each project's, kept by staff as lean Markdown. The board drafts the org's next
// version from what happened (items closed, decisions answered, lessons accepted); staff
// accept it, edited or not, or reject it. Nothing reaches a station unreviewed.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Info, Check, Save, Sparkles, Trash, X } from 'lucide-react';
import { useState } from 'react';
import type { ContextDoc, ContextProposal } from '../../api/models';
import { formatTime, formatUsd } from '../../shared/lib/format';
import { QueryView, Readable, Panel, Tag,
  Fold,
} from '../../shared/ui/common';
import { useBusy, useSession, useToast } from '../../shared/providers';

const MAX = 8000;

export function ContextTab({ orgKey }: { orgKey: string }) {
  const session = useSession();
  const view = useQuery({
    queryKey: ['context', orgKey],
    queryFn: () => session.request((api) => api.getContext(orgKey)),
  });
  return (
    <QueryView query={view}>
      {(v) => (
        <Readable>
          <Fold label="About the context" icon={Info} plain>
            <p className="muted small">
              Every station of this organization reads this before it works on an item: who you are and what you build,
              what is active, the rulings that stand, the traps to avoid. Keep it to a page. The board drafts updates from
              what happened; they wait for you below.
            </p>
          </Fold>
          <ContextProposals orgKey={orgKey} />
          <ContextEditor orgKey={orgKey} project={null} title="The organization" doc={v.org} key={`org-${v.org.version}`} />
          {v.projects.map((p) => (
            <ContextEditor
              key={`${p.slug}-${p.context.version}`}
              orgKey={orgKey}
              project={p.slug}
              title={`Project ${p.name}`}
              doc={p.context}
            />
          ))}
        </Readable>
      )}
    </QueryView>
  );
}

function ContextEditor({
  orgKey,
  project,
  title,
  doc,
}: {
  orgKey: string;
  project: string | null;
  title: string;
  doc: ContextDoc;
}) {
  const session = useSession();
  const queries = useQueryClient();
  const { busy, run } = useBusy();
  const [text, setText] = useState(doc.body ?? '');
  const id = project ?? 'org';
  const save = (body: string | null) =>
    run(async () => {
      await session.request((api) => api.putContext(orgKey, project, body));
      await queries.invalidateQueries({ queryKey: ['context', orgKey] });
    });
  const tooLong = text.length > MAX;
  return (
    <Panel
      title={title}
      testId={`context.${id}`}
      trailing={
        <Tag>
          {doc.version == null
            ? 'None yet'
            : `Version ${doc.version}${doc.createdBy ? ` by ${doc.createdBy}` : ''}${
                doc.createdAt ? ` · ${formatTime(doc.createdAt)}` : ''
              }`}
        </Tag>
      }
    >
      <textarea
        className="mono definition-editor"
        rows={project == null ? 14 : 8}
        value={text}
        onChange={(e) => setText(e.target.value)}
        aria-label={`${title}: context`}
        placeholder="## Who we are\n## What is active\n## Rulings\n## Traps"
        data-testid={`context.${id}.body`}
      />
      {tooLong && (
        <p className="error-text" role="alert">
          {text.length} characters; at most {MAX}.
        </p>
      )}
      <div className="wrap">
        <button
          className="btn filled"
          disabled={busy || tooLong || !text.trim() || text === (doc.body ?? '')}
          onClick={() => void save(text)}
          data-testid={`context.${id}.save`}
        >
          <Save size={18} aria-hidden /> Save as a new version
        </button>
        {doc.body != null && (
          <button className="btn outlined" disabled={busy} onClick={() => void save(null)} data-testid={`context.${id}.clear`}>
            <Trash size={18} aria-hidden /> Clear
          </button>
        )}
      </div>
    </Panel>
  );
}

function ContextProposals({ orgKey }: { orgKey: string }) {
  const session = useSession();
  const queries = useQueryClient();
  const toast = useToast();
  const { busy, run } = useBusy();
  const key = ['context-proposals', orgKey];
  const proposals = useQuery({
    queryKey: key,
    queryFn: () => session.request((api) => api.listContextProposals(orgKey)),
  });
  const list = proposals.data ?? [];
  const open = list.filter((p) => p.status === 'proposed');
  const refresh = async () => {
    await queries.invalidateQueries({ queryKey: key });
    await queries.invalidateQueries({ queryKey: ['context', orgKey] });
  };
  const decide = (p: ContextProposal, status: 'accepted' | 'rejected', body?: string) =>
    run(async () => {
      await session.request((api) => api.decideContextProposal(orgKey, p.id, { status, body }));
      await refresh();
    });
  const propose = () =>
    run(async () => {
      await session.request((api) => api.proposeContext(orgKey));
      toast('The board is drafting a proposal; it shows here when it is ready.');
    });
  return (
    <Panel
      title="Proposals"
      testId="context.proposals"
      trailing={
        <button className="btn tonal compact" disabled={busy} onClick={() => void propose()} data-testid="context.propose">
          <Sparkles size={16} aria-hidden /> Draft one now
        </button>
      }
    >
      {open.length === 0 && <p className="muted">No proposal waits for you.</p>}
      {open.map((p) => (
        <OpenProposal key={p.id} p={p} busy={busy} onDecide={decide} />
      ))}
      {list.filter((p) => p.status !== 'proposed').length > 0 && (
        <ul className="plain" data-testid="context.proposals.closed">
          {list
            .filter((p) => p.status !== 'proposed')
            .map((p) => (
              <li key={p.id} className="muted">
                {formatTime(p.createdAt)} · {p.status}
                {p.decidedBy ? ` by ${p.decidedBy}` : ''}
                {p.edited ? ' (edited)' : ''}
              </li>
            ))}
        </ul>
      )}
    </Panel>
  );
}

function OpenProposal({
  p,
  busy,
  onDecide,
}: {
  p: ContextProposal;
  busy: boolean;
  onDecide: (p: ContextProposal, status: 'accepted' | 'rejected', body?: string) => unknown;
}) {
  const [text, setText] = useState(p.body);
  return (
    <div className="card padded stack tight" data-testid={`context.proposal.${p.id}`}>
      <p className="small muted">
        Drafted {formatTime(p.createdAt)} from version {p.baseVersion} · {formatUsd(p.costUsdMicros)}
      </p>
      {p.reasons.length > 0 && (
        <ul data-testid="context.proposal.reasons">
          {p.reasons.map((r, i) => (
            <li key={i}>
              {r.change}: {r.reason}
            </li>
          ))}
        </ul>
      )}
      <textarea
        className="mono definition-editor"
        rows={12}
        value={text}
        onChange={(e) => setText(e.target.value)}
        aria-label="The proposed context"
        data-testid="context.proposal.body"
      />
      <div className="wrap">
        <button
          className="btn filled"
          disabled={busy || !text.trim()}
          onClick={() => void onDecide(p, 'accepted', text === p.body ? undefined : text)}
          data-testid="context.proposal.accept"
        >
          <Check size={18} aria-hidden /> {text === p.body ? 'Accept' : 'Accept edited'}
        </button>
        <button
          className="btn outlined"
          disabled={busy}
          onClick={() => void onDecide(p, 'rejected')}
          data-testid="context.proposal.reject"
        >
          <X size={18} aria-hidden /> Reject
        </button>
      </div>
    </div>
  );
}

/** A count on the tab while proposals wait for staff. */
export function ContextNeedsYou({ orgKey }: { orgKey: string }) {
  const session = useSession();
  const view = useQuery({
    queryKey: ['context', orgKey],
    queryFn: () => session.request((api) => api.getContext(orgKey)),
  });
  const n = view.data?.openProposals ?? 0;
  return n > 0 ? (
    <span className="badge" title={`${n} context proposal${n === 1 ? '' : 's'} wait for you`}>
      {n}
    </span>
  ) : null;
}
