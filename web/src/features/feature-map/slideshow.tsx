// Pictures as a slideshow: one at a time with what it shows, the next and the
// previous by button, arrow key or thumbnail.
//
// - [Slideshow]: the stage in a page, one picture fetched at a time; it opens larger.
// - [useSlideshow]: the stage in a dialog, with every picture as a thumbnail under it.
// - [PictureGrid]: the pictures as thumbnails; one opens the slideshow at itself.
//
// A picture's bytes are fetched once, the way every download is (the session's cookie or
// token), however many places show it; each place makes its own object URL and gives it back.

import { useQueryClient } from '@tanstack/react-query';
import { ChevronLeft, ChevronRight, Download, ImageOff, Maximize2 } from 'lucide-react';
import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { deliverFile } from '../../shared/lib/files';
import { fileTitle } from '../../shared/lib/format';
import { Spinner } from '../../shared/ui/common';
import { useDialog, useSession, useToast } from '../../shared/providers';

/** One picture of a slideshow. */
export interface Slide {
  /** What names its bytes among everything the app fetched. */
  id: string;
  /** The file's name: what it is saved as. */
  name: string;
  /** What it shows; left out, the file's name read as words (`fileTitle`). */
  title?: string;
  /** A line under the title: which sub-feature, which run. */
  note?: string;
  load: () => Promise<Blob>;
}

export const slideTitle = (s: Slide): string => s.title ?? fileTitle(s.name);

/** Makes the slide of an artifact's file. */
export function useArtifactSlide(): (
  artifactId: string,
  file: { name: string },
  text?: { title?: string; note?: string },
) => Slide {
  const session = useSession();
  return useCallback(
    (artifactId, file, text) => ({
      id: `artifact/${artifactId}/${file.name}`,
      name: file.name,
      ...text,
      load: () => session.request((api) => api.downloadArtifactFile(artifactId, file.name)).then((d) => d.blob),
    }),
    [session],
  );
}

interface Shown {
  blob: Blob | null;
  url: string | null;
  failed: boolean;
}

const pending: Shown = { blob: null, url: null, failed: false };

/** A slide's picture as an object URL while it is shown, revoked when it goes. */
export function usePicture(slide: Slide | null): Shown {
  const queries = useQueryClient();
  const id = slide?.id ?? null;
  const load = useRef(slide?.load);
  useEffect(() => {
    load.current = slide?.load;
  });
  const [shown, setShown] = useState<(Shown & { id: string }) | null>(null);
  useEffect(() => {
    if (id == null) return;
    let live = true;
    let url: string | null = null;
    queries
      .fetchQuery({
        queryKey: ['picture', id],
        queryFn: () => load.current!(),
        // A stored file never changes.
        staleTime: Infinity,
        retry: false,
      })
      .then(
        (blob) => {
          if (!live) return;
          url = URL.createObjectURL(blob);
          setShown({ id, blob, url, failed: false });
        },
        () => {
          if (live) setShown({ id, blob: null, url: null, failed: true });
        },
      );
    return () => {
      live = false;
      if (url) URL.revokeObjectURL(url);
    };
  }, [queries, id]);
  return shown && shown.id === id ? shown : pending;
}

const within = (n: number, count: number) => Math.min(Math.max(n, 0), Math.max(count - 1, 0));

/**
 * The picture at [index] with what it shows, and the way to the others: the buttons, the
 * arrow keys (Home and End for the first and the last), and with [strip] every picture as a
 * thumbnail.
 */
function Stage({
  slides,
  index,
  onIndex,
  strip,
  onExpand,
  onClose,
  testId,
}: {
  slides: Slide[];
  index: number;
  onIndex: (n: number) => void;
  strip: boolean;
  onExpand?: () => void;
  onClose?: () => void;
  testId: string;
}) {
  const toast = useToast();
  const at = within(index, slides.length);
  const slide = slides[at]!;
  const { blob, url, failed } = usePicture(slide);
  const go = (n: number) => onIndex(within(n, slides.length));
  const keys = (e: KeyboardEvent) => {
    const to =
      e.key === 'ArrowRight' ? at + 1 : e.key === 'ArrowLeft' ? at - 1 : e.key === 'Home' ? 0 : e.key === 'End' ? slides.length - 1 : null;
    if (to == null) return;
    e.preventDefault();
    go(to);
  };
  const title = slideTitle(slide);
  return (
    // The keys work wherever the focus is inside it: on a button, a thumbnail, or the stage
    // itself, which takes the focus of a click on the picture. A button at an end stays
    // focusable (`aria-disabled`): disabled, it would drop the focus and the keys with it.
    <div
      className={`slideshow${strip ? ' large' : ''}`}
      role="group"
      aria-label="Pictures"
      tabIndex={-1}
      onKeyDown={keys}
      data-testid={testId}
    >
      <div className="slide-frame">
        <button
          type="button"
          className="icon-btn slide-nav previous"
          aria-label="Previous picture"
          aria-disabled={at === 0}
          onClick={() => go(at - 1)}
          data-testid={`${testId}.previous`}
        >
          <ChevronLeft size={22} aria-hidden />
        </button>
        {url ? (
          onExpand ? (
            <button type="button" className="slide-picture" title="Open larger" onClick={onExpand} data-testid={`${testId}.open`}>
              <img src={url} alt={slide.name} />
            </button>
          ) : (
            <div className="slide-picture">
              <img src={url} alt={slide.name} />
            </div>
          )
        ) : (
          <div className="slide-picture waiting">
            {failed ? <span className="small error-text">Could not load the picture.</span> : <Spinner size={22} />}
          </div>
        )}
        <button
          type="button"
          className="icon-btn slide-nav next"
          aria-label="Next picture"
          aria-disabled={at === slides.length - 1}
          onClick={() => go(at + 1)}
          data-testid={`${testId}.next`}
        >
          <ChevronRight size={22} aria-hidden />
        </button>
      </div>
      <div className="slide-caption">
        <span className="slide-count" aria-live="polite" data-testid={`${testId}.count`}>
          {at + 1} of {slides.length}
        </span>
        <span className="slide-text">
          <span className="strong" data-testid={`${testId}.title`}>
            {title}
          </span>
          {slide.note && <span className="small muted">{slide.note}</span>}
          <span className="small muted mono ellipsis" title={slide.name}>
            {slide.name}
          </span>
        </span>
        {onExpand && (
          <button type="button" className="btn text compact" onClick={onExpand} data-testid={`${testId}.larger`}>
            <Maximize2 size={16} aria-hidden /> Larger
          </button>
        )}
        <button
          type="button"
          className="btn text compact"
          disabled={!blob}
          onClick={() => blob && toast(deliverFile(slide.name, blob))}
          data-testid={`${testId}.save`}
        >
          <Download size={16} aria-hidden /> Save
        </button>
        {onClose && (
          <button type="button" className="btn text compact" onClick={onClose}>
            Close
          </button>
        )}
      </div>
      {strip && slides.length > 1 && (
        <div className="slide-strip" data-testid={`${testId}.strip`}>
          {slides.map((s, n) => (
            <StripPicture key={s.id} slide={s} current={n === at} onPick={() => go(n)} testId={`${testId}.strip.${n}`} />
          ))}
        </div>
      )}
    </div>
  );
}

function StripPicture({ slide, current, onPick, testId }: { slide: Slide; current: boolean; onPick: () => void; testId: string }) {
  const { url, failed } = usePicture(slide);
  const ref = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (current) ref.current?.scrollIntoView?.({ block: 'nearest', inline: 'nearest' });
  }, [current]);
  return (
    <button
      ref={ref}
      type="button"
      className={`slide-thumb${current ? ' current' : ''}`}
      title={slideTitle(slide)}
      aria-label={slideTitle(slide)}
      aria-current={current ? 'true' : undefined}
      onClick={onPick}
      data-testid={testId}
    >
      {url ? <img src={url} alt="" /> : failed ? <ImageOff size={16} className="error-icon" aria-hidden /> : <Spinner size={14} />}
    </button>
  );
}

function SlideshowDialog({ slides, start, close }: { slides: Slide[]; start: number; close: () => void }) {
  const [index, setIndex] = useState(start);
  return <Stage slides={slides} index={index} onIndex={setIndex} strip onClose={close} testId="evidence.viewer" />;
}

/** Opens [slides] in a dialog at the one numbered [start]. */
export function useSlideshow(): (slides: Slide[], start?: number) => void {
  const dialog = useDialog();
  return useCallback(
    (slides, start = 0) => {
      if (slides.length === 0) return;
      void dialog<void>((close) => <SlideshowDialog slides={slides} start={start} close={() => close()} />);
    },
    [dialog],
  );
}

/** The slideshow in a page: one picture at a time, fetched when it is shown; it opens larger. */
export function Slideshow({ slides, testId }: { slides: Slide[]; testId: string }) {
  const [index, setIndex] = useState(0);
  const open = useSlideshow();
  if (slides.length === 0) return null;
  const at = within(index, slides.length);
  return <Stage slides={slides} index={at} onIndex={setIndex} strip={false} onExpand={() => open(slides, at)} testId={testId} />;
}

/** The pictures as thumbnails with their names; one opens the slideshow at itself. */
export function PictureGrid({ slides, testId }: { slides: Slide[]; testId?: string }) {
  const open = useSlideshow();
  if (slides.length === 0) return null;
  return (
    <div className="evidence-grid" data-testid={testId}>
      {slides.map((s, n) => (
        <GridPicture key={s.id} slide={s} onOpen={() => open(slides, n)} />
      ))}
    </div>
  );
}

function GridPicture({ slide, onOpen }: { slide: Slide; onOpen: () => void }) {
  const { url, failed } = usePicture(slide);
  return (
    <figure className="evidence-picture">
      <button type="button" className="thumbnail" title={slide.name} disabled={!url} onClick={onOpen} data-testid={`evidence.${slide.name}`}>
        {url ? (
          <img src={url} alt={slide.name} />
        ) : failed ? (
          <ImageOff size={20} className="error-icon" aria-label="Could not load the picture" />
        ) : (
          <Spinner size={18} />
        )}
      </button>
      <figcaption className="small muted ellipsis" title={slide.name}>
        {slide.name}
      </figcaption>
    </figure>
  );
}
