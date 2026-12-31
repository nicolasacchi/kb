// KNOWACT — the "Remember" composer of the Knowledge tab. Saves one memory
// through the same route as `kb remember`, scoped to the terminal's project,
// and states where it will land before the operator presses Save. The unsent
// text waits in `drafts.ts`. No terminal bytes, no confirm dialog.

import { useId, useMemo, useState, type FormEvent, type KeyboardEvent, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useKbs } from "../../../hooks/useKbs";
import { toast } from "../../../lib/toast";
import { useDraft, useSending } from "../../drafts";
import { useTermRail } from "../context";
import { useTermProject } from "../../useTermProject";
import {
  SUMMARY_MAX,
  rememberBody,
  rememberToKb,
  resolveProjectSlug,
  resolveRememberTarget,
  isPlainGlobal,
} from "./knowledgeWrite";

const KBS_KEY = ["kbs"] as const;

export function RememberLane({ sid: boundSid }: { sid: string | undefined }): ReactElement {
  const qc = useQueryClient();
  // `cwd` and `presumed` arrive with the rail binding. A presumed sid is the
  // server's cwd-hint GUESS: it must never be written into a permanent memory
  // nor drive a lookup, so a presumed terminal is treated as unbound (cwd
  // already supplies the project).
  const { termId, cwd, presumed } = useTermRail();
  const sid = presumed ? undefined : boundSid;
  const tp = useTermProject();
  const kbsQ = useKbs();
  const [ackGlobal, setAckGlobal] = useState(false);
  const [text, setText] = useDraft(termId, "remember");
  const [summary, setSummary] = useDraft(termId, "remember-summary");
  const [busy, setBusy] = useSending(termId, "remember");
  const uid = useId();

  // Any answer other than a kb list is "not usable yet" (never a throw).
  const kbs = Array.isArray(kbsQ.data) ? kbsQ.data : null;
  // The project: as the server names it by the folder, else the bound session's slug when verified,
  // else the terminal's own cwd (never the guessed session). A capture-pending or unbound terminal therefore works from cwd alone.
  const projectHint = tp.project ?? cwd;
  // A bound session whose card/detail is still loading may name a different project than the cwd
  // folder (a worktree): hold the form until it answers, cwd or not.
  const awaitingProject = tp.loading && !tp.project;
  // The server and a captured, verified session name the project from the repo; anything else is the folder name.
  const fromFolder = !tp.named && !(tp.state === "captured" && !tp.presumed && tp.project !== null);
  const target = useMemo(() => {
    if (!kbs) return null;
    const p = resolveProjectSlug({ cwd: projectHint, kbs });
    if (p.kind === "unknown") return { kind: "none" as const, reason: p.reason };
    return resolveRememberTarget(kbs, p.slug);
  }, [kbs, projectHint]);

  const valid = text.trim() !== "" && summary.trim() !== "";
  // A plain global memory can reach other projects too; the slug comes from
  // the cwd's folder name (not the git main root), so make that an explicit act.
  const plainGlobal = target?.kind === "ok" && isPlainGlobal(target);
  const canSave = valid && !busy && target?.kind === "ok" && (!plainGlobal || ackGlobal);

  const save = async (): Promise<void> => {
    if (!canSave || target?.kind !== "ok") return;
    setBusy(true);
    try {
      await rememberToKb(target.kb, rememberBody({ text, summary, sid, target }));
      setText((now) => (now === text ? "" : now));
      setSummary((now) => (now === summary ? "" : now));
      setAckGlobal(false);
      toast.ok("Memory saved");
    } catch (e) {
      toast.err(e instanceof Error ? e.message : "Could not save the memory");
    } finally {
      setBusy(false);
    }
  };
  const onSubmit = (e: FormEvent): void => {
    e.preventDefault();
    void save();
  };
  const onTextKey = (e: KeyboardEvent<HTMLTextAreaElement>): void => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void save();
    }
  };

  // Quiet text states, never a StateCard: a failed target list is not a red error in this tab.
  let state: ReactElement | null = null;
  if (kbsQ.isError) {
    state = (
      <div data-testid="kn-state-remember-error" className="kb-knowrail__state">
        <p className="kb-knowrail__fresh">Memory targets are unavailable</p>
        <button
          type="button"
          className="kb-knowrail__btn"
          data-testid="kn-remember-reload"
          onClick={() => void qc.invalidateQueries({ queryKey: KBS_KEY })}
        >
          Reload targets
        </button>
      </div>
    );
  } else if (kbsQ.isPending || awaitingProject) {
    state = (
      <div data-testid="kn-state-remember-loading" className="kb-knowrail__state">
        <p className="kb-knowrail__fresh">Loading targets</p>
      </div>
    );
  } else if (!kbs) {
    state = (
      <div data-testid="kn-state-remember-error" className="kb-knowrail__state">
        <p className="kb-knowrail__fresh">Memory targets are unavailable</p>
      </div>
    );
  }

  return (
    <section className="kb-knowrail__lane" data-testid="kn-lane-remember" aria-label="Remember">
      <h3 className="kb-knowrail__h">Remember</h3>
      <p className="kb-knowrail__fresh" data-testid="kn-fresh-remember">
        Saves a new memory · POST artifacts
      </p>
      {state ?? (
        <form className="kb-knowrail__form" onSubmit={onSubmit} data-testid="kn-remember-form">
          <p
            className="kb-knowrail__target"
            data-testid="kn-remember-target"
            data-state={target?.kind === "ok" ? "ok" : "none"}
          >
            {target?.kind === "ok" ? target.caption : (target?.reason ?? "")}
          </p>
          {target?.kind === "ok" && fromFolder ? (
            <p className="kb-knowrail__fresh" data-testid="kn-remember-source">
              Project taken from the folder name
            </p>
          ) : null}
          <p className="kb-knowrail__fresh" data-testid="kn-remember-session">
            {sid ? "Linked to this session" : "Not linked to a session"}
          </p>
          <label className="kb-knowrail__label" htmlFor={`${uid}-text`}>
            Memory
          </label>
          <textarea
            id={`${uid}-text`}
            className="kb-knowrail__input kb-knowrail__textarea"
            data-testid="kn-remember-text"
            rows={4}
            placeholder="What should be remembered"
            value={text}
            disabled={target?.kind !== "ok"}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={onTextKey}
          />
          <label className="kb-knowrail__label" htmlFor={`${uid}-summary`}>
            One-line summary (required)
          </label>
          <input
            id={`${uid}-summary`}
            type="text"
            className="kb-knowrail__input"
            data-testid="kn-remember-summary"
            maxLength={SUMMARY_MAX}
            placeholder="Shown in recall results"
            value={summary}
            disabled={target?.kind !== "ok"}
            onChange={(e) => setSummary(e.target.value)}
          />
          {plainGlobal ? (
            <label className="kb-knowrail__label" data-testid="kn-remember-global-ack-label">
              <input
                type="checkbox"
                data-testid="kn-remember-global-ack"
                checked={ackGlobal}
                onChange={(e) => setAckGlobal(e.target.checked)}
              />{" "}
              Save it as a shared memory. Other projects get it when a question names this one
            </label>
          ) : null}
          <div className="kb-knowrail__tools">
            <button type="submit" className="kb-knowrail__btn" data-testid="kn-remember-save" disabled={!canSave}>
              {busy ? "Saving" : "Save memory"}
            </button>
          </div>
        </form>
      )}
    </section>
  );
}
