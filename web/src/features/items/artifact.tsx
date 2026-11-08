// One artifact document: verdict, station, runner, model,
// times, cost, the decisions it asks, the Markdown body, links and files.

import { useQuery } from '@tanstack/react-query';
import { Download, File as FileIcon, Image, Star } from 'lucide-react';
import { useState } from 'react';
import { Link, useParams } from 'react-router-dom';
import { describeChoice, humanize, isEmptyChoice, isPicture, stateLabel, type Artifact, type FileRef } from '../../api/models';
import { deliverFile } from '../../shared/lib/files';
import { formatBytes, formatCount, formatDuration, formatTime, formatUsd } from '../../shared/lib/format';
import { BackButton } from '../../shared/ui/back';
import { LinkRow, MarkdownText, QueryView, Readable, Section, Spinner, Tag, TopBar, VerdictTag } from '../../shared/ui/common';
import { useSession, useShowError, useToast } from '../../shared/providers';

export function ArtifactScreen() {
  const { id = '' } = useParams();
  const session = useSession();
  const artifact = useQuery({
    queryKey: ['artifact', id],
    queryFn: () => session.request((api) => api.getArtifact(id)),
    // An artifact never changes once written.
    staleTime: Infinity,
  });
  return (
    <div className="page">
      <TopBar leading={<BackButton />} title={<h1>Artifact</h1>} />
      <div className="page-body">
        <QueryView query={artifact}>
          {(a) => (
            <Readable>
              <ArtifactContent artifact={a} />
            </Readable>
          )}
        </QueryView>
      </div>
    </div>
  );
}

function ArtifactContent({ artifact: a }: { artifact: Artifact }) {
  const session = useSession();
  const showError = useShowError();
  const toast = useToast();
  const [downloading, setDownloading] = useState<string | null>(null);
  const openFile = async (file: FileRef) => {
    setDownloading(file.name);
    try {
      const d = await session.request((api) => api.downloadArtifactFile(a.id, file.name));
      toast(deliverFile(file.name, d.blob));
    } catch (e) {
      await showError(e);
    } finally {
      setDownloading(null);
    }
  };
  const seconds = (a.finishedAt.getTime() - a.startedAt.getTime()) / 1000;
  const facts: [string, string][] = [
    ['Item', a.item],
    ['Column', a.column ? `${stateLabel(a.column)}, station ${a.step + 1}` : '—'],
    ['Station', `${a.station.name}${a.station.version ? ` v${a.station.version}` : ''}`],
    ['Runner', `${humanize(a.runner.kind)} · ${a.runner.id}`],
    ['Model', a.modelName ?? 'none (the run broke before one was chosen)'],
    ['Started', formatTime(a.startedAt)],
    ['Finished', `${formatTime(a.finishedAt)} (${formatDuration(seconds)})`],
    ['Tokens', `${formatCount(a.cost.tokensIn)} in · ${formatCount(a.cost.tokensOut)} out`],
    ['Cost', formatUsd(a.cost.usdMicros)],
    ...(a.next && !isEmptyChoice(a.next) ? [['Next station', describeChoice(a.next, "the step's")] as [string, string]] : []),
  ];
  return (
    <div className="artifact">
      <div className="row">
        <h2 className="spacer">{humanize(a.station.kind)} station</h2>
        <VerdictTag verdict={a.verdict} />
      </div>
      {a.summary && <p className="lead">{a.summary}</p>}
      <div className="card padded">
        <table className="facts">
          <tbody>
            {facts.map(([label, value]) => (
              <tr key={label}>
                <th>{label}</th>
                <td>{value}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {a.runner.runUrl && <LinkRow link={{ kind: 'run', url: a.runner.runUrl, title: 'GitHub run' }} />}
      {session.isStaff && a.decisions.length > 0 && (
        <Section title="Decisions asked" testId="artifact.decisions">
          <p className="muted small">
            {a.verdict === 'needs_human'
              ? 'The station waits for these answers.'
              : 'These are answered before approving.'}{' '}
            <Link to={`/items/${encodeURIComponent(a.item)}`} data-testid="artifact.decisions.item">
              Answer them on {a.item}
            </Link>
          </p>
          <div className="stack tight">
            {a.decisions.map((d) => (
              <div key={d.id} className="card padded decision" data-testid={`artifact.decision.${d.id}`}>
                <h4 className="decision-question">{d.question}</h4>
                {d.why && <p className="small muted decision-why">{d.why}</p>}
                <ul className="decision-asked-options">
                  {d.options.map((o, n) => (
                    <li key={n}>
                      <span className="wrap tight">
                        <span>{o.label}</span>
                        {o.recommended && (
                          <Tag tone="primary" icon={Star}>
                            Recommended
                          </Tag>
                        )}
                      </span>
                      {o.effect && <span className="small muted">{o.effect}</span>}
                    </li>
                  ))}
                  {d.other && <li className="muted">Other: an answer of your own</li>}
                </ul>
              </div>
            ))}
          </div>
        </Section>
      )}
      <Section title="Body">
        {a.body.trim() ? <MarkdownText text={a.body} /> : <p className="muted small">Empty.</p>}
      </Section>
      {a.links.length > 0 && (
        <Section title="Links">
          {a.links.map((l) => (
            <LinkRow key={l.url} link={l} />
          ))}
        </Section>
      )}
      {a.files.length > 0 && (
        <Section title="Files">
          <div className="list">
            {a.files.map((f) => (
              <button
                key={f.name}
                className="list-row clickable"
                disabled={downloading != null}
                onClick={() => void openFile(f)}
                data-testid={`file.${f.name}`}
              >
                {isPicture(f.mediaType) ? <Image size={20} aria-hidden /> : <FileIcon size={20} aria-hidden />}
                <span className="row-card-text">
                  <span>{f.name}</span>
                  <span className="small muted">
                    {f.mediaType} · {formatBytes(f.bytes)}
                  </span>
                </span>
                {downloading === f.name ? <Spinner /> : <Download size={20} aria-hidden />}
              </button>
            ))}
          </div>
        </Section>
      )}
    </div>
  );
}
