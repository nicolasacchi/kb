// Mounted once at the app root, beside NotifyHost: keeps this device's subscription registered, and goes to the
// terminal of a notification that was tapped while a page of kb is open.

import { useContext, useEffect, useRef } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { useNavigate } from "react-router-dom";
import { useIdentity } from "../../hooks/useArtifactHost";
import { toQuestion } from "../agentAsks";
import { askFocus } from "../focusIntent";
import { buildHubUrl } from "../hub/termHub";
import { REVIEW_PATH } from "../review/reviewModel";
import { openTerminal } from "../split/splitPage";
import { keepSubscribed } from "./device";

export default function PushHost(): null {
  const admitted = useIdentity()?.terminal_admitted === true;
  const navigate = useNavigate();
  const nav = useRef(navigate);
  nav.current = navigate;
  const qc = useContext(QueryClientContext);

  useEffect(() => {
    if (admitted) void keepSubscribed();
  }, [admitted]);

  useEffect(() => {
    const worker = "serviceWorker" in navigator ? navigator.serviceWorker : undefined;
    if (!admitted || worker === undefined) return undefined;
    const onMessage = (e: MessageEvent): void => {
      const said = e.data as { type?: unknown; term?: unknown; review?: unknown; kind?: unknown } | null;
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
