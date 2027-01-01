// HUBLAUNCH — the kb-term launcher: a modal on desktop, a Sheet on phone.
//
// It opens at the operator's projects (terminal/starts/), with the saved launches
// (terminal/launches/) above them: kb knows from past sessions where a new one
// usually starts and in what. What it does not know is asked: `Change` opens the form,
// and that form is all there is when kb knows no project. `New project` asks for a
// name (starts/NewProject.tsx): the host makes the folder, then the session starts in it.
// `From a repository` asks for an address (fromrepo/): the host fetches it into a new
// folder and starts the session, also when this dialog is closed by then.
//
// One press on a row that shows what it starts is the operator's word for it: a
// saved launch, a project, `Go on`, and `Start` in the form that `Change` filled
// in. What was typed anew is checked first: the confirm view shows the exact cwd +
// harness (+ the session being resumed) before the single `POST /api/terms`.
// Nothing else launches: not opening the dialog, not a prefill, not a change of
// view, not Enter in a text field, which only moves to the confirm view. What does
// not count as a press is in launches/rowGuards.ts and pressGuards.ts.
//
// `prefill` is exactly `{ resumeSid, anyway }`. Harness and cwd are then derived from
// the FETCHED session row, never from a caller-supplied string. `first` names a
// terminal or a project, never a folder: its row is looked up here. Every session
// can be gone on with: the resume form asks for the tool when it can go on in more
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
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { useKeyboardInset, useKeyboardOpen } from "@kb/ui/useKeyboardOpen";
import { fetchSessionStrict, fetchSessionsPage } from "../../api/sessions";
import {
  forgetGoneTermCwd,
  loadGoneTermCwds,
  loadLastTermHarness,
  loadMadeProjects,
  loadRecentTermCwds,
  loadTermFullscreen,
  saveGoneTermCwd,
  saveLastTermHarness,
  saveMadeProject,
  saveNewProjectPlace,
  saveRecentTermCwd,
} from "../../api/prefs";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { useNowTick } from "../../hooks/useNowTick";
import { toast } from "../../lib/toast";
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
import { askFocus, pressOf, type Press } from "../focusIntent";
import type { TermClone } from "../fromrepo/clonesApi";
import { CloneCard } from "../fromrepo/CloneCard";
import { noQuestion, repoRefusal, wantedPart } from "../fromrepo/cloneWords";
import { FromRepoForm, LATEST } from "../fromrepo/FromRepoForm";
import { putClone, useClones } from "../fromrepo/useClones";
import { useFromRepo } from "../fromrepo/useFromRepo";
import { agentName } from "../harnessCaps";
import type { TermLaunch } from "../launches/launchesApi";
import { withLook } from "../liveLook";
import { LaunchPlanLimit } from "../limits/PlanLimits";
import { SavedLaunchList } from "../launches/SavedLaunchList";
import { SaveLaunch } from "../launches/SaveLaunch";
import { useSettledClick } from "../launches/rowGuards";
import {
  isFolderGone,
  launchRefusal,
  launchUnderWay,
  savedIssue,
  savedTarget,
  startTerminal,
  useLaunchUnderWay,
  whileUnderWay,
  type LaunchTarget,
} from "../launches/startTerminal";
import { useTermLaunches } from "../launches/useLaunches";
import { isModelName, modelChoices, startsOnModel, usedModels } from "../model/models";
import { groupOfSession } from "../groups/groupPlace";
import { useGroups } from "../groups/useGroups";
import { copyRefusal, MAKING, MAKING_LONG, withNote, worksIn } from "../owncopy/ownCopy";
import { copyLine, OwnCopyTick } from "../owncopy/OwnCopyTick";
import { useOwnCopy } from "../owncopy/useOwnCopy";
import { joinsWindow, sessionPlaceQuery } from "../groups/windowGroup";
import { ignoreHeldPress } from "../pressGuards";
import { LaunchRules } from "../rules/LaunchRules";
import { folderRefusal, makeFolder, placeRefused, type TermFolder } from "../starts/foldersApi";
import { splitFolder, usualPlace } from "../starts/newFolder";
import { FolderNote, NewProjectForm, useNewProject } from "../starts/NewProject";
import type { TermStartLast, TermStarts } from "../starts/startsApi";
import { StartsFoot, StartsView } from "../starts/StartsView";
import {
  doorProject,
  goOnTarget,
  rowKey,
  startRows,
  startTarget,
  usualModel,
  type StartProject,
  type StartRow,
  type StartsDoor,
} from "../starts/startsModel";
import { useTermStarts } from "../starts/useTermStarts";
import { useTerms } from "../useTerms";
import { TermLimitNote, useAtCap } from "./TermLimitNote";
import { fullscreenGivesUp, useCanLaunchFullscreen, useFullscreenHarnesses } from "./useLaunchRenderers";
import { firstPromptIssue, firstPromptPresent, firstPromptText } from "./firstPrompt";
import { SECOND_COPY, stillRuns, type BusyPlace } from "./elsewhere";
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
  /// The ONLY prefill: a session id. Harness and cwd come from its row. `anyway`: it runs, and a second copy was
  /// asked for on its page.
  prefill?: { resumeSid: string; anyway?: boolean };
  /// Open at the past sessions, to choose one.
  past?: boolean;
  /// Whose New session button was pressed: its project comes first.
  first?: StartsDoor;
  /// Where the sessions run that run in no terminal of their own.
  busy?: ReadonlyMap<string, BusyPlace>;
  /// The id of the named group whose heading asked for a new session: it starts there.
  group?: string;
  /// The id of the named group that the window is about: what is started joins it, and so does a session that goes on
  /// when it never had a place.
  joins?: string;
};

/// `start`: the projects, or the form when there are none. `all`: every project. `change`: the form as a row filled it
/// in. `new`: the name of a new project. `repo`: the address of the repository it comes from. `path`: the form for a folder that is there. `past`: the older sessions.
type Page = "start" | "all" | "change" | "new" | "repo" | "path" | "past";

/// Where the focus goes once the view it is for is there. `row`: the one of that project.
type Want = { sel: string; row?: string };
const FIRST_START: Want = { sel: "[data-start], [data-saved]" };
const byId = (id: string, row?: string): Want => ({ sel: `[data-testid="${id}"]`, ...(row === undefined ? {} : { row }) });

/// What the dialog holds from its first answer until it closes, so that no row moves under a finger.
interface Held {
  answer: TermStarts;
  door: StartProject | null;
  saved: readonly TermLaunch[];
}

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

function LaunchBody({ onClose, onLaunched, prefill, past, first, busy, group, joins }: LaunchDialogProps) {
  const phone = usePhonePanel();
  const [page, setPage] = useState<Page>(past === true ? "past" : "start");
  // The view that Back leads to: a row can be changed from the full list too.
  const [backTo, setBackTo] = useState<"start" | "all">("start");
  // The project whose row led to the form, for the focus on the way back.
  const [rowId, setRowId] = useState("");
  const want = useRef<Want | null>(null);
  const [view, setView] = useState<"form" | "confirm">("form");
  const [harness, setHarness] = useState(() => pickLaunchHarness(loadLastTermHarness()));
  // FSR2: the harness's own full-screen renderer. A launch-time choice, offered only for a New
  // terminal of a harness this runner reports it for; the projects' rows take the last one (startsModel.ts). A tick is for the harness it was set on: another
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
  // Going on was pressed on a project's row: Back leads there, not to the older sessions.
  const [wentOn, setWentOn] = useState(false);
  // The folder the runner did not find, for the session to go on with.
  const [goneCwd, setGoneCwd] = useState<string | null>(null);
  // The same for a new session, and every folder this browser found gone.
  const [goneStart, setGoneStart] = useState<{ cwd: string; harness: string } | null>(null);
  const [goneCwds, setGoneCwds] = useState(loadGoneTermCwds);
  const [made] = useState(loadMadeProjects);
  const [query, setQuery] = useState("");
  // A folder was typed in the form that stands in for the projects.
  const [typed, setTyped] = useState(false);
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
  const rootRef = useRef<HTMLDivElement | null>(null);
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
  const { terms, isLoading: termsLoading, isError: termsError } = useTerms();
  // An empty list that comes from a read that failed says nothing.
  const termsKnown = !termsLoading && !(termsError && terms.length === 0);
  // The named groups, where the daemon has any: one line, filled in for a heading's or a terminal's own New session.
  const qc = useQueryClient();
  const { open: openGroups, pending: groupsPending } = useGroups();
  const [groupPick, setGroupPick] = useState<string | undefined>(group);
  const [groupDoor] = useState(first);
  const doorGroup = groupDoor !== undefined && "term" in groupDoor ? terms.find((t) => t.id === groupDoor.term)?.group : undefined;
  const openGroup = (id: string | undefined) => openGroups.find((g) => g.id === id);
  /** Where a new one starts, until a group is chosen here. */
  const newIn = joins ?? doorGroup;
  /** Where `t` starts. A session that goes on stays where it is unless a group was chosen here, or it has no place. */
  const groupFor = (t: LaunchTarget) => openGroup(groupPick ?? (t.sid === undefined ? newIn : qc.getQueryData(sessionPlaceQuery(t.sid).queryKey) === null ? joins : undefined));
  const { atCap } = useAtCap();
  const groups = useMemo(() => groupCwdsByProject(sessionsQ.data?.sessions ?? []), [sessionsQ.data]);
  const suggestions = useMemo(
    () =>
      cwdSuggestions(loadRecentTermCwds(), [...groups.map((g) => g.cwd), ...terms.map((t) => t.cwd)]),
    // loadRecentTermCwds is read once per mount of the body on purpose.
    [groups, terms],
  );

  const starts = useTermStarts();
  const now = useNowTick();
  const canFullscreenList = useFullscreenHarnesses();
  const [fullscreenMemory] = useState(loadTermFullscreen);
  const [door] = useState(first);
  const [held, setHeld] = useState<Held | null>(null);
  // The project of a terminal is looked up in the list of terminals, and the saved launches stand above the projects
  // and hide those they start just the same: wait for both, or rows would move later. A form being filled in stays.
  const needed = starts.data !== undefined && starts.data.projects.length > 0 && ((door !== undefined && termsLoading) || saved.loading);
  // In a group's window nothing starts before it is known where it goes.
  const joining = joins !== undefined && groupsPending;
  const waiting = held === null && !typed && (starts.loading || needed || joining);
  if (held === null && starts.data !== undefined && !waiting) {
    setHeld({ answer: starts.data, door: doorProject(door, starts.data, terms), saved: saved.items });
  }
  const latest = starts.data;
  const rows = useMemo(
    () =>
      held === null
        ? null
        : startRows({
            answer: held.answer,
            latest: latest ?? held.answer,
            door: held.door,
            terms,
            termsKnown,
            saved: held.saved,
            made,
            gone: goneCwds,
            canFullscreen: canFullscreenList,
            fullscreen: fullscreenMemory,
            nowMs: now,
          }),
    [held, latest, terms, termsKnown, made, goneCwds, canFullscreenList, fullscreenMemory, now],
  );
  const usual = useMemo(() => usualPlace(latest?.projects ?? []), [latest]);
  const fresh = useNewProject(usual);
  const repo = useFromRepo(page === "repo", usual);
  // The repository that is fetched since the last press here, as it was then and as it is now.
  const [begun, setBegun] = useState<TermClone | null>(null);
  const clones = useClones(begun !== null);
  const clone = begun === null ? null : (clones?.find((c) => c.key === begun.key) ?? begun);
  const clonePress = useRef<Press | null>(null);
  // The projects do not push away a form that is being filled in: it was offered while there were none.
  const offered = rows !== null && rows.all.length > 0 && editing === null && !typed ? rows : null;
  const shownRows = offered !== null && (page === "start" || page === "all") ? offered : null;
  const listed: StartRow[] = [];
  if (shownRows !== null && page === "all") listed.push(...shownRows.all);
  else if (shownRows !== null) listed.push(...(shownRows.door === null ? [] : [shownRows.door]), ...shownRows.short);
  // A separate copy is offered where the form is for one new session: not for a saved launch.
  const formPage = page === "change" || page === "path" || (page === "start" && shownRows === null);
  const own = useOwnCopy(formPage && editing === null && prefill === undefined && validateCwd(cwd.trim()) === null ? cwd.trim() : "");
  // The line of the groups stands above the rows: when it comes, they have moved.
  const counts = useSettledClick([{ id: fresh.done === null ? page : `${page} ${fresh.done.path}` }, { id: openGroups.length > 0 ? "groups" : "" }, { id: own.offered ? "copy" : "" }, ...listed.map((r) => ({ id: rowKey(r) }))]);

  const usually = usualModel(starts.data, harness);
  const models = useMemo(() => modelChoices(harness, usedModels(harness), [], sessionsQ.data?.sessions ?? []), [harness, sessionsQ.data]);
  const groupOf = useMemo(() => new Map(groups.map((g) => [g.cwd, g.group])), [groups]);

  const resumeQ = useQuery({
    queryKey: ["term-launch-resume", q] as const,
    queryFn: ({ signal }) => fetchSessionsPage({ q: q || undefined, limit: 20 }, signal),
    staleTime: 30_000,
    enabled: !prefill && page === "past",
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
  let resuming: PastSession | null = page === "past" ? picked : null;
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
      ...(prefill?.anyway === true ? { secondCopy: true as const } : {}),
    };
  };
  const resumeAs = resuming === null ? null : resumeTarget(resuming, resumeIn, resumeCwd, goneCwd);
  // Another tool starts a session of its own from it: that is no second copy.
  const runsIn = resuming === null || resumeAs?.from !== undefined ? undefined : busy?.get(resuming.segment_of ?? resuming.session_id);
  const runsLine =
    runsIn === undefined
      ? null
      : prefill?.anyway !== true
        ? stillRuns(runsIn)
        : `${runsIn === "outside" ? "It runs outside kb now." : "It runs in one of your terminals now."} ${SECOND_COPY}`;
  const resumeInvalid = resumeAs === null ? null : validateCwd(resumeAs.cwd);

  const cwdTrim = cwd.trim();
  const newInvalid = validateCwd(cwdTrim);
  const modelTrim = model.trim();
  const modelIssue = modelTrim === "" || isModelName(modelTrim) ? null : "A model is one name, without spaces.";
  let target: LaunchTarget | null;
  if (prefillSid !== undefined || page === "past") target = resumeInvalid === null ? resumeAs : null;
  else if (page === "new") {
    // The path to read: the one to start in is the host's answer. The screen is the one this tool had last.
    const fs = canFullscreen && fullscreenMemory[harness] === true;
    const ok = fresh.folderIssue === null && fresh.placeIssue === null;
    target = ok ? { harness, cwd: fresh.shown, ...(fs ? { renderer: "fullscreen" as const } : {}), fresh: true } : null;
  } else if (page === "repo") {
    const fs = canFullscreen && fullscreenMemory[harness] === true;
    const ok = repo.issue === null && repo.look?.folder !== undefined;
    target = ok ? { harness, cwd: repo.look?.folder ?? "", ...(fs ? { renderer: "fullscreen" as const } : {}), fresh: true } : null;
  } else {
    const fs = canFullscreen && fullscreen;
    const on = modelTrim === "" ? {} : { model: modelTrim };
    target =
      newInvalid === null && modelIssue === null
        ? { harness, cwd: cwdTrim, ...(fs ? { renderer: "fullscreen" as const } : {}), ...on }
        : null;
  }

  // The session that is about to go on: whether it joins the window's group is said before it starts.
  const goesOn = joins !== undefined && groupPick === undefined && view === "confirm" ? target?.sid : undefined;
  const placeQ = useQuery({ ...sessionPlaceQuery(goesOn ?? ""), enabled: goesOn !== undefined, retry: false });
  const placing = joining || (goesOn !== undefined && placeQ.isPending);

  const abort = () => {
    inflight.current?.abort();
    inflight.current = null;
  };
  /** The host goes on with a copy that nobody waits for any more. */
  const leaveCopy = () => {
    if (own.making === "no") return;
    toast.info("kb still makes the copy. No session starts in it.");
    abort();
  };
  const close = () => {
    leaveCopy();
    abort();
    onClose();
  };

  // It is there: a project of this browser. Its session has started: that is where to go.
  const cloned = clone?.state === "made" ? clone.folder : undefined;
  const clonedIn = clone?.harness;
  const clonedTerm = clone?.term;
  useEffect(() => {
    if (cloned === undefined || clonedIn === undefined) return;
    forgetGoneTermCwd(cloned);
    saveMadeProject({ cwd: cloned, harness: clonedIn, at: Math.floor(Date.now() / 1000) });
  }, [cloned, clonedIn]);
  useEffect(() => {
    if (clonedTerm === undefined || clonedIn === undefined) return;
    saveLastTermHarness(clonedIn);
    if (cloned !== undefined) saveRecentTermCwd(cloned);
    if (clonePress.current !== null) askFocus(clonedTerm, clonePress.current);
    onLaunched(clonedTerm, clonedIn);
    onClose();
    // Once, for the terminal that is there now.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clonedTerm]);

  // Esc leaves the full list first, then the dialog.
  const inAll = shownRows !== null && page === "all" && view === "form";
  // The cancel listener is bound once; it calls the latest close/onClose.
  const closeRef = useRef(close);
  closeRef.current = () => (inAll ? showAll(false) : close());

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

  // The dialog opens ready to start its first row. Whoever has moved the focus into a view by then keeps it.
  const opened = useRef(false);
  // What this render was asked for. A press can come before the effects of the render that it was made on have run:
  // those leave its wish to the view that it opens.
  const due = { want: want.current };
  const canStart = shownRows !== null && view === "form" && prefillSid === undefined;
  useEffect(() => {
    if (!canStart || opened.current) return;
    opened.current = true;
    if (want.current === null && !rootRef.current?.contains(document.activeElement)) want.current = due.want = FIRST_START;
  }, [canStart]);
  // After each change of view: the control the operator is most likely to use next has the focus.
  useEffect(() => {
    const w = want.current;
    if (w === null || w !== due.want) return;
    want.current = null;
    const all = [...(rootRef.current?.querySelectorAll<HTMLElement>(w.sel) ?? [])];
    const el = all.find((x) => w.row === undefined || x.dataset.project === w.row);
    // A row can be gone by then: the focus stays in the dialog.
    (el ?? rootRef.current?.querySelector<HTMLElement>("[data-start], button"))?.focus();
  });

  /** Another page of the dialog, without what the last one was filled with. */
  const go = (to: Page, focus: Want) => {
    want.current = focus;
    if (to !== "start" && to !== "all") setBackTo(page === "all" ? "all" : "start");
    setPage(to);
    setView("form");
    setEditing(null);
    setCwd("");
    setTyped(false);
    setFullscreenFor(null);
    setModelFor(null);
    setPrompt("");
    setWithRules(true);
    setTouched(false);
    setPicked(null);
    setResumeIn(null);
    setResumeCwd(null);
    setGoneCwd(null);
    setGoneStart(null);
    setWentOn(false);
    setError(null);
    leaveCopy();
    own.reset();
  };
  // No text field takes the focus on a phone: its keyboard would cover the view.
  const showAll = (all: boolean) => {
    setQuery("");
    go(all ? "all" : "start", !all ? byId("launch-start-all") : phone ? { sel: "[data-start]" } : byId("launch-start-search"));
  };
  const newProject = () => {
    fresh.reset();
    go("new", byId(phone ? "launch-form-back" : "launch-name"));
    const known = starts.data?.last_harness;
    setHarness(pickLaunchHarness(isLaunchHarness(known) ? known : loadLastTermHarness()));
  };
  const existingFolder = (tool: string) => {
    go("path", byId(phone ? "launch-form-back" : "launch-cwd"));
    setHarness(tool);
  };
  const fromRepo = () => {
    repo.reset();
    const tool = harness;
    go("repo", byId(phone ? "launch-form-back" : "launch-repo-address"));
    setHarness(tool);
  };
  /** Start in the clone that is there already. */
  const openThere = (folder: string) => {
    existingFolder(harness);
    want.current = byId("launch-review");
    setCwd(folder);
  };
  const older = () => go("past", byId(phone ? "launch-past-back" : "launch-resume-search"));
  const change = (r: StartRow) => {
    go("change", byId("launch-start-go"));
    setHarness(r.harness);
    setCwd(r.cwd);
    setFullscreenFor(r.fullscreen ? r.harness : null);
    setRowId(r.id);
  };
  const leavePage = () => {
    if (page === "path" && editing === null) {
      go("new", byId(phone ? "launch-form-back" : "launch-use-folder"));
      return;
    }
    if (page === "repo") {
      go("new", byId(phone ? "launch-form-back" : "launch-from-repo"));
      return;
    }
    const from = page === "change" ? byId("launch-start-change", rowId) : byId(page === "past" ? "launch-start-older" : "launch-start-new");
    go(page === "change" ? backTo : "start", from);
  };

  const review = () => {
    setTouched(true);
    if (!target) {
      // What is wrong with the folder is put right where its parts are.
      if (page === "new" && fresh.name.trim() !== "") fresh.setChanging(true);
      return;
    }
    setError(null);
    setGoneStart(null);
    setSaving(0);
    setNaming(false);
    setView("confirm");
  };

  const back = () => {
    leaveCopy();
    abort();
    setGoneStart(null);
    if (page === "new" && fresh.done?.created === false) want.current = byId(phone ? "launch-form-back" : "launch-name");
    setError(null);
    setView("form");
  };

  const promptIssue = firstPromptIssue(prompt);
  const promptSet = firstPromptPresent(prompt);

  /**
   * `keep`: a folder that is not found is only said: a saved launch stays in its list, and a new project has a note of
   * its own. `before`: what is said ahead of a refusal.
   */
  const start = (t: LaunchTarget, text: string, press: Press, keep = false, before = "") => {
    setError(null);
    setGoneStart(null);
    const ctl = new AbortController();
    inflight.current = ctl;
    const go = (into: { id: string } | null | undefined) => startTerminal(into ? { ...t, group: into.id } : t, text, press, ctl.signal);
    const started =
      joins === undefined || groupPick !== undefined || (goesOn === t.sid && placeQ.isError)
        ? go(groupFor(t))
        : whileUnderWay(ctl.signal, joinsWindow(qc, joins, t.sid)).then((into) => (ctl.signal.aborted ? null : go(into)));
    started.then(
      (id) => {
        if (id === null || ctl.signal.aborted) return;
        onLaunched(id, t.harness);
        onClose();
      },
      (e: unknown) => {
        if (ctl.signal.aborted) return;
        if (t.sid !== undefined && isFolderGone(e)) {
          // The button that was pressed is gone with its view.
          want.current = byId(phone ? "launch-resume-back" : "launch-cwd");
          setGoneCwd(t.cwd);
          setResumeCwd(null);
          setPage("past");
          setView("form");
        } else if (t.sid === undefined && !keep && isFolderGone(e)) {
          setGoneCwds(saveGoneTermCwd(t.cwd, Math.floor(Date.now() / 1000)));
          setGoneStart({ cwd: t.cwd, harness: t.harness });
          want.current = byId("launch-start-elsewhere");
        } else setError(before + launchRefusal(e));
      },
    );
  };

  /** A folder that this browser made and kb saw no session in yet: the tool may still ask about it first. */
  const unseen = (cwd: string): boolean => {
    const dir = cwd.replace(/\/+$/, "");
    return loadMadeProjects().some((m) => m.cwd === dir) && !(starts.data?.projects ?? []).some((p) => p.cwd === dir);
  };

  /** The copy first, then the session in it. Without the copy nothing starts, and all that was written stays. */
  const startInCopy = (t: LaunchTarget, press: Press) => {
    setError(null);
    setGoneStart(null);
    const ctl = new AbortController();
    inflight.current = ctl;
    whileUnderWay(ctl.signal, own.make(ctl.signal)).then(
      (copy) => {
        if (ctl.signal.aborted) return;
        // A new folder: the tool may ask about it, so the first message waits.
        const there: LaunchTarget = { ...t, cwd: copy.cwd, offerAgain: t.cwd, fresh: true };
        start(there, withNote(firstPromptText(prompt), copy), press, true, `The copy ${copy.branch ?? ""} was made, and the session did not start in it. `);
      },
      (e: unknown) => {
        if (!ctl.signal.aborted) setError(copyRefusal(e));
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
    if (own.on && t.sid === undefined) {
      startInCopy(withRules ? t : { ...t, rules: false }, press);
      return;
    }
    const to: LaunchTarget = t.sid === undefined && unseen(t.cwd) ? { ...t, fresh: true } : t;
    start(withRules ? to : { ...to, rules: false }, prompt, press);
  };

  const launchSaved = (l: TermLaunch, press: Press) => {
    if (launchUnderWay()) return;
    const issue = savedIssue(l);
    if (issue !== null) setError(issue);
    else start(savedTarget(l), l.prompt ?? "", press, true);
  };

  /** `work` makes a folder on the host; `then` gets it, unless the dialog was closed meanwhile. */
  const creating = (work: (signal: AbortSignal) => Promise<TermFolder>, then: (f: TermFolder) => void) => {
    setError(null);
    const ctl = new AbortController();
    inflight.current = ctl;
    whileUnderWay(ctl.signal, work(ctl.signal)).then(
      (f) => {
        if (ctl.signal.aborted) return;
        if (f.created) {
          // One of that name that was gone is there again.
          forgetGoneTermCwd(f.path);
          saveMadeProject({ cwd: f.path, harness, at: Math.floor(Date.now() / 1000) });
        }
        then(f);
      },
      (e: unknown) => {
        if (ctl.signal.aborted) return;
        // Back leads to where the place can be changed.
        if (page === "new" && placeRefused(e)) fresh.setChanging(true);
        setError(folderRefusal(e));
      },
    );
  };

  /** `Create and start`. A folder that is there by then, made or found, is started in and never made again. */
  const createAndStart = (e: ReactMouseEvent) => {
    if (launchUnderWay() || atCap || promptIssue !== null || target === null) return;
    const press = pressOf(e);
    const t: LaunchTarget = withRules ? target : { ...target, rules: false };
    const startIn = (path: string) => start({ ...t, cwd: path }, prompt, press, true);
    if (fresh.done !== null) {
      // The button said something else a moment ago: the second click of a double one is not for this.
      if (counts(e)) startIn(fresh.done.path);
      return;
    }
    creating(
      (signal) => makeFolder(fresh.place, fresh.folder, fresh.git, signal),
      (f) => {
        fresh.setDone(f);
        if (f.created && fresh.placeTyped) saveNewProjectPlace(fresh.place);
        // A folder that was there, or one without the history that was asked for, is said before anything starts.
        if (f.created && f.git !== "failed") startIn(f.path);
      },
    );
  };

  /** `Fetch it and start`: the host does both by itself, and says here how far it is. */
  const cloneAndStart = (e: ReactMouseEvent) => {
    if (launchUnderWay() || atCap || promptIssue !== null || target === null) return;
    clonePress.current = pressOf(e);
    setError(null);
    const ctl = new AbortController();
    inflight.current = ctl;
    const into = groupFor(target);
    const how = withLook({
      harness: target.harness,
      ...(target.renderer === undefined ? {} : { renderer: target.renderer }),
      ...(withRules ? {} : { rules: false as const }),
      ...(into === undefined ? {} : { group: into.id }),
    });
    whileUnderWay(ctl.signal, repo.begin(how, promptSet ? firstPromptText(prompt) : undefined, ctl.signal)).then(
      (c) => {
        putClone(qc, c);
        if (!ctl.signal.aborted) setBegun(c);
      },
      (err: unknown) => {
        if (!ctl.signal.aborted) setError(repoRefusal(err));
      },
    );
  };

  /** `Create it and start`, for a typed folder that the host did not find. */
  const createTyped = (e: ReactMouseEvent) => {
    if (launchUnderWay() || atCap || promptIssue !== null || target === null) return;
    const at = splitFolder(target.cwd);
    if (at === null) return;
    const press = pressOf(e);
    const t: LaunchTarget = withRules ? target : { ...target, rules: false };
    creating(
      (signal) => makeFolder(at.parent, at.name, false, signal),
      (f) => {
        start({ ...t, cwd: f.path, fresh: true }, prompt, press, false, f.created ? "The folder was made. " : "");
      },
    );
  };

  /** `Start` in the form: what the row filled in, as it was changed. */
  const startForm = (e: ReactMouseEvent) => {
    if (launchUnderWay() || atCap || !counts(e)) return;
    setTouched(true);
    if (!target) return;
    // A first prompt that cannot be pasted is put right where it is typed.
    if (promptIssue !== null) review();
    else launch(e);
  };

  const startRow = (r: StartRow, press: Press) => {
    if (!launchUnderWay()) start(startTarget(r), "", press);
  };

  const goOn = (r: StartRow, last: TermStartLast, press: Press) => {
    if (launchUnderWay()) return;
    // For the form that asks where it goes on, should its folder be gone.
    setPicked({ session_id: last.session_id, harness: last.harness, cwd: last.cwd, project_slug: r.name, display_name: last.name });
    setResumeIn(null);
    setGoneCwd(null);
    setWentOn(true);
    setRowId(r.id);
    setBackTo(page === "all" ? "all" : "start");
    start(goOnTarget(last), "", press);
  };

  const editSaved = (l: TermLaunch) => {
    setEditing(l);
    // Where the projects are, the form is another page; else it is below the list already.
    if (offered !== null || waiting) {
      setPage("path");
      setBackTo("start");
    }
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

  const title = page === "new" ? "New project" : page === "repo" ? "From a repository" : view === "confirm" ? "Confirm launch" : "New session";

  // A folder that was typed, and one that kb knew from before.
  const wasTyped = view === "confirm" && page !== "change" && editing === null;
  const goneNote = goneStart !== null && (
    <div role="alert" className="kb-launch__err kb-start__note" data-testid="launch-start-gone">
      <p>
        {wasTyped
          ? `This folder is not there: ${goneStart.cwd}.`
          : `This folder is not there any more: ${goneStart.cwd}. It is not offered again.`}
      </p>
      {wasTyped && splitFolder(goneStart.cwd) !== null && (
        <button type="button" className="kb-launch__btn" data-testid="launch-start-create" disabled={launching || atCap} onClick={createTyped}>
          Create it and start
        </button>
      )}
      <button type="button" className="kb-launch__btn" data-testid="launch-start-elsewhere" onClick={() => existingFolder(goneStart.harness)}>
        Choose another folder
      </button>
    </div>
  );
  const notes = (
    <>
      {launching && (
        <p role="status" className="kb-launch__lead" data-testid="launch-status">
          {own.making === "no" ? "Launching…" : own.making === "yes" ? MAKING : MAKING_LONG}
        </p>
      )}
      {error !== null && (
        <p ref={errorRef} role="alert" className="kb-launch__err" data-testid="launch-error">
          {error}
        </p>
      )}
      {goneNote}
      {atCap && <TermLimitNote variant="launch" />}
    </>
  );

  const isNew = page === "new";
  const isRepo = page === "repo";
  const { done } = fresh;
  const found = isNew && done?.created === false;
  const cwdLabel = isRepo ? "New folder" : !isNew ? "Directory" : done === null ? "New folder" : "Folder";
  // What the one main button of the check does.
  let goLabel = "Launch";
  if (own.making !== "no") goLabel = MAKING;
  else if (isRepo) goLabel = launching ? "Fetching…" : "Fetch it and start";
  else if (launching) goLabel = isNew && done === null ? "Creating…" : "Launching…";
  else if (found) goLabel = "Start there";
  else if (isNew && done !== null) goLabel = error === null ? "Start" : "Start again";
  else if (isNew) goLabel = "Create and start";
  // It is said before it starts, also where it stays because its session is there.
  const groupName = target === null ? undefined : (groupFor(target)?.name ?? (target.sid === undefined ? undefined : groupOfSession(terms, target.sid)?.name));
  const groupLine = openGroups.length > 0 && prefillSid === undefined && page !== "past" && (
    <label className="kb-launch__group">
      <span>Group</span>
      <select data-testid="launch-group" value={openGroup(groupPick ?? newIn)?.id ?? ""} onChange={(e) => setGroupPick(e.target.value)}>
        <option value="">None (by project)</option>
        {openGroups.map((g) => (
          <option key={g.id} value={g.id}>
            {g.name}
          </option>
        ))}
      </select>
    </label>
  );

  const confirmView = target && (
    <div className="kb-launch__confirm" data-testid="launch-confirm-view">
      <p className="kb-launch__lead">
        {isRepo ? "This is fetched and started on the daemon's host. Check it:" : isNew ? "This is made and started on the daemon's host. Check it:" : "This starts a process on the daemon's host. Check it:"}
      </p>
      <dl className="kb-launch__facts">
        <div>
          <dt>{cwdLabel}</dt>
          <dd data-testid="launch-confirm-cwd">
            <span className="kb-launch__sr">{cwdLabel}: </span>
            <code>{target.cwd}</code>
          </dd>
        </div>
        {isRepo && repo.look !== undefined && (
          <div>
            <dt>Repository</dt>
            <dd data-testid="launch-confirm-repo">
              <span className="kb-launch__sr">Repository: </span>
              {[repo.look.label, wantedPart(repo.look)].filter((p) => p !== null && p !== undefined).join(", ")}
              {repo.latest && <small> {LATEST}</small>}
            </dd>
          </div>
        )}
        {isRepo && noQuestion(target.harness) !== null && (
          <div>
            <dt>Trust</dt>
            <dd data-testid="launch-confirm-trust">{noQuestion(target.harness)}</dd>
          </div>
        )}
        {isNew && !found && (
          <div>
            <dt>History of the changes</dt>
            <dd data-testid="launch-confirm-git">
              <span className="kb-launch__sr">History of the changes: </span>
              {fresh.git && done?.git !== "failed" ? "Kept, with git" : "Not kept"}
            </dd>
          </div>
        )}
        {own.on && target.sid === undefined && (
          <div>
            <dt>Separate copy</dt>
            <dd data-testid="launch-confirm-copy">
              <span className="kb-launch__sr">Separate copy: </span>
              {copyLine(own)}
            </dd>
          </div>
        )}
        <div>
          <dt>Harness</dt>
          <dd data-testid="launch-confirm-harness">
            <span className="kb-launch__sr">Harness: </span>
            <code>{launchHarnessLabel(target.harness)}</code>
          </dd>
        </div>
        {groupName !== undefined && (
          <div>
            <dt>Group</dt>
            <dd data-testid="launch-confirm-group">
              <span className="kb-launch__sr">Group: </span>
              <bdi>{groupName}</bdi>
            </dd>
          </div>
        )}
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
        <small>
          {isNew || isRepo || own.on
            ? "Written into the terminal when the tool is ready. Not sent: you press Enter."
            : "Pasted into the terminal when it opens. Not sent: you press Enter."}
        </small>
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
      {isNew && !launching && <FolderNote of={fresh} />}
      {own.making === "long" && (
        <p role="status" className="kb-launch__lead" data-testid="launch-status">
          {MAKING_LONG}
        </p>
      )}
      {error && (
        <p ref={errorRef} role="alert" className="kb-launch__err" data-testid="launch-error">
          {error}
        </p>
      )}
      {goneNote}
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
          {found ? "Choose another name" : "Back"}
        </button>
        {/* A resumed session is one conversation, not a launch to repeat; a new folder and a copy are made once. */}
        {target.sid === undefined &&
          !isNew &&
          !isRepo &&
          !own.on &&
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
          disabled={launching || placing || promptIssue !== null || atCap}
          onClick={isNew ? createAndStart : isRepo ? cloneAndStart : launch}
        >
          {goLabel}
        </button>
      </div>
    </div>
  );

  const typeCwd = (v: string) => {
    setCwd(v);
    if (page === "start") setTyped(true);
  };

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
          {runsLine !== null && runsLine !== error && (
            <p role="alert" className="kb-launch__err" data-testid="launch-runs-elsewhere">
              {runsLine}
            </p>
          )}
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
          <button type="button" className="kb-launch__btn" data-testid="launch-resume-back" onClick={() => (wentOn ? go(backTo, byId("launch-start-goon", rowId)) : pickRow(null))}>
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
      onKeyDownCapture={page === "change" ? ignoreHeldPress : undefined}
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
      {cwdField(cwd, typeCwd, newInvalid)}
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
              placeholder={`${agentName(harness)}'s own choice${usually === undefined ? "" : `, usually ${usually}`}`}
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
      <OwnCopyTick
        of={own}
        busy={own.plan?.main !== undefined && worksIn(own.plan.main, terms)}
        // Where Claude Code has worked before, the operator has answered already.
        mayAsk={harness === "claude" && !(latest?.projects ?? []).some((p) => p.cwd === own.plan?.main && p.last.harness === "claude")}
      />
      {page !== "start" && notes}
      <div className={`kb-launch__actions${page === "change" ? " kb-start__form" : ""}`}>
        {page !== "start" ? (
          <button type="button" className="kb-launch__btn" data-testid="launch-form-back" onClick={leavePage}>
            Back
          </button>
        ) : phone ? null : (
          <button type="button" className="kb-launch__btn" data-testid="launch-cancel" onClick={close}>
            Cancel
          </button>
        )}
        {/* The one that submits, so Enter in a field leads here and starts nothing. */}
        <button
          type="submit"
          className={`kb-launch__btn${page === "change" ? "" : " kb-launch__btn--go"}`}
          data-testid="launch-review"
        >
          {page === "change" ? "First message and more" : "Review launch"}
        </button>
        {page === "change" && (
          <button
            type="button"
            className="kb-launch__btn kb-launch__btn--go"
            data-testid="launch-start-go"
            aria-disabled={launching || atCap}
            onClick={startForm}
          >
            Start
          </button>
        )}
      </div>
    </form>
  );

  const newProjectForm = (
    <NewProjectForm of={fresh} touched={touched} onNext={review} onBack={leavePage} onUseFolder={() => existingFolder(harness)} onFromRepo={fromRepo}>
      {harnessField("Harness", LAUNCH_HARNESSES.map((h) => h.id), harness, setHarness)}
      <LaunchPlanLimit harness={harness} />
    </NewProjectForm>
  );

  const fromRepoForm = (
    <FromRepoForm of={repo} touched={touched} onNext={review} onBack={leavePage} onOpen={openThere}>
      {harnessField("Harness", LAUNCH_HARNESSES.map((h) => h.id), harness, setHarness)}
      <LaunchPlanLimit harness={harness} />
    </FromRepoForm>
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

  const pastPage = (
    <div className="kb-launch__resume" role="group" aria-label="Older sessions" data-testid="launch-resume-panel">
      {picked === null && (
        <button type="button" className="kb-launch__btn kb-launch__up" data-testid="launch-past-back" onClick={leavePage}>
          Back
        </button>
      )}
      {picked !== null ? resumeView : pastSessions}
    </div>
  );

  /** `quiet`: the view around the list says what the last press came to. */
  const savedList = (quiet: boolean) => (
    <>
      {saved.items.length > 0 && (
        <SavedLaunchList
          items={saved.items}
          launching={launching}
          quiet={quiet}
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
    </>
  );

  const startPage =
    shownRows !== null ? (
      <StartsView
        rows={shownRows}
        all={page === "all"}
        onAll={showAll}
        query={query}
        onQuery={setQuery}
        saved={savedList(true)}
        notes={notes}
        idle={!launching && !atCap}
        counts={counts}
        onStart={startRow}
        onGoOn={goOn}
        onChange={change}
        onNew={newProject}
        onOlder={older}
      />
    ) : waiting ? (
      <div className="kb-starts" data-testid="launch-starts-loading">
        {savedList(false)}
        <p role="status" className="kb-launch__lead">
          Loading your projects…
        </p>
        <StartsFoot onNew={newProject} onOlder={older} />
      </div>
    ) : (
      <>
        {savedList(false)}
        {goneNote}
        {starts.failed && (
          <div role="alert" className="kb-launch__err kb-start__note" data-testid="launch-start-failed">
            <p>Your projects could not be loaded.</p>
            <button type="button" className="kb-launch__btn" data-testid="launch-start-retry" disabled={starts.fetching} onClick={starts.retry}>
              Try again
            </button>
          </div>
        )}
        <StartsFoot onNew={newProject} onOlder={older} />
        {newForm}
      </>
    );

  // Only for the Sheet, whose own Esc closes it: the native dialog asks `closeRef` first.
  const leaveAll = (e: ReactKeyboardEvent) => {
    if (!phone || e.key !== "Escape" || !inAll) return;
    e.preventDefault();
    e.stopPropagation();
    showAll(false);
  };

  const body = (
    <div ref={rootRef} className="kb-launch" data-testid="launch-dialog" onKeyDown={leaveAll}>
      {clone !== null ? (
        <CloneCard
          key={clone.key}
          clone={clone}
          onAgain={setBegun}
          onClosed={() => {
            // The form is as it was: the address may only need a change.
            setBegun(null);
            setView("form");
          }}
        />
      ) : view === "confirm" && confirmView ? (
        confirmView
      ) : prefillSid !== undefined ? (
        resumeView
      ) : page === "past" ? (
        pastPage
      ) : (
        <>
          {groupLine}
          {page === "new" ? newProjectForm : isRepo ? fromRepoForm : page === "path" || page === "change" ? newForm : startPage}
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
          ignoreEscape={() => inAll}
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
