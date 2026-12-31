// The ways to the browser view: a line of the Now tab, and a button at a question about the browser.
//
// Both show only while a browser is open. The page that was read is not named here: its address is shown in the view.

import type { ReactElement } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import type { TermBrowserStatus } from "../../api/generated/TermBrowserStatus";
import { openBrowser } from "./browserUrl";
import { useTermBrowser } from "./useTermBrowser";
import { OPEN_LABEL, asksForBrowser, whoWords } from "./words";
import "./browserDoor.css";

function useOpen(termId: string): () => void {
  const navigate = useNavigate();
  const at = useLocation();
  return () => openBrowser(navigate, at, termId);
}

/** The section of the Now tab. */
export function BrowserLine({ termId }: { termId: string }): ReactElement | null {
  const state = useTermBrowser(termId);
  return state === null ? null : <OpenLine termId={termId} state={state} />;
}

function OpenLine({ termId, state }: { termId: string; state: TermBrowserStatus["state"] }): ReactElement {
  const open = useOpen(termId);
  return (
    <section className="kb-brwdoor" aria-label="Browser" data-testid="now-browser" data-state={state}>
      <div className="kb-brwdoor__text">
        <h3 className="kb-panel__title">Browser</h3>
        <p className="kb-brwdoor__who">{whoWords(state, true)}</p>
      </div>
      <button type="button" className="kb-brwdoor__btn" data-testid="now-browser-open" onClick={open}>
        Open
      </button>
    </section>
  );
}

export interface AskBrowserProps {
  termId: string;
  className: string;
  tabIndex?: number;
  /** Beside a list of questions it says whose browser. */
  of?: string;
}

/** The button at a question that says "kb browser". The words are the agent's: they only ask, they open nothing. */
export function AskBrowserButton({ text, ...at }: AskBrowserProps & { text: string | null | undefined }): ReactElement | null {
  return asksForBrowser(text) ? <WhileOpen {...at} /> : null;
}

function WhileOpen(at: AskBrowserProps): ReactElement | null {
  return useTermBrowser(at.termId) === null ? null : <OpenButton {...at} />;
}

function OpenButton({ termId, className, tabIndex, of }: AskBrowserProps): ReactElement {
  const open = useOpen(termId);
  return (
    <button type="button" className={className} tabIndex={tabIndex} data-testid="ask-browser" aria-label={of === undefined ? undefined : `${OPEN_LABEL}, ${of}`} onClick={open}>
      {OPEN_LABEL}
    </button>
  );
}
