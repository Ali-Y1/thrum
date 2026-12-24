// One artifact document: verdict, station, runner, model,
// times, cost, the decisions it asks, the Markdown body, links and files. An error
// run says why it ended when its runner could tell.
// Pictures and videos show inline, the evidence the tester judges by; the pictures
// open as a slideshow, and an item shows its last verify's the same way.

import { useQuery } from '@tanstack/react-query';
import { Download, File as FileIcon, Images, Star, TriangleAlert } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Link, useParams } from 'react-router-dom';
import {
  capitalized,
  causeLabel,
  describeChoice,
  humanize,
  isEmptyChoice,
  isPicture,
  isVideo,
  stateLabel,
  stationRun,
  type Artifact,
  type FileRef,
  type Item,
} from '../../api/models';
import { deliverFile } from '../../shared/lib/files';
import { formatBytes, formatCount, formatDuration, formatShortAge, formatTime, formatUsd } from '../../shared/lib/format';
import { BackButton } from '../../shared/ui/back';
import { LinkRow, MarkdownText, Panel, QueryView, Readable, Section, Spinner, Tag, TopBar, VerdictTag } from '../../shared/ui/common';
import { ItemFeatures } from '../feature-map/features';
import { useSession, useShowError, useToast } from '../../shared/providers';
import { PictureGrid, Slideshow, useArtifactSlide } from '../feature-map/slideshow';

/** An artifact never changes once written: one read serves its page and its item's. */
const artifactQuery = (id: string) => ['artifact', id];

export function ArtifactScreen() {
  const { id = '' } = useParams();
  const session = useSession();
  const artifact = useQuery({
    queryKey: artifactQuery(id),
    queryFn: () => session.request((api) => api.getArtifact(id)),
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
  const slide = useArtifactSlide();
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
        {a.cause && (
          <Tag tone="error" icon={TriangleAlert} testId="artifact.cause">
            {capitalized(causeLabel(a.cause))}
          </Tag>
        )}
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
      {/* What this verify run proved of each named sub-feature. */}
      {a.station.kind === 'verify' && <ItemFeatures itemKey={a.item} artifactId={a.id} />}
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
          <PictureGrid
            slides={a.files.filter((f) => isPicture(f.mediaType)).map((f) => slide(a.id, f))}
            testId="artifact.pictures"
          />
          {a.files
            .filter((f) => isVideo(f.mediaType))
            .map((f) => (
              <EvidenceVideo key={f.name} artifactId={a.id} file={f} />
            ))}
          {a.files.some((f) => !isPicture(f.mediaType) && !isVideo(f.mediaType)) && (
            <div className="list">
              {a.files
                .filter((f) => !isPicture(f.mediaType) && !isVideo(f.mediaType))
                .map((f) => (
                  <button
                    key={f.name}
                    className="list-row clickable"
                    disabled={downloading != null}
                    onClick={() => void openFile(f)}
                    data-testid={`file.${f.name}`}
                  >
                    <FileIcon size={20} aria-hidden />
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
          )}
        </Section>
      )}
    </div>
  );
}

/**
 * A file of the artifact as an object URL while it is shown, fetched the way every
 * download is (the session's cookie or token), and revoked when it goes.
 */
function useFileUrl(artifactId: string, name: string): { blob: Blob | null; url: string | null; failed: boolean } {
  const session = useSession();
  const [shown, setShown] = useState<{ blob: Blob | null; url: string | null; failed: boolean }>({
    blob: null,
    url: null,
    failed: false,
  });
  useEffect(() => {
    let live = true;
    let url: string | null = null;
    session.request((api) => api.downloadArtifactFile(artifactId, name)).then(
      (d) => {
        if (!live) return;
        url = URL.createObjectURL(d.blob);
        setShown({ blob: d.blob, url, failed: false });
      },
      () => {
        if (live) setShown({ blob: null, url: null, failed: true });
      },
    );
    return () => {
      live = false;
      if (url) URL.revokeObjectURL(url);
    };
  }, [session, artifactId, name]);
  return shown;
}

/** A recording, played in place; its bytes come once, then the player seeks in them. */
export function EvidenceVideo({ artifactId, file }: { artifactId: string; file: FileRef }) {
  const { blob, url, failed } = useFileUrl(artifactId, file.name);
  const toast = useToast();
  return (
    <figure className="evidence-video" data-testid={`evidence.${file.name}`}>
      {url ? (
        <video src={url} controls preload="metadata" aria-label={file.name} />
      ) : (
        <div className="evidence-video-pending">
          {failed ? <span className="small error-text">Could not load the recording.</span> : <Spinner size={18} />}
        </div>
      )}
      <figcaption className="row">
        <span className="small muted ellipsis spacer">
          {file.name} · {formatBytes(file.bytes)}
        </span>
        <button
          className="btn text"
          disabled={!blob}
          onClick={() => blob && toast(deliverFile(file.name, blob))}
          data-testid={`evidence.${file.name}.save`}
        >
          <Download size={16} aria-hidden /> Save
        </button>
      </figcaption>
    </figure>
  );
}

/**
 * What the item's last verify saved, as a slideshow on the item's own page: the
 * tester judges the item by it without opening the run. Nothing while no verify ran or it
 * saved no picture.
 */
export function ItemEvidence({ item }: { item: Item }) {
  const session = useSession();
  const slide = useArtifactSlide();
  const run = stationRun(item, 'verify');
  const id = run?.artifactId ?? '';
  const artifact = useQuery({
    queryKey: artifactQuery(id),
    queryFn: () => session.request((api) => api.getArtifact(id)),
    enabled: id !== '',
    staleTime: Infinity,
    retry: false,
  });
  const pictures = (artifact.data?.files ?? []).filter((f) => isPicture(f.mediaType));
  if (!run || pictures.length === 0) return null;
  return (
    <Panel
      title="Evidence"
      icon={Images}
      count={pictures.length}
      trailing={
        <Link to={`/artifacts/${encodeURIComponent(id)}`} className="small" data-testid="item.evidence.run">
          The verify run
        </Link>
      }
      testId="item.evidence"
    >
      <div className="stack tight">
        <p className="small muted wrap tight">
          What the last verify saved, {formatShortAge(run.at)} <VerdictTag verdict={run.verdict} />
        </p>
        <Slideshow slides={pictures.map((f) => slide(id, f))} testId="item.evidence.slides" />
      </div>
    </Panel>
  );
}
