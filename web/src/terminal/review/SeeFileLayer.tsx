// One file over the page, to be read: the To review page and the Files tab open it here. Markdown is drawn by the
// Conversation view's own component, an SVG by its figure (as an image: no script in it runs), a web page in a frame
// that can do nothing (`files/stillPage.ts`), a picture as it is, every other text with line numbers and colours. What
// is no text says what it is. A PDF opens in the browser's own viewer, in a tab of its own.
//
// Whatever the file is, the buttons stand at the same place and the layer has the same size: going to the next file
// moves nothing.

import { useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { StateCard } from "@kb/ui/StateCard";
import { toast } from "../../lib/toast";
import { ConvFigure } from "../convview/ConvFigure";
import { EMPTY_CTX } from "../convview/convLinks";
import { ConvMarkdown } from "../convview/ConvMarkdown";
import { copyTextOk } from "../convview/ConvText";
import { displayName } from "../files/displayName";
import { readContent, type FileContent } from "../files/fileBytes";
import { REVOKE_DELAY_MS } from "../files/filesApi";
import { fmtBytes } from "../files/railShared";
import { Said } from "../files/Said";
import { SourceText } from "../files/SourceText";
import { stillPage } from "../files/stillPage";
import type { MediaCache, MediaResult } from "../gfx/media";
import { DriveError } from "../phone/driveApi";
import { folderHref, PAGE_MAX, TEXT_MAX } from "./seeApi";
import type { SeePaper } from "./toSeeModel";

type Got = { state: "loading" } | { state: "failed"; why: string } | { state: "read"; content: FileContent };
const LOADING: Got = { state: "loading" };

/** Where the open file stands in its list. */
export interface SeeNav {
  readonly at: number;
  readonly of: number;
  readonly go: (at: number) => void;
}

export interface SeeFileLayerProps {
  termId: string;
  file: SeePaper;
  /** The Conversation view's colours, face and size. */
  look: CSSProperties;
  /** Where the file is read. Absent: the terminal's folder. */
  href?: string;
  /** Show the text as it is: no Markdown, no drawing, no web page. */
  plain?: boolean;
  /** It is a picture: the cache that loads it, and its key there. */
  picture?: { readonly media: MediaCache; readonly id: string };
  /** What is shown in place of a file that is read: a document of kb, in its own frame. */
  frame?: ReactNode;
  nav?: SeeNav;
  /** What can be done with the file, before Download. */
  put?: ReactNode;
  /** More of it, behind "More". */
  more?: ReactNode;
  phone: boolean;
  saving: boolean;
  /** Absent: there is nothing to download. */
  onSave?: (file: SeePaper) => void;
  onClose: () => void;
  /** Where the focus goes when it closes: the row of the file shown last. Without one, where it was. */
  backTo?: () => HTMLElement | null;
  /** Beside its list in a layer that is open already: no dialog of its own, and Close is that layer's. */
  inside?: boolean;
}

const WRAP_KEY = "kb.term.files.wrap";
/** Long lines go on in the next one, until he says otherwise in this browser. */
function readWrap(): boolean {
  try {
    return globalThis.localStorage?.getItem(WRAP_KEY) !== "0";
  } catch {
    return true;
  }
}
function writeWrap(on: boolean): void {
  try {
    globalThis.localStorage?.setItem(WRAP_KEY, on ? "1" : "0");
  } catch {
    // The choice holds for this file only.
  }
}

function Picture({ media, id, name }: { media: MediaCache; id: string; name: string }): ReactElement {
  const [got, setGot] = useState<{ id: string; result: MediaResult } | null>(null);
  useEffect(() => {
    let here = true;
    const set = (result: MediaResult): void => {
      if (here) setGot({ id, result });
    };
    media.pin(id);
    media.load(id).then(set, () => set("missing"));
    return () => {
      here = false;
      media.unpin(id);
    };
  }, [media, id]);
  if (got === null || got.id !== id) return <StateCard kind="loading" size="inline" title="Loading the picture" />;
  if (got.result === "missing") return <StateCard kind="empty" size="inline" title="This picture cannot be shown here" reason="Download it to open it." />;
  return <img className="kb-seelayer__picture" src={got.result.url} alt={name} decoding="async" draggable={false} />;
}

/** `sandbox=""` allows nothing: see `files/stillPage.ts`. */
function StillPage({ html }: { html: string }): ReactElement {
  const page = useMemo(() => stillPage(html), [html]);
  return <iframe className="kb-seelayer__page" title="Page" sandbox="" referrerPolicy="no-referrer" srcDoc={page} data-testid="see-page" />;
}

/**
 * The browser's viewer draws it, not kb: the address has the one type of a PDF, so its bytes are never taken for a
 * page, and what is in the document runs in the viewer or not at all.
 */
function Pdf({ bytes }: { bytes: Uint8Array }): ReactElement {
  const [url, setUrl] = useState<string | null>(null);
  const viewer = navigator.pdfViewerEnabled !== false;
  useEffect(() => {
    if (!viewer) return;
    const made = URL.createObjectURL(new Blob([bytes as BlobPart], { type: "application/pdf" }));
    setUrl(made);
    return () => {
      // The other tab may still be reading it.
      setTimeout(() => URL.revokeObjectURL(made), REVOKE_DELAY_MS);
    };
  }, [bytes, viewer]);
  if (!viewer) return <StateCard kind="empty" size="inline" title="This is a PDF document" reason="This browser cannot show it. Download it to read it." />;
  return (
    <div className="kb-seelayer__pdf">
      <p className="kb-review__note">This is a PDF document.</p>
      {url === null ? null : (
        <a className="kb-review__btn" href={url} target="_blank" rel="noopener noreferrer" data-testid="see-pdf">
          Open it in a new tab
        </a>
      )}
    </div>
  );
}

/** The buttons that are more than three. They stand in the row under the others, not over the text. */
function More({ children }: { children: ReactNode }): ReactElement {
  const [open, setOpen] = useState(false);
  return (
    <>
      {open ? children : null}
      <button type="button" className="kb-review__btn" data-testid="see-more" aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? "Less" : "More"}
      </button>
    </>
  );
}

export function SeeFileLayer({ termId, file, look, href, plain = false, picture, frame, nav, put, more, phone, saving, onSave, onClose, backTo, inside: within = false }: SeeFileLayerProps): ReactElement {
  const headId = useId();
  const layer = useRef<HTMLDialogElement>(null);
  const alone = !within;
  const body = useRef<HTMLDivElement>(null);
  const [answer, setAnswer] = useState<{ from: string; got: Got } | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [source, setSource] = useState(false);
  const [wrap, setWrap] = useState(readWrap);
  const from = href ?? folderHref(termId, file.path);
  const isPicture = picture !== undefined;
  const isFrame = frame !== undefined;
  const isPage = file.kind === "page" && !plain;

  const back = useRef(backTo);
  back.current = backTo;
  useLayoutEffect(() => {
    // Beside its list the focus stays on the row.
    if (!alone) return;
    const el = layer.current;
    const before = document.activeElement;
    if (el !== null && !el.open) el.showModal();
    // The arrow keys scroll the text at once.
    body.current?.focus();
    return () => {
      el?.close();
      const row = back.current?.() ?? null;
      if (row !== null) row.focus();
      else if (before instanceof HTMLElement) before.focus({ preventScroll: true });
    };
  }, []);

  useEffect(() => {
    if (isPicture || isFrame) return;
    const ctl = new AbortController();
    const set = (got: Got): void => {
      if (!ctl.signal.aborted) setAnswer({ from, got });
    };
    set(LOADING);
    readContent(from, ctl.signal, isPage ? PAGE_MAX : TEXT_MAX).then(
      (content) => set({ state: "read", content }),
      (e: unknown) => set({ state: "failed", why: e instanceof DriveError ? displayName(e.detail) : "The daemon did not answer." }),
    );
    return () => ctl.abort();
  }, [from, isPage, isPicture, isFrame, attempt]);
  // Another file starts at its top.
  useLayoutEffect(() => {
    if (body.current !== null) body.current.scrollTop = body.current.scrollLeft = 0;
  }, [from]);

  // A button can go away with the file it was for ("Wrap lines", and then a picture). The keyboard would be nowhere:
  // the arrows dead, and other keys with the page behind. Each time that is so, the text has it.
  useLayoutEffect(() => {
    if (document.activeElement === null || document.activeElement === document.body) body.current?.focus({ preventScroll: true });
  });

  const got = answer !== null && answer.from === from ? answer.got : LOADING;
  const content = !isPicture && !isFrame && got.state === "read" ? got.content : null;
  const text = content?.is === "text" && content.text !== "" ? content.text : null;
  const cut = content?.is === "text" && content.cut;
  // Half a page or half a drawing is none.
  const asPage = isPage && text !== null && !cut && !source;
  const canDraw = file.kind === "document" && !plain && !(file.ext === "svg" && cut);
  const drawn = canDraw && !source;
  const twoViews = text !== null && (canDraw || (isPage && !cut));
  // A page that is read whole can be longer than a text is shown.
  const shown = text !== null && text.length > TEXT_MAX ? text.slice(0, text.lastIndexOf("\n", TEXT_MAX) + 1 || TEXT_MAX) : text;
  const asSource = text !== null && !asPage && !drawn;

  let inside: ReactElement;
  if (isFrame) inside = <>{frame}</>;
  else if (picture !== undefined) inside = <Picture media={picture.media} id={picture.id} name={displayName(file.name)} />;
  else if (got.state === "failed") {
    inside = <StateCard kind="degraded" size="inline" title="Could not read the file" reason={got.why} actions={[{ label: "Try again", key: "retry", onClick: () => setAttempt((n) => n + 1) }]} />;
  } else if (content === null) inside = <StateCard kind="loading" size="inline" title="Loading the file" />;
  else if (content.is === "pdf") inside = <Pdf bytes={content.bytes} />;
  else if (content.is === "binary") {
    inside = <StateCard kind="empty" size="inline" title="This file is not a text" reason={content.what === null ? "Download it to open it with another program." : `It is ${content.what}. Download it to open it.`} />;
  } else if (text === null || shown === null) inside = <StateCard kind="empty" size="inline" title="This file is empty" />;
  else if (asPage) inside = <StillPage key={from} html={text} />;
  else if (asSource) inside = <SourceText key={from} name={file.name} text={shown} wrap={wrap} />;
  else {
    inside = (
      <div className="kb-convview kb-review__text" data-phone={phone ? "" : undefined} style={look}>
        {file.ext === "svg" ? (
          <div className="kb-cvmd">
            <ConvFigure kind="svg" source={text}>
              <pre className="kb-cvmd__pre">{text}</pre>
            </ConvFigure>
          </div>
        ) : (
          <ConvMarkdown text={text} ctx={EMPTY_CTX} hitKey={`see:${file.path}`} />
        )}
      </div>
    );
  }

  let note = file.bytes === null ? "" : fmtBytes(file.bytes);
  if (asPage) note = "Scripts and links are off. Only what is inside this file is shown.";
  else if (cut || shown !== text) note = `Only the start is shown${note === "" ? "" : `. The whole file is ${note}`}. Download it to read the rest.`;

  const go = (step: -1 | 1): void => {
    const to = nav === undefined ? -1 : nav.at + step;
    if (nav !== undefined && to >= 0 && to < nav.of) nav.go(to);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLElement>): void => {
    // No key pressed here reaches the page behind. The layer around it takes the same care.
    if (alone) e.stopPropagation();
    if (e.key === "Escape") {
      if (!alone) return;
      e.preventDefault();
      onClose();
      return;
    }
    if ((e.key !== "ArrowLeft" && e.key !== "ArrowRight") || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    // Where a line is wider than the layer these keys move the text.
    const box = body.current;
    if (nav === undefined || (box !== null && box.scrollWidth > box.clientWidth)) return;
    e.preventDefault();
    go(e.key === "ArrowLeft" ? -1 : 1);
  };
  const step = (to: -1 | 1, label: string): ReactElement => (
    <button
      type="button"
      className="kb-review__btn kb-seelayer__step"
      data-testid={to < 0 ? "see-prev" : "see-next"}
      aria-label={label}
      title={label}
      // Not `disabled`: the keyboard would lose its place at the last file.
      aria-disabled={nav === undefined || (to < 0 ? nav.at === 0 : nav.at === nav.of - 1) || undefined}
      onClick={() => go(to)}
    >
      {to < 0 ? <Icon.ArrowLeft aria-hidden="true" /> : <Icon.Arrow aria-hidden="true" />}
    </button>
  );

  const buttons = (
    <div className="kb-seelayer__do" data-testid="see-do">
      {put}
      {onSave === undefined ? null : (
        <button type="button" className="kb-review__btn" data-testid="see-save" disabled={saving} onClick={() => onSave(file)}>
          Download
        </button>
      )}
      {more ? <More>{more}</More> : null}
    </div>
  );

  const all = (
    <>
      <header className="kb-seelayer__head">
        {nav !== undefined && nav.of > 1 ? (
          <div className="kb-seelayer__nav">
            {step(-1, "Previous file")}
            {step(1, "Next file")}
            <span className="kb-seelayer__count" data-testid="see-count">
              {nav.at + 1} of {nav.of}
            </span>
          </div>
        ) : null}
        <h3 className="kb-seelayer__name" id={headId} dir="auto">
          {displayName(file.path)}
        </h3>
        {phone ? null : buttons}
        {alone ? (
          <button type="button" className="kb-review__btn kb-seelayer__close" data-testid="see-close" onClick={onClose}>
            Close
          </button>
        ) : null}
      </header>
      <div className="kb-seelayer__bar">
        <p className="kb-review__note" data-testid="see-note">
          {note}
        </p>
        {twoViews ? (
          <div className="kb-seelayer__views" role="group" aria-label="View">
            <button type="button" className="kb-review__btn" aria-pressed={!source} data-testid="see-as-page" onClick={() => setSource(false)}>
              Page
            </button>
            <button type="button" className="kb-review__btn" aria-pressed={source} data-testid="see-as-source" onClick={() => setSource(true)}>
              Source
            </button>
          </div>
        ) : null}
        {asSource ? (
          <button
            type="button"
            className="kb-review__btn"
            aria-pressed={wrap}
            data-testid="see-wrap"
            onClick={() => {
              setWrap(!wrap);
              writeWrap(!wrap);
            }}
          >
            Wrap lines
          </button>
        ) : null}
        {text !== null && !asPage ? (
          <button type="button" className="kb-review__btn" data-testid="see-copy" onClick={() => void copyTextOk(shown ?? text).then((ok) => (ok ? toast.ok("Copied") : undefined))}>
            Copy
          </button>
        ) : null}
      </div>
      <div ref={body} className="kb-seelayer__body" role="region" aria-label="Contents" tabIndex={0} data-testid="see-body" data-fill={asPage || isPicture || isFrame ? "" : undefined}>
        {inside}
      </div>
      {phone ? buttons : null}
    </>
  );
  if (!alone) {
    return (
      <section className="kb-seelayer kb-seelayer--in" data-testid="see-layer" aria-labelledby={headId} onKeyDown={onKeyDown}>
        {all}
      </section>
    );
  }
  return (
    <dialog
      ref={layer}
      className="kb-seelayer"
      data-testid="see-layer"
      data-phone={phone ? "" : undefined}
      aria-labelledby={headId}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      // Closed by the browser without asking (Back on a phone, pressed twice).
      onClose={(e) => {
        if (!e.currentTarget.open) onClose();
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      onKeyDown={onKeyDown}
    >
      {all}
      <Said />
    </dialog>
  );
}
