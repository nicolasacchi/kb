// HUBLAUNCH — the kb-term launcher: a modal on desktop, a Sheet on phone.
//
// Its parts: the saved launches (terminal/launches/), a cwd combobox fed only
// by data the SPA already holds, harness chips, a Resume tab over the existing
// kb sessions list, and a MANDATORY confirm view that shows the exact cwd +
// harness (+ the session being resumed) before the single `POST /api/terms`.
// Nothing is launched before the Launch click: not on open, not on a prefill
// load, not on a tab change, and Enter in the cwd field only moves to the
// confirm view. A saved launch was confirmed when it was saved, and its row
// shows what it starts: a click on it launches, through the same request.
//
// `prefill` is exactly `{ resumeSid }`. Harness and cwd are then derived from
// the FETCHED session row, never from a caller-supplied string. Every session can
// be gone on with: the resume form asks for the tool when it can go on in more
// than one, and for a folder when its own is not there any more. The confirm is
// a second view of this same dialog (no `window.confirm`, no second
// ConfirmModal), so the single confirm host rule (#32) stays intact. Server
// state is TanStack Query with finite staleTime and no bridge entry (#23).

import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
} from "react";
import { useQuery } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { useKeyboardInset, useKeyboardOpen } from "@kb/ui/useKeyboardOpen";
import { fetchSessionStrict, fetchSessionsPage } from "../../api/sessions";
import { loadLastTermHarness, loadRecentTermCwds } from "../../api/prefs";
import { usePhonePanel } from "../../hooks/useIsMobile";
import {
  LAUNCH_HARNESSES,
  cwdSuggestions,
  isLaunchHarness,
  launchHarnessLabel,
  pickLaunchHarness,
  resumeHarnesses,
  resumeHow,
  validateCwd,
} from "../../lib/termLaunch";
import type { SessionRow } from "../../api/generated/SessionRow";
import { pressOf, type Press } from "../focusIntent";
import { agentName } from "../harnessCaps";
import type { TermLaunch } from "../launches/launchesApi";
import { LaunchPlanLimit } from "../limits/PlanLimits";
import { SavedLaunchList } from "../launches/SavedLaunchList";
import { SaveLaunch } from "../launches/SaveLaunch";
import {
  isFolderGone,
  launchRefusal,
  launchUnderWay,
  savedIssue,
  savedTarget,
  startTerminal,
  useLaunchUnderWay,
  type LaunchTarget,
} from "../launches/startTerminal";
import { useTermLaunches } from "../launches/useLaunches";
import { isModelName, modelChoices, startsOnModel, usedModels } from "../model/models";
import { LaunchRules } from "../rules/LaunchRules";
import { useTerms } from "../useTerms";
import { TermLimitNote, useAtCap } from "./TermLimitNote";
import { fullscreenGivesUp, useCanLaunchFullscreen } from "./useLaunchRenderers";
import { firstPromptIssue, firstPromptPresent, firstPromptText } from "./firstPrompt";
import {
  groupCwdsByProject,
  isPlainResumeToken,
  resumableRows,
  resumeFolder,
  resumeRefusal,
} from "./launchResume";
import "./LaunchDialog.css";

export type LaunchDialogProps = {
  open: boolean;
  onClose(): void;
  onLaunched(id: string, harness: string): void;
  /// `terminal_admitted` from `GET /api/identity`; false renders nothing.
  admitted: boolean;
  /// The ONLY prefill: a session id. Harness and cwd come from its row.
  prefill?: { resumeSid: string };
  /// Open at the past sessions, to choose one.
  past?: boolean;
};

/// What the resume form reads of a session: a list row or the detail.
type PastSession = Pick<SessionRow, "session_id" | "segment_of" | "harness" | "cwd" | "project_slug" | "display_name">;

function fmtDate(unix: number): string {
  if (!unix) return "";
  return new Date(unix * 1000).toISOString().slice(0, 10);
}

export function LaunchDialog(props: LaunchDialogProps) {
  if (!props.admitted || !props.open) return null;
  return <LaunchBody {...props} />;
}

function LaunchBody({ onClose, onLaunched, prefill, past }: LaunchDialogProps) {
  const phone = usePhonePanel();
  const [tab, setTab] = useState<"new" | "resume">(past === true ? "resume" : "new");
  const [view, setView] = useState<"form" | "confirm">("form");
  const [harness, setHarness] = useState(() => pickLaunchHarness(loadLastTermHarness()));
  // FSR2: the harness's own full-screen renderer. A launch-time choice (never remembered), offered only for a
  // New terminal of a harness this runner reports it for. A tick is for the harness it was set on: another
  // one that is chosen afterwards starts without it, also where the box is not shown.
  const canFullscreen = useCanLaunchFullscreen(harness);
  const [fullscreenFor, setFullscreenFor] = useState<string | null>(null);
  const fullscreen = fullscreenFor === harness;
  // The model a New terminal starts on, for the harness it was typed for; empty: the tool's own choice.
  const [modelFor, setModelFor] = useState<{ harness: string; name: string } | null>(null);
  const model = startsOnModel(harness) && modelFor?.harness === harness ? modelFor.name : "";
  const [cwd, setCwd] = useState("");
  const [touched, setTouched] = useState(false);
  const [picked, setPicked] = useState<PastSession | null>(null);
  // The resume form: what the operator chose instead of the session's own tool and folder.
  const [resumeIn, setResumeIn] = useState<string | null>(null);
  const [resumeCwd, setResumeCwd] = useState<string | null>(null);
  // The folder the runner did not find.
  const [goneCwd, setGoneCwd] = useState<string | null>(null);
  const launching = useLaunchUnderWay();
  const [error, setError] = useState<string | null>(null);
  const [detent, setDetent] = useState<Detent>("full");
  const [search, setSearch] = useState("");
  const [q, setQ] = useState("");
  // HUBPROMPT: component state only. Pasted (never sent) once the terminal is live.
  const [prompt, setPrompt] = useState("");
  // The operator's rules go with the session, unless this launch leaves them out.
  const [withRules, setWithRules] = useState(true);
  const saved = useTermLaunches();
  // The saved launch the form holds, as it was when it was loaded; null when the form is a new one.
  const [editing, setEditing] = useState<TermLaunch | null>(null);
  // 0: the name field of "Save this launch" is closed. Each press of the button starts it anew.
  const [saving, setSaving] = useState(0);
  // The form of that field is on screen and not saved yet: the button saves it then.
  const [naming, setNaming] = useState(false);
  const listId = useId();
  const inflight = useRef<AbortController | null>(null);
  const dlg = useRef<HTMLDialogElement | null>(null);
  const errorRef = useRef<HTMLParagraphElement | null>(null);
  const editingRef = useRef<HTMLParagraphElement | null>(null);
  // Phone: the sheet ends where the visual viewport does while the keyboard is up (LaunchDialog.css). The
  // sheet gets shorter then, so the field being typed in is brought back into view.
  const layerRef = useRef<HTMLDivElement | null>(null);
  useKeyboardInset(layerRef, phone);
  const keyboard = useKeyboardOpen();
  useEffect(() => {
    const field = document.activeElement;
    if (keyboard && layerRef.current?.contains(field)) field?.scrollIntoView?.({ block: "nearest" });
  }, [keyboard]);

  useEffect(() => () => inflight.current?.abort(), []);
  // Edit was pressed in the list above the form: the focus follows into the form.
  const editingId = editing?.id;
  useEffect(() => {
    if (editingId !== undefined) editingRef.current?.focus();
  }, [editingId]);
  // The refusal is said once, in the dialog. In a short window it can lie below the fold: bring it into view.
  useEffect(() => {
    if (error !== null) errorRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [error]);
  useEffect(() => {
    const t = setTimeout(() => setQ(search.trim()), 300);
    return () => clearTimeout(t);
  }, [search]);

  // Suggestions: only data the SPA already holds (sessions list, live terms,
  // the local recent list). There is no directory-listing route.
  const sessionsQ = useQuery({
    queryKey: ["term-launch-sessions"] as const,
    queryFn: ({ signal }) => fetchSessionsPage({ limit: 50 }, signal),
    staleTime: 60_000,
  });
  const { terms } = useTerms();
  const { atCap } = useAtCap();
  const groups = useMemo(() => groupCwdsByProject(sessionsQ.data?.sessions ?? []), [sessionsQ.data]);
  const suggestions = useMemo(
    () =>
      cwdSuggestions(loadRecentTermCwds(), [...groups.map((g) => g.cwd), ...terms.map((t) => t.cwd)]),
    // loadRecentTermCwds is read once per mount of the body on purpose.
    [groups, terms],
  );
  const models = useMemo(() => modelChoices(harness, usedModels(harness), [], sessionsQ.data?.sessions ?? []), [harness, sessionsQ.data]);
  const groupOf = useMemo(() => new Map(groups.map((g) => [g.cwd, g.group])), [groups]);

  const resumeQ = useQuery({
    queryKey: ["term-launch-resume", q] as const,
    queryFn: ({ signal }) => fetchSessionsPage({ q: q || undefined, limit: 20 }, signal),
    staleTime: 30_000,
    enabled: !prefill && tab === "resume",
  });
  const resumeRows = useMemo(() => resumableRows(resumeQ.data?.sessions ?? []), [resumeQ.data]);

  const prefillSid = prefill?.resumeSid;
  const prefillQ = useQuery({
    queryKey: ["term-launch-prefill", prefillSid] as const,
    queryFn: ({ signal }) => fetchSessionStrict(prefillSid as string, signal),
    staleTime: 30_000,
    enabled: prefillSid !== undefined,
    retry: false,
  });

  // The session to go on with; a prefilled one is derived from the fetched row only.
  let resuming: PastSession | null = tab === "resume" ? picked : null;
  let prefillError: string | null = null;
  // A server/network failure is an ERROR with a Retry; only a 404 is "unknown".
  let prefillRetry = false;
  let prefillLoading = false;
  if (prefillSid !== undefined) {
    resuming = null;
    if (prefillQ.isPending) prefillLoading = true;
    else if (prefillQ.isError) {
      prefillError = "Could not load that session.";
      prefillRetry = true;
    }
    else if (!prefillQ.data || prefillQ.data.session_id !== prefillSid) {
      prefillError = "Unknown session: nothing to resume.";
    } else {
      const refusal = resumeRefusal(prefillQ.data);
      if (refusal) prefillError = `Cannot resume: ${refusal}.`;
      else resuming = prefillQ.data;
    }
  }

  // Where a session goes on when nothing else is chosen: in its own tool and its own folder. The folders
  // of the terminals that run are surely there, so they are looked at first for another one.
  const resumeTarget = (r: PastSession, tool: string | null, dir: string | null, gone: string | null): LaunchTarget => {
    const tools = resumeHarnesses(r.harness);
    const usual = !isLaunchHarness(r.harness) && tools.includes(harness) ? harness : tools[0];
    const to = tool !== null && tools.includes(tool) ? tool : usual;
    const known = [...terms.map((t) => t.cwd), ...suggestions];
    return {
      harness: to,
      cwd: (dir ?? resumeFolder(r, known, gone)).trim(),
      // A part of a long session goes on as the whole.
      sid: r.segment_of ?? r.session_id,
      name: r.display_name,
      ...(to === r.harness ? {} : { from: r.harness }),
    };
  };
  const resumeAs = resuming === null ? null : resumeTarget(resuming, resumeIn, resumeCwd, goneCwd);
  const resumeInvalid = resumeAs === null ? null : validateCwd(resumeAs.cwd);

  const cwdTrim = cwd.trim();
  const newInvalid = validateCwd(cwdTrim);
  const modelTrim = model.trim();
  const modelIssue = modelTrim === "" || isModelName(modelTrim) ? null : "A model is one name, without spaces.";
  let target: LaunchTarget | null;
  if (prefillSid !== undefined || tab === "resume") target = resumeInvalid === null ? resumeAs : null;
  else {
    const fs = canFullscreen && fullscreen;
    const on = modelTrim === "" ? {} : { model: modelTrim };
    target =
      newInvalid === null && modelIssue === null
        ? { harness, cwd: cwdTrim, ...(fs ? { renderer: "fullscreen" as const } : {}), ...on }
        : null;
  }

  const abort = () => {
    inflight.current?.abort();
    inflight.current = null;
  };
  const close = () => {
    abort();
    onClose();
  };

  // The cancel listener is bound once; it calls the latest close/onClose.
  const closeRef = useRef(close);
  closeRef.current = close;

  // Desktop: native <dialog> (focus trap, ::backdrop, Esc), like ConfirmModal.
  useEffect(() => {
    if (phone) return;
    const opener = document.activeElement as HTMLElement | null;
    const el = dlg.current;
    if (el && !el.open) {
      if (typeof el.showModal === "function") el.showModal();
      else el.setAttribute("open", "");
    }
    const onCancel = (e: Event) => {
      e.preventDefault();
      closeRef.current();
    };
    el?.addEventListener("cancel", onCancel);
    return () => {
      el?.removeEventListener("cancel", onCancel);
      opener?.focus?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [phone]);

  const review = () => {
    setTouched(true);
    if (!target) return;
    setError(null);
    setSaving(0);
    setNaming(false);
    setView("confirm");
  };

  const back = () => {
    abort();
    setError(null);
    setView("form");
  };

  const promptIssue = firstPromptIssue(prompt);
  const promptSet = firstPromptPresent(prompt);

  const start = (t: LaunchTarget, text: string, press: Press) => {
    setError(null);
    const ctl = new AbortController();
    inflight.current = ctl;
    startTerminal(t, text, press, ctl.signal).then(
      (id) => {
        if (id === null || ctl.signal.aborted) return;
        onLaunched(id, t.harness);
        onClose();
      },
      (e: unknown) => {
        if (ctl.signal.aborted) return;
        if (t.sid !== undefined && isFolderGone(e)) {
          setGoneCwd(t.cwd);
          setResumeCwd(null);
          setView("form");
        } else setError(launchRefusal(e));
      },
    );
  };

  const launch = (e: ReactMouseEvent) => {
    if (launchUnderWay()) return;
    const press = pressOf(e);
    if (promptIssue !== null) return;
    const t = target;
    if (!t || validateCwd(t.cwd) !== null || (t.sid !== undefined && !isPlainResumeToken(t.sid))) {
      setView("form");
      return;
    }
    start(withRules ? t : { ...t, rules: false }, prompt, press);
  };

  const launchSaved = (l: TermLaunch, press: Press) => {
    if (launchUnderWay()) return;
    const issue = savedIssue(l);
    if (issue !== null) setError(issue);
    else start(savedTarget(l), l.prompt ?? "", press);
  };

  const editSaved = (l: TermLaunch) => {
    setEditing(l);
    setTab("new");
    setHarness(pickLaunchHarness(l.harness));
    setCwd(l.cwd);
    setFullscreenFor(l.renderer === "fullscreen" ? l.harness : null);
    setModelFor(l.model === undefined ? null : { harness: l.harness, name: l.model });
    setPrompt(l.prompt ?? "");
    setTouched(false);
    setError(null);
  };

  const stopEditing = () => {
    setEditing(null);
    setCwd("");
    setFullscreenFor(null);
    setModelFor(null);
    setPrompt("");
    setTouched(false);
  };

  const onChipKey = (e: ReactKeyboardEvent<HTMLButtonElement>, id: string, ids: readonly string[], pick: (id: string) => void) => {
    const dir = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (!dir) return;
    e.preventDefault();
    const nx = ids[(ids.indexOf(id) + dir + ids.length) % ids.length];
    pick(nx);
    const group = e.currentTarget.parentElement;
    queueMicrotask(() => group?.querySelector<HTMLElement>(`[data-testid="launch-harness-${nx}"]`)?.focus());
  };

  const switchTab = (next: "new" | "resume") => {
    if (next === "resume" && editing !== null) stopEditing();
    setTab(next);
    setPicked(null);
    setError(null);
  };

  const pickRow = (r: PastSession | null) => {
    setPicked(r);
    setResumeIn(null);
    setResumeCwd(null);
    setGoneCwd(null);
    setTouched(false);
    setError(null);
    setSaving(0);
    setNaming(false);
    // One that lacks a tool or a folder is asked about first.
    const whole = r !== null && isLaunchHarness(r.harness) && !!r.cwd && validateCwd(r.cwd) === null;
    setView(whole ? "confirm" : "form");
  };

  const title = view === "confirm" ? "Confirm launch" : "Start a terminal";

  const confirmView = target && (
    <div className="kb-launch__confirm" data-testid="launch-confirm-view">
      <p className="kb-launch__lead">This starts a process on the daemon&apos;s host. Check it:</p>
      <dl className="kb-launch__facts">
        <div>
          <dt>Directory</dt>
          <dd data-testid="launch-confirm-cwd">
            <span className="kb-launch__sr">Directory: </span>
            <code>{target.cwd}</code>
          </dd>
        </div>
        <div>
          <dt>Harness</dt>
          <dd data-testid="launch-confirm-harness">
            <span className="kb-launch__sr">Harness: </span>
            <code>{launchHarnessLabel(target.harness)}</code>
          </dd>
        </div>
        {target.renderer === "fullscreen" && (
          <div>
            <dt>Renderer</dt>
            <dd data-testid="launch-confirm-renderer">
              <span className="kb-launch__sr">Renderer: </span>
              <code>Full screen</code>
            </dd>
          </div>
        )}
        {target.model !== undefined && (
          <div>
            <dt>Model</dt>
            <dd data-testid="launch-confirm-model">
              <span className="kb-launch__sr">Model: </span>
              <code>{target.model}</code>
            </dd>
          </div>
        )}
        {target.sid !== undefined && (
          <div>
            <dt>Resuming session</dt>
            <dd data-testid="launch-confirm-session">
              <span className="kb-launch__sr">Resuming session: </span>
              <code>
                {target.name} ({target.sid})
              </code>
            </dd>
          </div>
        )}
        {target.from !== undefined && (
          <div>
            <dt>Starts from</dt>
            <dd data-testid="launch-confirm-from">
              <span className="kb-launch__sr">Starts from: </span>
              <code>kb&apos;s copy of the {launchHarnessLabel(target.from)} session</code>
            </dd>
          </div>
        )}
      </dl>
      <LaunchRules harness={target.harness} cwd={target.cwd} on={withRules} onChange={setWithRules} />
      <label className="kb-launch__field">
        <span>First prompt (optional)</span>
        {/* The wrapper draws the same text unseen, and the field takes its height (LaunchDialog.css). */}
        <span className="kb-launch__grow" data-text={prompt}>
          <textarea
            rows={1}
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            data-testid="launch-first-prompt"
            value={prompt}
            aria-invalid={promptIssue !== null}
            onChange={(e) => setPrompt(e.target.value)}
            onKeyDown={(e) => {
              // Enter must never read as "submit" or add a line: one line only.
              if (e.key === "Enter") e.preventDefault();
            }}
          />
        </span>
        <small>Pasted into the terminal when it opens. Not sent: you press Enter.</small>
      </label>
      {promptIssue && (
        <p role="alert" className="kb-launch__err" data-testid="launch-first-prompt-issue">
          {promptIssue}
        </p>
      )}
      {promptSet && promptIssue === null && (
        <p className="kb-launch__lead" data-testid="launch-confirm-prompt">
          First prompt: {firstPromptText(prompt).length} characters
        </p>
      )}
      {error && (
        <p ref={errorRef} role="alert" className="kb-launch__err" data-testid="launch-error">
          {error}
        </p>
      )}
      <TermLimitNote variant="launch" />
      {saving > 0 && target.sid === undefined && promptIssue === null && (
        <SaveLaunch
          key={saving}
          // The renderer as chosen, also while this runner cannot offer it.
          target={fullscreen ? { ...target, renderer: "fullscreen" } : target}
          prompt={prompt}
          formId={`${listId}-save`}
          onSaved={() => setNaming(false)}
          editing={editing}
          onEditing={setEditing}
        />
      )}
      <div className="kb-launch__actions">
        <button type="button" className="kb-launch__btn" data-testid="launch-back" onClick={back}>
          Back
        </button>
        {/* A resumed session is one conversation, not a launch to repeat. */}
        {target.sid === undefined &&
          (naming ? (
            <button
              key="save"
              type="submit"
              form={`${listId}-save`}
              className="kb-launch__btn"
              data-testid="launch-save-go"
              disabled={promptIssue !== null}
            >
              {editing === null ? "Save" : "Save changes"}
            </button>
          ) : (
            <button
              key="save"
              type="button"
              className="kb-launch__btn"
              data-testid="launch-save"
              disabled={promptIssue !== null}
              onClick={(e) => {
                // The same button becomes the one that submits: this press must not be the one that does.
                e.preventDefault();
                setSaving(saving + 1);
                setNaming(true);
              }}
            >
              {editing === null ? "Save this launch" : "Save changes"}
            </button>
          ))}
        <button
          type="button"
          className="kb-launch__btn kb-launch__btn--go"
          data-testid="launch-confirm"
          disabled={launching || promptIssue !== null || atCap}
          onClick={launch}
        >
          {launching ? "Launching…" : "Launch"}
        </button>
      </div>
    </div>
  );

  /** `issue`: what is wrong with it, once it was sent. */
  const cwdField = (value: string, set: (v: string) => void, issue: string | null) => {
    const input = (
      <input
        type="text"
        inputMode="url"
        autoCapitalize="off"
        autoCorrect="off"
        spellCheck={false}
        data-testid="launch-cwd"
        placeholder="/absolute/path"
        list={listId}
        value={value}
        onChange={(e) => set(e.target.value)}
        aria-invalid={touched && issue !== null}
      />
    );
    return (
      <>
        <label className="kb-launch__field">
          <span>Directory</span>
          {phone ? (
            <span className="kb-launch__inputwrap">
              <Icon.Folder className="kb-launch__fieldicon" aria-hidden="true" />
              {input}
            </span>
          ) : (
            input
          )}
          <datalist id={listId}>
            {suggestions.map((c) => (
              <option key={c} value={c} label={groupOf.get(c)} />
            ))}
          </datalist>
        </label>
        {touched && issue && (
          <p role="alert" className="kb-launch__err" data-testid="launch-cwd-error">
            {issue}
          </p>
        )}
      </>
    );
  };

  const harnessField = (label: string, ids: readonly string[], current: string, pick: (id: string) => void) => (
    <div className="kb-launch__field">
      <span id={`${listId}-h`}>{label}</span>
      <div role="radiogroup" aria-labelledby={`${listId}-h`} className="kb-launch__chips">
        {ids.map((id) => (
          <button
            key={id}
            type="button"
            role="radio"
            aria-checked={current === id}
            tabIndex={current === id ? 0 : -1}
            onKeyDown={(e) => onChipKey(e, id, ids, pick)}
            className="kb-launch__chip"
            data-testid={`launch-harness-${id}`}
            onClick={() => pick(id)}
          >
            {launchHarnessLabel(id)}
            {LAUNCH_HARNESSES.some((h) => h.id === id && h.experimental) &&
              (phone ? (
                <Icon.Flame className="kb-launch__flame" role="img" aria-label="experimental" width={12} height={12} />
              ) : (
                <span className="kb-launch__exp"> (experimental)</span>
              ))}
          </button>
        ))}
      </div>
    </div>
  );

  /** The session to go on with: where and in what, both the operator's to change. */
  const resumeView = (
    <form
      className="kb-launch__form"
      data-testid="launch-prefill"
      onSubmit={(e) => {
        e.preventDefault();
        review();
      }}
    >
      {prefillLoading && (
        <div role="status" className="kb-launch__skel" data-testid="launch-prefill-loading">
          Loading session…
        </div>
      )}
      {prefillError && (
        <div role="alert" className="kb-launch__err" data-testid="launch-prefill-error" data-retry={prefillRetry ? "1" : "0"}>
          <p>{prefillError}</p>
          {prefillRetry && (
            <button
              type="button"
              className="kb-launch__btn"
              data-testid="launch-prefill-retry"
              disabled={prefillQ.isFetching}
              onClick={() => void prefillQ.refetch()}
            >
              Retry
            </button>
          )}
        </div>
      )}
      {resuming && resumeAs && (
        <>
          <dl className="kb-launch__facts">
            <div>
              <dt>Resuming</dt>
              <dd>{resumeAs.name}</dd>
            </div>
          </dl>
          {goneCwd !== null && (
            <p role="alert" className="kb-launch__err" data-testid="launch-folder-gone">
              This folder is not there any more: {goneCwd}. Choose where it goes on.
            </p>
          )}
          {cwdField(resumeCwd ?? resumeAs.cwd, setResumeCwd, resumeInvalid)}
          {harnessField("Goes on in", resumeHarnesses(resuming.harness), resumeAs.harness, setResumeIn)}
          <p className="kb-launch__lead" data-testid="launch-resume-how">
            {resumeHow(resuming.harness, resumeAs.harness)}
          </p>
        </>
      )}
      <div className="kb-launch__actions">
        {picked !== null ? (
          <button type="button" className="kb-launch__btn" data-testid="launch-resume-back" onClick={() => pickRow(null)}>
            Back
          </button>
        ) : phone ? null : (
          <button type="button" className="kb-launch__btn" data-testid="launch-cancel" onClick={close}>
            Cancel
          </button>
        )}
        <button
          type="submit"
          className="kb-launch__btn kb-launch__btn--go"
          data-testid="launch-review"
          disabled={resumeAs === null}
        >
          Review launch
        </button>
      </div>
    </form>
  );

  const newForm = (
    <form
      className="kb-launch__form"
      data-testid="launch-new-form"
      onSubmit={(e) => {
        e.preventDefault();
        review();
      }}
    >
      {editing !== null && (
        <p ref={editingRef} tabIndex={-1} className="kb-saved__editing" data-testid="launch-editing">
          <span>
            Editing the saved launch <bdi>{editing.name}</bdi>
          </span>
          <button type="button" className="kb-launch__btn" data-testid="launch-editing-stop" onClick={stopEditing}>
            Stop editing
          </button>
        </p>
      )}
      {cwdField(cwd, setCwd, newInvalid)}
      {harnessField("Harness", LAUNCH_HARNESSES.map((h) => h.id), harness, setHarness)}
      <LaunchPlanLimit harness={harness} />
      {startsOnModel(harness) && (
        <>
          <label className="kb-launch__field">
            <span>Model (optional)</span>
            <input
              type="text"
              autoCapitalize="off"
              autoCorrect="off"
              spellCheck={false}
              data-testid="launch-model"
              placeholder={`${agentName(harness)}'s own choice`}
              list={`${listId}-models`}
              value={model}
              onChange={(e) => setModelFor({ harness, name: e.target.value })}
              aria-invalid={modelIssue !== null}
            />
            <datalist id={`${listId}-models`}>
              {models.map((m) => (
                <option key={m} value={m} />
              ))}
            </datalist>
          </label>
          {modelIssue !== null && (
            <p role="alert" className="kb-launch__err" data-testid="launch-model-issue">
              {modelIssue}
            </p>
          )}
        </>
      )}
      {canFullscreen && (
        <div className="kb-launch__renderer" data-testid="launch-renderer">
          <label className="kb-launch__check">
            <input
              type="checkbox"
              data-testid="launch-fullscreen"
              checked={fullscreen}
              aria-describedby={`${listId}-fs-note`}
              onChange={(e) => setFullscreenFor(e.target.checked ? harness : null)}
            />
            <span>Full screen ({agentName(harness)})</span>
          </label>
          <small id={`${listId}-fs-note`} data-testid="launch-fullscreen-note">
            {fullscreenGivesUp(harness)}
          </small>
        </div>
      )}
      <div className="kb-launch__actions">
        {phone ? null : (
          <button type="button" className="kb-launch__btn" data-testid="launch-cancel" onClick={close}>
            Cancel
          </button>
        )}
        <button type="submit" className="kb-launch__btn kb-launch__btn--go" data-testid="launch-review">
          Review launch
        </button>
      </div>
    </form>
  );

  // The panel is its own element: a form may not carry the tabpanel role.
  const newTab = (
    <div role="tabpanel" id={`${listId}-p-new`} aria-labelledby={`${listId}-tab-new`}>
      {newForm}
    </div>
  );

  const pastSessions = (
    <>
      <input
        type="search"
        className="kb-launch__search"
        data-testid="launch-resume-search"
        aria-label="Search sessions"
        placeholder="Search past sessions"
        value={search}
        onChange={(e) => setSearch(e.target.value)}
      />
      {resumeQ.isPending && <p role="status">Loading sessions…</p>}
      {resumeQ.isError && (
        <p role="alert" className="kb-launch__err">
          Could not search sessions.
        </p>
      )}
      {resumeQ.data && resumeRows.length === 0 && <p className="kb-launch__empty">No resumable sessions.</p>}
      <ul className="kb-launch__rows">
        {resumeRows.map((r) => (
          <li key={r.session_id}>
            <button
              type="button"
              className="kb-launch__row"
              data-testid="launch-resume-row"
              data-sid={r.session_id}
              onClick={() => pickRow(r)}
            >
              <span className="kb-launch__row-title">{r.display_name}</span>
              <span className="kb-launch__row-meta">
                {phone ? <Icon.Clock aria-hidden="true" /> : <Icon.Terminal />} {launchHarnessLabel(r.harness)} · {fmtDate(r.started_at)}
              </span>
              <code className="kb-launch__row-cwd">{r.cwd}</code>
            </button>
          </li>
        ))}
      </ul>
      {phone ? null : (
        <div className="kb-launch__actions">
          <button type="button" className="kb-launch__btn" data-testid="launch-cancel" onClick={close}>
            Cancel
          </button>
        </div>
      )}
    </>
  );

  const resumeTab = (
    <div className="kb-launch__resume" role="tabpanel" id={`${listId}-p-resume`} aria-labelledby={`${listId}-tab-resume`} data-testid="launch-resume-panel">
      {picked !== null ? resumeView : pastSessions}
    </div>
  );

  const body = (
    <div className="kb-launch" data-testid="launch-dialog">
      {view === "confirm" && confirmView ? (
        confirmView
      ) : prefillSid !== undefined ? (
        resumeView
      ) : (
        <>
          {saved.items.length > 0 && (
            <SavedLaunchList
              items={saved.items}
              launching={launching}
              error={error}
              errorRef={errorRef}
              onLaunch={launchSaved}
              onEdit={editSaved}
            />
          )}
          {saved.broken !== null && (
            <p role="alert" className="kb-launch__err" data-testid="launch-saved-broken">
              {saved.broken}
            </p>
          )}
          <div role="tablist" aria-label="Launch mode" className="kb-launch__tabs">
            {(["new", "resume"] as const).map((t) => (
              <button
                key={t}
                type="button"
                role="tab"
                aria-selected={tab === t}
                aria-controls={`${listId}-p-${t}`}
                id={`${listId}-tab-${t}`}
                tabIndex={tab === t ? 0 : -1}
                onKeyDown={(e) => {
                  if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
                    e.preventDefault();
                    const o = t === "new" ? "resume" : "new";
                    switchTab(o);
                    queueMicrotask(() => document.getElementById(`${listId}-tab-${o}`)?.focus());
                  }
                }}
                className="kb-launch__tab"
                data-testid={`launch-tab-${t}`}
                onClick={() => switchTab(t)}
              >
                {t === "new" ? "New" : "Resume"}
              </button>
            ))}
          </div>
          {tab === "new" ? newTab : resumeTab}
        </>
      )}
    </div>
  );

  if (phone) {
    return (
      <div ref={layerRef} className="kb-launch__layer">
        <Sheet
          open
          detent={detent}
          // The form needs the full height: a peek request (drag or Arrow key)
          // snaps back to full, only "closed" dismisses. Never a clipped peek.
          onDetentChange={(d) => {
            if (d === "closed") close();
            else setDetent("full");
          }}
          onClose={close}
          title={title}
          id="kb-launch-sheet"
        >
          {/* PHUIHUB: the one close control (the footer Cancel is not rendered on a phone). */}
          <button type="button" className="kb-launch__x" aria-label="Close" data-testid="launch-close" onClick={close}>
            <Icon.X />
          </button>
          {body}
        </Sheet>
      </div>
    );
  }
  return (
    <dialog ref={dlg} className="kb-launch__modal" aria-labelledby={`${listId}-t`} data-testid="launch-modal">
      <div className="kb-launch__head">
        <h2 id={`${listId}-t`} className="kb-launch__title">
          {title}
        </h2>
        <button type="button" className="kb-launch__x" aria-label="Close" data-testid="launch-close" onClick={close}>
          <Icon.X />
        </button>
      </div>
      {body}
    </dialog>
  );
}
