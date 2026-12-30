// A page or a document of a finished turn, over the To review page. Markdown is drawn by the Conversation view's own
// component, an SVG by its figure (as an image: no script in it runs). A page (.html) is shown as its text and never
// run: an agent wrote it, and here it would run with kb's own address.

import { useEffect, useId, useLayoutEffect, useRef, useState, type CSSProperties, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import { ConvFigure } from "../convview/ConvFigure";
import { EMPTY_CTX } from "../convview/convLinks";
import { ConvMarkdown } from "../convview/ConvMarkdown";
import { displayName } from "../files/displayName";
import { DriveError } from "../phone/driveApi";
import { folderHref, readText, TEXT_MAX } from "./seeApi";
import type { SeePaper } from "./toSeeModel";

type Got = { state: "loading" } | { state: "text"; text: string } | { state: "large" } | { state: "failed"; why: string };

export interface SeeFileLayerProps {
  termId: string;
  file: SeePaper;
  /** The Conversation view's colours, face and size. */
  look: CSSProperties;
  /** Where the text is read. Absent: the terminal's folder. */
  href?: string;
  /** Draw the text as it is: no Markdown, no drawing, no word on web pages. */
  plain?: boolean;
  phone: boolean;
  saving: boolean;
  onSave: (file: SeePaper) => void;
  onClose: () => void;
}

export function SeeFileLayer({ termId, file, look, href, plain = false, phone, saving, onSave, onClose }: SeeFileLayerProps): ReactElement {
  const headId = useId();
  const layer = useRef<HTMLDialogElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const [got, setGot] = useState<Got>({ state: "loading" });
  const [attempt, setAttempt] = useState(0);
  const from = href ?? folderHref(termId, file.path);

  useLayoutEffect(() => {
    const el = layer.current;
    const from = document.activeElement;
    if (el !== null && !el.open) el.showModal();
    // The arrow keys scroll the text at once.
    body.current?.focus();
    return () => {
      el?.close();
      if (from instanceof HTMLElement) from.focus({ preventScroll: true });
    };
  }, []);

  useEffect(() => {
    if (file.bytes !== null && file.bytes > TEXT_MAX) {
      setGot({ state: "large" });
      return;
    }
    const ctl = new AbortController();
    setGot({ state: "loading" });
    readText(from, ctl.signal).then(
      (text) => {
        if (!ctl.signal.aborted) setGot(text === null ? { state: "large" } : { state: "text", text });
      },
      (e: unknown) => {
        if (!ctl.signal.aborted) setGot({ state: "failed", why: e instanceof DriveError ? displayName(e.detail) : "The daemon did not answer." });
      },
    );
    return () => ctl.abort();
  }, [from, file, attempt]);

  let content: ReactElement;
  if (got.state === "loading") content = <StateCard kind="loading" size="inline" title="Loading the file" />;
  else if (got.state === "large") content = <StateCard kind="empty" size="inline" title="This file is too long to show here" reason="Download it to read it." />;
  else if (got.state === "failed") {
    content = <StateCard kind="degraded" size="inline" title="Could not read the file" reason={got.why} actions={[{ label: "Try again", key: "retry", onClick: () => setAttempt((n) => n + 1) }]} />;
  } else if (plain || file.kind === "page") content = <pre className="kb-seelayer__source">{got.text}</pre>;
  else {
    content = (
      <div className="kb-convview kb-review__text" data-phone={phone ? "" : undefined} style={look}>
        {file.ext === "svg" ? (
          <div className="kb-cvmd">
            <ConvFigure kind="svg" source={got.text}>
              <pre className="kb-cvmd__pre">{got.text}</pre>
            </ConvFigure>
          </div>
        ) : (
          <ConvMarkdown text={got.text} ctx={EMPTY_CTX} hitKey={`see:${file.path}`} />
        )}
      </div>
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
      onKeyDown={(e) => {
        // No key pressed here reaches the page behind.
        e.stopPropagation();
        if (e.key !== "Escape") return;
        e.preventDefault();
        onClose();
      }}
    >
      <header className="kb-seelayer__head">
        <h3 className="kb-seelayer__name" id={headId} dir="auto">
          {displayName(file.path)}
        </h3>
        <button type="button" className="kb-review__btn" data-testid="see-save" disabled={saving} onClick={() => onSave(file)}>
          Download
        </button>
        <button type="button" className="kb-review__btn" data-testid="see-close" onClick={onClose}>
          Close
        </button>
      </header>
      {file.kind === "page" && !plain ? (
        <p className="kb-review__note kb-seelayer__note" data-testid="see-note">
          This page is shown as text. kb does not run a page from a terminal's folder.
        </p>
      ) : null}
      <div ref={body} className="kb-seelayer__body" role="region" aria-label="Contents" tabIndex={0} data-testid="see-body">
        {content}
      </div>
    </dialog>
  );
}
