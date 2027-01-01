// Mounted once at the app root, beside NotifyHost: keeps this device's subscription registered, and goes to the
// terminal of a notification that was tapped while a page of kb is open. With several pages open the service worker
// asks each whether the terminal is its own (`push-sw.js`), so that it opens in the window of its project or group.

import { useContext, useEffect, useRef } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { useLocation, useNavigate } from "react-router-dom";
import { useIdentity } from "../../hooks/useArtifactHost";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { toQuestion } from "../agentAsks";
import { askFocus } from "../focusIntent";
import { appScope, scopeAt, scopeFrom, scopeKey, type Scope } from "../hub/scopeHere";
import { UNPLACED_PROJECT, buildHubUrl } from "../hub/termHub";
import { knownPlace } from "../notify/places";
import { REVIEW_PATH } from "../review/reviewModel";
import { openTerminal } from "../split/splitPage";
import { keepSubscribed } from "./device";

/** What a page answers the worker: how well the terminal fits it, 1 is best and 0 is not at all; where it opens anew. */
export interface Yours {
  readonly fits: number;
  readonly url: string;
}

/** `phone`: there a project is a filter of one page, so a tap never leads away from it; not in an app of one group. Null: not known here. */
export function yours(term: string, scope: Scope | null, phone: boolean): Yours | null {
  const at = knownPlace(term);
  if (at === null) return null;
  const group = scopeFrom(null, at.group);
  const project = at.project === UNPLACED_PROJECT ? null : scopeFrom(at.project, null);
  const mine = scopeKey(scope);
  const fits = group !== null && mine === scopeKey(group) ? 1 : project !== null && mine === scopeKey(project) ? 2 : mine === "" || phone ? 3 : 0;
  return { fits, url: buildHubUrl({ id: term, scope: group ?? project }) };
}

export default function PushHost(): null {
  const admitted = useIdentity()?.terminal_admitted === true;
  const navigate = useNavigate();
  const nav = useRef(navigate);
  nav.current = navigate;
  const qc = useContext(QueryClientContext);
  const { pathname, search } = useLocation();
  const phone = usePhonePanel();
  const here = useRef({ pathname, search, phone });
  here.current = { pathname, search, phone };

  useEffect(() => {
    if (admitted) void keepSubscribed();
  }, [admitted]);

  useEffect(() => {
    const worker = "serviceWorker" in navigator ? navigator.serviceWorker : undefined;
    if (!admitted || worker === undefined) return undefined;
    const onMessage = (e: MessageEvent): void => {
      const said = e.data as { type?: unknown; term?: unknown; review?: unknown; kind?: unknown } | null;
      if (said?.type === "kb-yours?" && typeof said.term === "string") {
        const at = here.current;
        e.ports[0]?.postMessage(yours(said.term, scopeAt(at.pathname, at.search), at.phone && appScope() === null));
        return;
      }
      if (said?.type !== "kb-open-terminal") return;
      const term = said.term;
      if (typeof term !== "string") return void nav.current(said.review === true ? REVIEW_PATH : buildHubUrl());
      const there = (): void => {
        askFocus(term);
        openTerminal(nav.current, term);
      };
      // The notice may be old: a question that was answered since is not gone to.
      if (said.kind === "asks") toQuestion(qc, term, there);
      else there();
    };
    worker.addEventListener("message", onMessage);
    return () => worker.removeEventListener("message", onMessage);
  }, [admitted, qc]);

  return null;
}
