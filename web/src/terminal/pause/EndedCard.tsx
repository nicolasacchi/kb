// BPH-S3 — the card the terminal page shows for a terminal that is no longer running: paused to free
// memory, stopped by the out-of-memory killer, or exited. It REPLACES the dead pane and the old
// "Session ended" overlay (the blank-page class: a page must always say what happened and what to do).
//
// What it says comes from the row's `ended` fact (reason, by, freed, idle, dirty, forced) and, for the
// session's own words, the session card (`summary.title`, `outcome.last_assistant_text`; the daemon
// stores neither in the pause ledger). Every line is data rendered as text. Resume is idempotent and
// lands on the SAME URL: the row's refetch drops `ended` and the page swaps the card for the terminal.
// The Conversation stays readable (capture wins); the pane itself is simply not mounted.

import { useEffect, useRef, useState, type ReactElement } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useQueryClient } from "@tanstack/react-query";
import { ResumeError } from "../../api/pause";
import { killTerm, launchTerm, type TermRow } from "../../api/terms";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { openTerms } from "../../components/ContinueInTerminal";
import { useSessionCard } from "../../hooks/useSessionCard";
import { isLaunchHarness, launchBody } from "../../lib/termLaunch";
import { toast } from "../../lib/toast";
import { afterStart } from "../groups/groupMoves";
import { resumeRefusal } from "../hub/launchResume";
import { buildHubUrl } from "../hub/termHub";
import { withLook } from "../liveLook";
import { formatBytes, formatIdle, formatWhen, pauseCopy } from "./pauseCopy";
import { canResume, canStartFresh, endedKind, exitText, type EndedKind } from "./pauseModel";
import { useTerms } from "../useTerms";
import { ReopenHere, useReopenHere } from "../restart/ReopenHere";
import { resumeFailureText, runResume, useTermMemory } from "./usePause";
import "./pause.css";

/** One line, bounded, for a quoted fragment of the session's own words. */
export function oneLine(text: string | undefined | null, max = 140): string {
  if (typeof text !== "string") return "";
  const flat = text.replace(/\s+/g, " ").trim();
  const chars = Array.from(flat);
  return chars.length <= max ? flat : `${chars.slice(0, max - 1).join("")}…`;
}

/** The sentence that says why this terminal is not running, from the `ended` fact alone. */
export function reasonText(term: Pick<TermRow, "ended">): string {
  const e = term.ended;
  if (e === undefined) return "";
  switch (e.reason) {
    case "paused_memory":
      return pauseCopy.reasonPolicy(formatIdle(e.idle_secs), formatBytes(e.freed_bytes_est));
    case "paused_manual":
      return pauseCopy.reasonManual(formatBytes(e.freed_bytes_est));
    case "oom_kill":
      return pauseCopy.reasonKilled(formatBytes(e.memory?.peak_bytes ?? e.memory?.anon_bytes));
    case "host_restart":
      return pauseCopy.reasonRestarted(formatWhen(e.at_unix, Date.now()));
    case "signal":
      return pauseCopy.reasonExited("was stopped by a signal");
    case "failed":
      return pauseCopy.reasonExited("failed");
    default:
      return pauseCopy.reasonExited(exitText(e.exit_status));
  }
}

export interface EndedCardProps {
  term: TermRow;
  /** The name the hub shows for this terminal (label, else title, else project). */
  name: string;
  /** The terminal's verified session id, when it has one (the Conversation link and the session card). */
  sessionId: string | null;
  /** Leave for the hub ("Resume later", or "Back to terminals" when no Resume is offered). */
  hubHref?: string;
  /** After a Remove: where to go. */
  onRemoved: () => void;
}

export function EndedCard({ term, name, sessionId, hubHref = buildHubUrl({}), onRemoved }: EndedCardProps): ReactElement | null {
  const e = term.ended;
  const kind: EndedKind | null = endedKind(term);
  const qc = useQueryClient();
  const navigate = useNavigate();
  const confirm = useConfirmOptional();
  const { mem } = useTermMemory();
  const sid = sessionId ?? e?.resume.resume_sid ?? null;
  const { card } = useSessionCard(sid ?? "", { enabled: sid !== null });
  const { terms } = useTerms();
  const openIn = sid === null ? undefined : openTerms(terms).get(sid);
  const restart = useReopenHere(term.id);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<ResumeError | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  if (e === undefined || kind === null) return null;

  const tight = mem?.state === "tight";
  // One rule everywhere: Resume whenever the daemon says it is available, except after a plain exit (and never
  // while the holder is not answering). A signal, a failure or an unknown end reads "Ended" and still resumes.
  const offerResume = canResume(term);
  const first = oneLine(card?.summary.title);
  const last = oneLine(card?.outcome.last_assistant_text);
  const where = [term.harness ?? "", name, term.cwd ?? ""].filter((p) => p !== "").join(" · ");
  const harness = term.harness ?? "";
  const freshCwd = e.resume.cwd !== null && e.resume.cwd !== "" ? e.resume.cwd : (term.cwd ?? "");
  const freshOk = freshCwd !== "" && harness !== "" && (failure === null ? canStartFresh(term) : failure.kind !== "cwd_missing");

  // When Resume is not offered or was refused, its session still goes on in a new terminal: the launcher asks
  // for whatever is missing, the session itself included. A shell has none; one not answering may be running.
  // One that runs somewhere else is not started a second time: the card says so, and its page is the link below.
  const runs = (failure?.reason ?? (offerResume ? null : e.resume.unavailable)) === "already_open";
  let goesOn: { to: string; label: string } | null = null;
  if (term.unresponsive !== true && (!offerResume || failure !== null)) {
    if (openIn !== undefined && openIn !== term.id) goesOn = { to: buildHubUrl({ id: openIn }), label: pauseCopy.openItsTerminal };
    else if (runs) goesOn = null;
    else if (sid !== null && resumeRefusal({ session_id: sid }) === null)
      goesOn = { to: buildHubUrl({ launch: true, resume: sid }), label: pauseCopy.continueElsewhere };
    else if (harness === "" || isLaunchHarness(harness)) goesOn = { to: buildHubUrl({ launch: true, past: true }), label: pauseCopy.chooseSession };
  }

  const resume = async (): Promise<void> => {
    if (busy) return;
    setBusy(true);
    setFailure(null);
    const r = await runResume(qc, term.id);
    if (!alive.current) return;
    setBusy(false);
    if (r !== null && !r.ok) setFailure(r.error);
    else if (r !== null && r.ok && r.advisory !== null) toast.info(pauseCopy.tightCaption);
  };

  const remove = async (): Promise<void> => {
    if (confirm === null || busy) return;
    const ok = await confirm({ title: kind === "paused" ? pauseCopy.removeTitle : pauseCopy.removeTitleEnded, body: pauseCopy.removeBody, confirmLabel: pauseCopy.removeConfirm });
    if (!ok) return;
    try {
      await killTerm(term.id);
      void qc.invalidateQueries({ queryKey: ["terms"] });
      onRemoved();
    } catch (err) {
      toast.err(`Could not remove: ${err instanceof Error ? err.message : String(err)}`);
    }
  };

  const startFresh = async (): Promise<void> => {
    if (busy || harness === "" || freshCwd === "") return;
    setBusy(true);
    try {
      const body = launchBody(harness, freshCwd);
      if (term.group !== undefined) body.group = term.group;
      if (term.order_fixed !== undefined) body.place_of = term.id;
      const r = await launchTerm(withLook(body));
      afterStart(r.id, body.group, r);
      void qc.invalidateQueries({ queryKey: ["terms"] });
      navigate(buildHubUrl({ id: r.id }), { state: { launched: { id: r.id, harness } } });
    } catch (err) {
      if (alive.current) toast.err(`Could not start: ${err instanceof Error ? err.message : String(err)}`);
    } finally {
      if (alive.current) setBusy(false);
    }
  };

  const titleId = `kb-pausecard-${term.id}`;
  const hint = !offerResume && e.resume.available === false && e.resume.unavailable !== null ? pauseCopy.couldNotResume(pauseCopy.unavailable(e.resume.unavailable)) : null;
  return (
    <section className={`kb-pausecard kb-pausecard--${kind}`} data-testid="pause-card" data-kind={kind} data-reason={e.reason} aria-labelledby={titleId}>
      <div className="kb-pausecard__announce" role="status" aria-live="polite" data-testid="pause-card-announce">
        {offerResume && kind === "ended"
          ? pauseCopy.announceEndedResumable
          : offerResume && kind === "restarted"
            ? pauseCopy.announceRestartedResumable
            : pauseCopy.announce[kind]}
      </div>
      <div className="kb-pausecard__icon" aria-hidden="true">
        {kind === "paused" ? <Icon.Pause /> : kind === "restarted" ? <Icon.Refresh /> : e.reason === "exited" ? <Icon.Stop /> : <Icon.Warn />}
      </div>
      <h2 className="kb-pausecard__title" id={titleId}>
        {pauseCopy.cardTitle[kind]}
      </h2>
      <p className="kb-pausecard__name" data-testid="pause-card-name">
        {where}
      </p>
      {term.group_name !== undefined ? (
        <p className="kb-pausecard__name" data-testid="pause-card-group">
          Group: <bdi>{term.group_name}</bdi>
        </p>
      ) : null}
      {first !== "" ? (
        <p className="kb-pausecard__quote" data-testid="pause-card-first">
          {pauseCopy.yourLastMessage(first)}
        </p>
      ) : null}
      {last !== "" ? (
        <p className="kb-pausecard__quote" data-testid="pause-card-last">
          {pauseCopy.lastLine(last)}
        </p>
      ) : null}
      <p className="kb-pausecard__reason" data-testid="pause-card-reason">
        {reasonText(term)}
      </p>
      {e.dirty_cwd === true ? (
        <p className="kb-pausecard__caveat" data-testid="pause-card-dirty">
          {pauseCopy.dirtyCwd(term.cwd ?? e.resume.cwd ?? "")}
        </p>
      ) : null}
      {e.forced === true ? (
        <p className="kb-pausecard__caveat" data-testid="pause-card-forced">
          {pauseCopy.notClean}
        </p>
      ) : null}
      {failure !== null ? (
        <p className="kb-pausecard__failure" role="alert" data-testid="pause-card-failure" data-kind={failure.kind}>
          {resumeFailureText(failure)}
        </p>
      ) : hint !== null ? (
        <p className="kb-pausecard__failure" data-testid="pause-card-hint">
          {hint}
        </p>
      ) : null}
      {offerResume && tight ? (
        <p className="kb-pausecard__tight" data-testid="pause-card-tight">
          {pauseCopy.tightCaption}
        </p>
      ) : null}
      <div className="kb-pausecard__actions">
        {offerResume && restart !== null ? (
          <ReopenHere {...restart} />
        ) : offerResume ? (
          <button type="button" className="kb-pausecard__primary" data-testid="pause-card-resume" disabled={busy} onClick={() => void resume()}>
            <Icon.Play aria-hidden="true" width={14} height={14} />
            <span>{busy ? pauseCopy.resuming : tight ? pauseCopy.resumeAnyway : pauseCopy.resume}</span>
          </button>
        ) : null}
        {goesOn !== null ? (
          <Link className={offerResume ? "kb-pausecard__btn" : "kb-pausecard__primary"} data-testid="pause-card-goes-on" to={goesOn.to}>
            {goesOn.label}
          </Link>
        ) : null}
        {freshOk ? (
          <button type="button" className="kb-pausecard__btn" data-testid="pause-card-fresh" disabled={busy} onClick={() => void startFresh()}>
            {pauseCopy.startFresh}
          </button>
        ) : null}
        <Link className="kb-pausecard__btn" data-testid="pause-card-later" to={hubHref}>
          {offerResume ? pauseCopy.resumeLater : pauseCopy.backToTerminals}
        </Link>
        {confirm !== null && term.unresponsive !== true ? (
          <button type="button" className="kb-pausecard__btn" data-testid="pause-card-remove" disabled={busy} onClick={() => void remove()}>
            {pauseCopy.remove}
          </button>
        ) : null}
      </div>
      {sid !== null ? (
        <p className="kb-pausecard__read">
          <Link data-testid="pause-card-conversation" to={`/sessions/${encodeURIComponent(sid)}`}>
            {pauseCopy.readConversation}
          </Link>
        </p>
      ) : null}
    </section>
  );
}
