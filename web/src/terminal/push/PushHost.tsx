// Mounted once at the app root, beside NotifyHost: keeps this device's subscription registered, and goes to the
// terminal of a notification that was tapped while a page of kb is open.

import { useEffect, useRef } from "react";
import { useNavigate } from "react-router-dom";
import { useIdentity } from "../../hooks/useArtifactHost";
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

  useEffect(() => {
    if (admitted) void keepSubscribed();
  }, [admitted]);

  useEffect(() => {
    const worker = "serviceWorker" in navigator ? navigator.serviceWorker : undefined;
    if (!admitted || worker === undefined) return undefined;
    const onMessage = (e: MessageEvent): void => {
      const said = e.data as { type?: unknown; term?: unknown; review?: unknown } | null;
      if (said?.type !== "kb-open-terminal") return;
      if (typeof said.term !== "string") return void nav.current(said.review === true ? REVIEW_PATH : buildHubUrl());
      askFocus(said.term);
      openTerminal(nav.current, said.term);
    };
    worker.addEventListener("message", onMessage);
    return () => worker.removeEventListener("message", onMessage);
  }, [admitted]);

  return null;
}
