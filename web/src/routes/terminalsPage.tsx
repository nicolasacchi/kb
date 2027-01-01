// HUBDOOR — /terminals, the Terminals hub's list page. Its rows are the ONE
// client join every terminal surface reads (useSwitchRows: the `["terms"]`
// rows left-joined with the live-status rows, in HUBCORE order, names
// remembered as they are seen), so a row here is the same object, with the
// same name, as in the switcher, the rail and the preview card. The page adds
// only its own filters (filterHub) and grouping; no server of its own. Rows
// open /terminals/:id. While live-status loads or fails the list still renders
// from the term rows.
// TERMUI: the page leads with a tally of every terminal by run state, and the
// list is ALWAYS grouped: the named groups first (terminal/groups/), then by
// project (hubGroups). A group's running terminals come first, its completed
// ones folded underneath. A row says what its terminal is
// doing (HubItem), previews it on hover and warms the terminal panel.
// HUBHOST: launching is a first-class action of this page. "New session" opens
// the LaunchDialog; `?launch=1&resume=<sid>` OPENS it prefilled (a GET never
// launches, the operator confirms); `?launch=1&past=1` opens it at the past
// sessions, `?launch=1&from=<terminal id>` with that terminal's project first. The params are stripped at once.
// The dialog is mounted above every state of the page (loading, error, empty).
// HUBACT: every row carries HubRowActions (pin, End/Remove, restart, duplicate,
// rename, copy attach command); labels and pins are the runner's, or this
// browser's own for a runner that cannot keep them (the shared join decides). Ended rows (pane dead or holder gone) stay
// in their project's Completed group until removed, with one confirmed
// "Clear completed" for the whole view. A stale row is removed reap-only (BPH-A4):
// a terminal that is merely not answering may be alive, and one that answers is
// named and left running, never ended in bulk.
// WINDOWS: `?project=` or `?group=` says what this window is about (`scope.ts`): the list, its tally and the number on
// "Needs you" are of that one, and what is started here belongs to it. One button among the filters says and changes
// it, with a line under them when somebody waits elsewhere; on a phone a project is a chip. The search, the doors in
// the header and the strips stay about everything. `harness` and `needs` are filters inside it.
// SEARCH: a field searches one text in all terminals and in the past conversations
// (HubSearch); on a phone it opens from an icon in the header, so the list keeps its
// place. It is there without a terminal too: the past has more than what runs.

import { TermLimitNote } from "../terminal/hub/TermLimitNote";
import { UploadEntry } from "../terminal/sendfile/UploadEntry";
import { Fragment, useCallback, useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { useIsFetching, useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { Icon } from "@kb/ui/icons";
import { useIdentity } from "../hooks/useArtifactHost";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useNowTick } from "../hooks/useNowTick";
import { useIsMobile } from "../hooks/useIsMobile";
import { toast } from "../lib/toast";
import { isNotStale, killTerm } from "../api/terms";
import { isLaunchHarness } from "../lib/termLaunch";
import { useTerms } from "../terminal/useTerms";
import { LaunchDialog } from "../terminal/hub/LaunchDialog";
import { SavedLaunchMenu } from "../terminal/launches/SavedLaunchMenu";
import { TimerNews } from "../terminal/launches/TimerNews";
import { CloneNews } from "../terminal/fromrepo/CloneCard";
import { launchUnderWay, useLaunchUnderWay } from "../terminal/launches/startTerminal";
import { useTermLaunches } from "../terminal/launches/useLaunches";
import { useTermStarts } from "../terminal/starts/useTermStarts";
import { useConfirm } from "../components/ConfirmProvider";
import { pruneLeftSuppressed } from "../terminal/phone/lineFact";
import { prunePrefs } from "../terminal/hub/termPrefs";
import { useSwitchRows } from "../terminal/hub/useSwitchRows";
import { EndAllLive } from "../terminal/hub/EndAllLive";
import { clearCompletedPlan, isEndedRow, type ClearCompletedPlan } from "../terminal/hub/hubActions";
import { HubItem } from "../terminal/hub/HubItem";
import { groupHub } from "../terminal/hub/hubGroups";
import { useFreshPlaces } from "../terminal/groups/heldPlaces";
import { BlockOrderContext, useBlockOrder } from "../terminal/order/useBlockOrder";
import { useGroups } from "../terminal/groups/useGroups";
import { HubGroupSection } from "../terminal/hub/HubGroupSection";
import { HubSearch, SEARCH_LABEL, searchClosed, searchedOn, searchEntry } from "../terminal/hub/HubSearch";
import { countRuns } from "../terminal/hub/runState";
import { RunTally } from "../terminal/charts";
import TermSwitcher from "../terminal/switcher/TermSwitcher";
import { prefetchTerminalPanel } from "../terminal/prefetchPanel";
import { PressureStrip } from "../terminal/pause/PressureStrip";
import { TurnsProvider, TurnsStrip } from "../terminal/turns/Turns";
import { PlanLimitsStrip } from "../terminal/limits/PlanLimits";
import { pauseCopy } from "../terminal/pause/pauseCopy";
import { groupHub as groupByPause, pausedGroupOpen, resumeAllOffered, resumeAllTargets } from "../terminal/pause/pauseModel";
import { markKilledSeen } from "../terminal/pause/killedSeen";
import { usePauseActions, useTermMemory } from "../terminal/pause/usePause";
import { RestartedGroup } from "../terminal/pause/RestartedGroup";
import { AloneSwitch } from "../terminal/restart/AloneSwitch";
import { boxRows, RestartBox } from "../terminal/restart/RestartBox";
import { useRestart, useRestartRev } from "../terminal/restart/useRestart";
import { HubFab, HubMenuSheet } from "../terminal/hub/HubPhone";
import { CompareDoor } from "../terminal/compare/CompareDoor";
import { boardOf } from "../terminal/hub/boards";
import { ElsewhereGroup } from "../terminal/hub/ElsewhereGroup";
import { blockedElsewhereCount, busyPlaces, filterLive } from "../terminal/hub/elsewhere";
import { ElsewhereLine } from "../terminal/hub/ColumnFoot";
import { outsideRows, scopeRows, startsDoor } from "../terminal/hub/scope";
import { ScopeChoice } from "../terminal/hub/ScopeChoice";
import { PhoneAppNote } from "../terminal/hub/PutOnPhone";
import { appScope, scopeKey, useScope } from "../terminal/hub/scopeHere";
import { ScopeEmpty } from "../terminal/hub/ScopeEmpty";
import { useOpenLast } from "../terminal/hub/useOpenLast";
import { useScopeFacts } from "../terminal/hub/useScopeFacts";
import { HubAsks, HubMore } from "../terminal/hub/HubMore";
import { useLiveSessions } from "../hooks/useLiveSessions";
import { useSlates } from "../hooks/useSlates";
import { forgetQuestion } from "../terminal/compare/lastQuestion";
import { PullsProvider } from "../terminal/pulls/Pulls";
import { ReviewDoor } from "../terminal/review/ReviewDoor";
import { IdeasDoor } from "../terminal/ideas/IdeasDoor";
import { ManyBar, ManyDoor } from "../terminal/many/ManyBar";
import { canChoose } from "../terminal/many/manyModel";
import { useMany } from "../terminal/many/manyStore";
import {
  buildHubUrl,
  FROM_HUB_STATE,
  NO_FILTER,
  filterHub,
  hubFilterOptions,
  parseHubUrl,
} from "../terminal/hub/termHub";
import "../styles/terminalsHub.css";
import "../styles/terminalsHubPhone.css";

function HubList(): ReactElement {
  const scope = useScope();
  const scopeId = scopeKey(scope);
  // The page is opened, or another choice is: every row is under the heading it belongs to now, and stays there while
  // it is looked at.
  useFreshPlaces(scopeId);
  useGroups();
  const { terms, isLoading, isError } = useTerms();
  const confirm = useConfirm();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const loc = useLocation();
  const now = useNowTick();
  // PHUIHUB: the phone hub is a different layout over the same data and handlers. The gate is the
  // one the row actions use (and the CSS breakpoint), so row, header and styling agree.
  const phone = useIsMobile();
  const [menuOpen, setMenuOpen] = useState(false);
  // On a phone: closed, opened by its icon, or open again on the way back to what it found (without the keyboard).
  const [searchOpen, setSearchOpen] = useState<false | "icon" | "back">(() => (searchedOn(searchEntry(loc)) ? "back" : false));
  // Terminals whose rename input or row sheet is open: the New session button steps aside.
  const [busyIds, setBusyIds] = useState<ReadonlySet<string>>(() => new Set());
  const markBusy = useCallback((id: string, busy: boolean) => {
    setBusyIds((prev) => {
      if (prev.has(id) === busy) return prev;
      const next = new Set(prev);
      if (busy) next.add(id);
      else next.delete(id);
      return next;
    });
  }, []);
  // The operator is about to open a terminal from here: fetch its panel chunk once the page is idle.
  useEffect(() => {
    if (typeof window.requestIdleCallback === "function") {
      const idle = window.requestIdleCallback(() => prefetchTerminalPanel());
      return () => window.cancelIdleCallback(idle);
    }
    const timer = window.setTimeout(prefetchTerminalPanel, 200);
    return () => window.clearTimeout(timer);
  }, []);
  const fetching = useIsFetching({ queryKey: ["terms"] });
  // BPH-S3: the pressure facts (strip, "Resume all" only while calm, the killed row's "turn on" hint).
  const { mem } = useTermMemory({ poll: true });
  const pauseActions = usePauseActions();
  // "Resume all" re-checks calm before EACH resume (a rise in pressure stops the sweep): a ref the sweep reads.
  const memCalm = useRef(false);
  memCalm.current = mem?.state === "calm";
  const [clearing, setClearing] = useState(false);
  const { filter, launch: asksLaunch } = useMemo(() => parseHubUrl(loc.pathname, loc.search), [loc.pathname, loc.search]);

  // Deep link, consumed ONCE: latch `launch`/`resume` from the URL we mounted
  // at, then strip them (replace, filters kept) so reload and Back never
  // reopen the dialog. Only a press in the dialog ever POSTs.
  const [deep] = useState(() => {
    const u = parseHubUrl(loc.pathname, loc.search);
    return u.launch ? { resume: u.resume, anyway: u.anyway, past: u.past, from: u.from } : null;
  });
  const [launchOpen, setLaunchOpen] = useState(deep !== null);
  const [prefill, setPrefill] = useState<{ resumeSid: string; anyway?: boolean } | undefined>(
    deep?.resume ? { resumeSid: deep.resume, anyway: deep.anyway } : undefined,
  );
  const [launchPast, setLaunchPast] = useState(deep?.past === true);
  const [launchFrom, setLaunchFrom] = useState<string | null>(deep?.from ?? null);
  // New session in a named group, from its heading.
  const [launchGroup, setLaunchGroup] = useState<string | undefined>(undefined);
  const newBtn = useRef<HTMLButtonElement | null>(null);
  // The choice of several terminals for one message. Its way in keeps the focus when the choice is left.
  const choosing = useMany((s) => s.on);
  const manyDoor = useRef<HTMLButtonElement | null>(null);
  // Keyed on the navigation entry: the mount-time latch covers first paint, and
  // an in-page navigation to `?launch=1&resume=` (a later Continue door) is
  // consumed the same way, once per entry.
  const consumedKey = useRef<string | null>(null);
  useEffect(() => {
    if (consumedKey.current === loc.key) return;
    const u = parseHubUrl(loc.pathname, loc.search);
    if (!u.launch) return;
    consumedKey.current = loc.key;
    setPrefill(u.resume ? { resumeSid: u.resume, anyway: u.anyway } : undefined);
    setLaunchPast(u.past);
    setLaunchFrom(u.from);
    setLaunchGroup(undefined);
    setLaunchOpen(true);
    navigate(buildHubUrl({ scope, filter }), { replace: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loc.key]);
  const refresh = useCallback(() => void qc.invalidateQueries({ queryKey: ["terms"] }), [qc]);
  // Read with the page, so the launcher opens with its lists and nothing moves down in it.
  useTermLaunches();
  useTermStarts();
  const launching = useLaunchUnderWay();
  const launchIn = useCallback((group?: string) => {
    if (launchUnderWay()) return;
    setPrefill(undefined);
    setLaunchPast(false);
    setLaunchFrom(null);
    setLaunchGroup(group);
    setLaunchOpen(true);
  }, []);
  const openLaunch = useCallback(() => launchIn(), [launchIn]);
  const closeLaunch = useCallback(() => {
    setLaunchOpen(false);
    setPrefill(undefined);
    queueMicrotask(() => newBtn.current?.focus());
  }, []);
  const onLaunched = useCallback(
    (id: string, harness: string) => {
      void qc.invalidateQueries({ queryKey: ["terms"] });
      navigate(buildHubUrl({ scope, id }), { state: { ...FROM_HUB_STATE, launched: { id, harness } } });
    },
    [qc, navigate, scope],
  );

  useDocumentTitle("Terminals");

  // Every terminal, joined and ordered once for the whole app (labels, pins and remembered names
  // are live in it, and it is what remembers a name for the day its terminal ends). Filtering an
  // ordered list keeps its order, so the page sorts nothing itself.
  const all = useSwitchRows();
  const inside = useMemo(() => scopeRows(all, scope), [all, scope]);
  const outside = useMemo(() => outsideRows(all, inside), [all, inside]);
  const rows = useMemo(() => filterHub(inside, filter), [inside, filter]);
  const facts = useScopeFacts(scope, inside);
  const failed = isError && terms.length === 0;
  const opening = useOpenLast(inside, {
    plain: !phone && !asksLaunch && !filter.needs && filter.harness === null,
    ready: !isLoading && !failed,
    failed,
  });
  // RESTOREBACK: what the last restart of the machine closed is in a box of its own until it is put away, those that
  // are back too. It is about the whole machine: no scope and no filter of the page hides a part of it.
  const restartRev = useRestartRev();
  const restart = useRestart();
  const round = restart?.round;
  const boxed = useMemo(() => (round === undefined ? [] : boxRows(round, all)), [round, all]);
  const insideIds = useMemo(() => new Set(scope === null ? [] : inside.map((r) => r.term.id)), [scope, inside]);
  const isReadingRestart = typeof restartRev === "number" && restart === undefined;
  // An older daemon, or one whose word cannot be read now: its rows alone say what a restart took.
  const plainRestart = restartRev === undefined || (typeof restartRev === "number" && restart === null);
  const looseRows = useMemo(() => {
    const own = new Set(boxed.map((b) => b.at.id));
    return own.size === 0 ? rows : rows.filter((r) => !own.has(r.term.id));
  }, [rows, boxed]);
  // BPH-S3: paused and out-of-memory rows have groups of their own; the project groups hold the rest, what a restart
  // closed and was put away included.
  const pauseGroups = useMemo(() => groupByPause(looseRows, isEndedRow), [looseRows]);
  const projectRows = useMemo(() => {
    const own = new Set([...pauseGroups.paused, ...pauseGroups.killed, ...(plainRestart || isReadingRestart ? pauseGroups.restarted : [])]);
    return own.size === 0 ? looseRows : looseRows.filter((r) => !own.has(r));
  }, [looseRows, pauseGroups, plainRestart, isReadingRestart]);
  const groups = useMemo(() => groupHub(projectRows), [projectRows]);
  // A whole project or named group can be moved (terminal/order/): what a filter hides keeps its place.
  const groupsRef = useRef<HTMLDivElement | null>(null);
  const shownGroups = useMemo(() => groups.map((g) => ({ key: g.key, name: g.project })), [groups]);
  const { order: blockOrder, onKey: blockMoveKey, handlers: blocksMoving } = useBlockOrder(groupsRef, all, shownGroups, () => groupHub(all).map((g) => g.key), true);
  // Every terminal of this window, whatever the filter: how many are working, how many stopped.
  const tally = useMemo(() => countRuns(inside.map((r) => r.run)), [inside]);
  // Drop labels/pins of terminals that are gone, but only from a SUCCESSFUL,
  // settled, non-empty list: one failed or in-flight read must never wipe them.
  const idKey = useMemo(() => terms.map((t) => t.id).join(","), [terms]);
  // Once per id-set change: a fetching 0/1/0 flip over the same ids must not re-prune.
  const lastPruned = useRef<string | null>(null);
  useEffect(() => {
    if (isLoading || isError || fetching > 0 || idKey === "") return;
    if (lastPruned.current === idKey) return;
    lastPruned.current = idKey;
    prunePrefs(idKey.split(","));
    pruneLeftSuppressed(idKey.split(","));
    forgetQuestion(idKey.split(","));
  }, [idKey, isLoading, isError, fetching]);
  // ELSEWHERE: the sessions no terminal is bound to. A question of one of them counts with the terminals' own, and
  // nowhere else: they are in no tally, and nothing here can end one or write to it.
  const { rows: live } = useLiveSessions();
  const asksElsewhere = useMemo(() => blockedElsewhereCount(filterLive(live, NO_FILTER, scope), terms), [live, terms, scope]);
  const busyElsewhere = useMemo(() => busyPlaces(live, terms), [live, terms]);
  const needsCount = useMemo(() => inside.filter((r) => r.tier === "needs").length + asksElsewhere, [inside, asksElsewhere]);
  const { slates } = useSlates();
  const options = useMemo(() => hubFilterOptions(all), [all]);

  const emptyScope = scope === null || inside.length > 0 ? null : <ScopeEmpty scope={scope} facts={facts} onNew={openLaunch} />;
  let state: ReactElement | null = null;
  // A window whose last terminal is about to open in the place of the list, or whose group is not known yet.
  if (isLoading || opening || (emptyScope !== null && !failed && facts.state === "pending")) state = <StateCard kind="loading" title="Loading terminals" />;
  else if (isError && terms.length === 0) {
    state = (
      <div data-testid="hub-list-error">
        <StateCard
          kind="degraded"
          title="Cannot read the terminal list"
          reason="The daemon did not answer the terminal list."
          actions={[
            { label: "Retry", key: "retry", onClick: () => void qc.invalidateQueries({ queryKey: ["terms"] }) },
          ]}
        />
      </div>
    );
  } else if (terms.length === 0 && emptyScope !== null) state = emptyScope;
  else if (terms.length === 0) {
    state = (
      <div data-testid="hub-empty">
        <StateCard kind="empty" title="No terminals yet" reason="Running terminals will be listed here." />
        {phone ? (
          <button type="button" className="kb-hub__emptynew" data-testid="hub-empty-new" onClick={openLaunch}>
            <Icon.Plus aria-hidden="true" />
            <span>New session</span>
          </button>
        ) : null}
      </div>
    );
  }

  // Once the list is read, also when it is empty.
  const searchable = !isLoading && (!isError || terms.length > 0);
  const filtered = scope !== null || filter.harness !== null || filter.needs;
  const pausedRows = pauseGroups.paused;
  const killedRows = pauseGroups.killed;
  const restartedRows = plainRestart ? pauseGroups.restarted : [];
  const killedIdKey = killedRows.map((r) => r.term.id).join(",");
  // The hub showing the killed group IS the operator seeing it: the tab bar's mark clears.
  useEffect(() => {
    if (state === null && killedIdKey !== "") markKilledSeen(killedIdKey.split(","));
  }, [state, killedIdKey]);
  const resumeTargets = resumeAllTargets(pausedRows);
  const offerResumeAll = resumeAllOffered(mem, resumeTargets);
  const offHint = mem !== null && mem.mode === "off";
  const itemProps = { now, phone, onBusy: markBusy };
  // Dead panes plus stale rows. A stale row is removed reap-only (BPH-A4), so one that answers after
  // all is named and left running (see `clearCompletedPlan`). Paused, out-of-memory and restarted rows
  // are not in it (BPH-S3): they resume, so each is removed on its own, or its group by its own button.
  const clearPlan = clearCompletedPlan(projectRows.filter((r) => !pauseGroups.restarted.includes(r)));
  const clearable = clearPlan.targets;
  const clearEnded = async (plan: ClearCompletedPlan): Promise<void> => {
    const { targets } = plan;
    if (clearing || targets.length === 0) return;
    const n = targets.length;
    setClearing(true);
    try {
      const ok = await confirm({ title: plan.title, body: plan.body, confirmLabel: "Remove" });
      if (!ok) return;
      const failed: string[] = [];
      const alive: string[] = [];
      for (const { id, stale } of targets) {
        try {
          // A stale row is removed reap-only (BPH-A4): a holder that answers after all is left running.
          await killTerm(id, undefined, { reapOnly: stale });
        } catch (e) {
          if (isNotStale(e)) alive.push(id);
          else failed.push(id);
        }
      }
      refresh();
      const removed = n - failed.length - alive.length;
      if (failed.length === 0 && alive.length === 0) toast.ok(`Removed ${n} of ${n}`);
      else {
        const parts = [`Removed ${removed} of ${n}`];
        if (alive.length > 0) {
          const verb = alive.length === 1 ? "is" : "are";
          parts.push(`${alive.join(", ")} answered and ${verb} still running (left alone)`);
        }
        if (failed.length > 0) parts.push(`could not remove ${failed.join(", ")}`);
        toast.err(parts.join("; "));
      }
    } finally {
      setClearing(false);
    }
  };
  // The key is the chip's identity (its kind and value), never its URL: the URL changes with every
  // filter, and a chip that remounted on activation would drop the keyboard focus it holds.
  const chip = (kind: "project" | "group" | "harness", label: string, to: string, on: boolean): ReactElement => (
    <Link
      key={`${kind}:${label}`}
      to={to}
      className={`kb-hub__chip${on ? " is-on" : ""}`}
      aria-current={on ? "true" : undefined}
      data-testid="hub-chip"
    >
      {kind !== "harness" ? (
        <>
          <Icon.Folder aria-hidden="true" width={14} height={14} />
          {/* A directory name in a right-to-left script reads in its own direction. */}
          <span dir="auto">{label}</span>
        </>
      ) : (
        label
      )}
    </Link>
  );
  const fabHidden = launchOpen || menuOpen || busyIds.size > 0 || (choosing && state === null);
  const shortList = rows.length <= 3;

  const needsPill = (
    <button
      key="needs"
      type="button"
      className={`kb-hub__chip kb-hub__chip--needs kb-hub__chip--pill${filter.needs ? " is-on" : ""}`}
      data-testid="hub-needs-filter"
      aria-pressed={filter.needs}
      aria-label={`Needs you, ${needsCount}`}
      title="Needs you"
      onClick={() => navigate(buildHubUrl({ scope, filter: { ...filter, needs: !filter.needs } }))}
    >
      <Icon.Warn aria-hidden="true" width={14} height={14} />
      {phone ? null : <span aria-hidden="true">Needs you</span>}
      <span aria-hidden="true">{needsCount}</span>
    </button>
  );
  // On a phone a project is one chip among the filters. Elsewhere one button says what the window is about.
  const ofProject = scope !== null && "project" in scope ? scope.project : null;
  const ofGroup = scope !== null && "group" in scope ? scope.group : undefined;
  // An app of one group or project is about that one: no filter leads out of it.
  const ownApp = appScope() !== null;
  const projects = ownApp ? [] : options.projects;
  const projectTo = (p: string): string => buildHubUrl({ scope: ofProject === p ? null : { project: p }, filter });

  return (
    <section className={`kb-hub${phone ? " kb-hub--phone" : ""}`} data-testid="hub-page" aria-label="Terminals">
      <header className={`kb-hub__head${phone ? " kb-hub__head--phone" : ""}`}>
        <h1 className="kb-hub__title">{ownApp && phone ? <bdi>{facts.name ?? "Terminals"}</bdi> : "Terminals"}</h1>
        <ReviewDoor rows={all} />
        {phone ? null : <IdeasDoor />}
        {phone ? null : <CompareDoor />}
        {phone ? (
          <>
            {searchable ? (
              <button
                type="button"
                className="kb-hub__iconbtn"
                data-testid="hub-search-toggle"
                aria-label={SEARCH_LABEL}
                title={SEARCH_LABEL}
                aria-expanded={searchOpen !== false}
                onClick={() => {
                  if (searchOpen !== false) searchClosed();
                  setSearchOpen(searchOpen === false ? "icon" : false);
                }}
              >
                <Icon.Search aria-hidden="true" />
              </button>
            ) : null}
            <UploadEntry variant="icon" />
            <button
              ref={manyDoor}
              type="button"
              className="kb-hub__iconbtn"
              data-testid="hub-menu"
              aria-label="More"
              title="More"
              aria-haspopup="dialog"
              aria-expanded={menuOpen}
              onClick={() => setMenuOpen(true)}
            >
              <Icon.More aria-hidden="true" />
            </button>
          </>
        ) : (
          <>
            <TermLimitNote variant="hub" />
            {state === null && (choosing || all.some(canChoose)) ? <ManyDoor innerRef={manyDoor} /> : null}
            <UploadEntry variant="compact" />
            <button
              ref={newBtn}
              type="button"
              className="kb-hub__new"
              data-testid="hub-new"
              // Not `disabled`: it keeps the focus it may hold.
              aria-disabled={launching || undefined}
              onClick={openLaunch}
            >
              New session
            </button>
            <SavedLaunchMenu onLaunched={onLaunched} joins={ofGroup} />
            <HubMore />
          </>
        )}
      </header>
      {phone ? <PhoneAppNote name={facts.state === "open" ? facts.name : null} /> : null}
      <HubAsks />
      <TimerNews now={now} />
      <CloneNews />
      {searchable && (!phone || searchOpen !== false) ? <HubSearch rows={all} busy={busyElsewhere} autoFocus={phone && searchOpen === "icon"} /> : null}
      {state}
      {/* Without a terminal there is no filter to clear, so none applies. */}
      {searchable && terms.length === 0 ? <ElsewhereGroup scope={scope} now={now} phone={phone} /> : null}
      {state === null && (
      <>
      {emptyScope === null ? (
        <div className="kb-hub__tally" data-testid="hub-tally">
          <RunTally counts={tally} label="Terminals by state" />
        </div>
      ) : null}
      <PressureStrip rows={all} phone={phone} />
      <TurnsStrip now={now} rows={all} />
      <PlanLimitsStrip now={now} rows={all} />
      {round !== undefined && boxed.length > 0 ? (
        <RestartBox
          round={round}
          rows={boxed}
          inside={insideIds}
          freeBytes={mem?.mem_available_bytes ?? null}
          now={now}
          phone={phone}
          onGone={() => newBtn.current?.focus()}
          foot={<AloneSwitch />}
        />
      ) : null}
      <nav className="kb-hub__filters" aria-label="Filter terminals">
        {needsPill}
        {phone && (projects.length > 0 || options.harnesses.filter(isLaunchHarness).length > 0) ? (
          <span className="kb-hub__sep" aria-hidden="true" />
        ) : null}
        {phone ? (
          <>
            {projects.map((p) => chip("project", p, projectTo(p), ofProject === p))}
            {ownApp || ofGroup === undefined || facts.name === null ? null : chip("group", facts.name, buildHubUrl({ scope: null, filter }), true)}
          </>
        ) : (
          <ScopeChoice rows={all} inside={inside} currentId={null} filter={filter} />
        )}
        {phone && projects.length > 0 && options.harnesses.filter(isLaunchHarness).length > 0 ? (
          <span className="kb-hub__sep" aria-hidden="true" />
        ) : null}
        {options.harnesses.filter(isLaunchHarness).map((h) =>
          chip(
            "harness",
            h,
            buildHubUrl({ scope, filter: { ...filter, harness: filter.harness === h ? null : h } }),
            filter.harness === h,
          ),
        )}
      </nav>
      {scope === null || phone ? null : <ElsewhereLine outside={outside} onPage={[]} />}
      {emptyScope !== null ? (
        emptyScope
      ) : rows.length === 0 ? (
        <div data-testid="hub-no-match">
          <StateCard
            kind="empty"
            title="No terminals match"
            reason={filtered ? "No terminal matches these filters." : undefined}
            actions={[{ label: "Clear filters", key: "clear", onClick: () => navigate(buildHubUrl({ scope: phone ? null : scope })) }]}
          />
        </div>
      ) : (
        // A row is drawn once for its facts, and its links carry the choice: another one draws every row anew.
        <Fragment key={scopeId}>
          {restartedRows.length > 0 ? (
            <RestartedGroup
              rows={restartedRows}
              busy={clearing}
              onRemoveAll={() =>
                void clearEnded({
                  ...clearCompletedPlan(restartedRows),
                  title: pauseCopy.dropRestartedTitle(restartedRows.length),
                  body: pauseCopy.dropRestartedBody,
                })
              }
            >
              {restartedRows.map((r) => (
                <HubItem key={r.term.id} row={r} {...itemProps} />
              ))}
            </RestartedGroup>
          ) : null}
          <BlockOrderContext value={blockOrder}>
            <div ref={groupsRef} className="kb-hub__groups" data-testid="hub-groups" onKeyDown={blockMoveKey} {...blocksMoving}>
              {groups.map((g) => (
                <HubGroupSection
                  key={g.key}
                  group={g}
                  board={g.named === null ? boardOf(g, slates) : null}
                  now={now}
                  phone={phone}
                  onBusy={markBusy}
                  onNew={launchIn}
                />
              ))}
            </div>
          </BlockOrderContext>
        </Fragment>
      )}
      {/* Its own place in the tree: a filter that hides every terminal does not undo what was opened here. */}
      <ElsewhereGroup terms={terms} filter={filter} scope={scope} now={now} phone={phone} />
      {rows.length === 0 ? null : (
        <Fragment key={`${scopeId} more`}>
          {pausedRows.length > 0 && (
            <details
              className="kb-pause__group kb-hub__ended"
              data-testid="hub-paused"
              data-kind="paused"
              open={pausedGroupOpen(pausedRows, now)}
            >
              <summary>
                {phone ? <Icon.Chevron className="kb-hub__chev" aria-hidden="true" width={14} height={14} /> : null}
                <span>{pauseCopy.groupPaused(pausedRows.length)}</span>
                {offerResumeAll ? (
                  <button
                    type="button"
                    className="kb-pause__keep kb-pause__all"
                    data-testid="hub-resume-all"
                    disabled={pauseActions.all.running}
                    onClick={(e) => {
                      // A button inside <summary> must not toggle the group.
                      e.preventDefault();
                      e.stopPropagation();
                      void pauseActions.resumeAll(resumeTargets, () => memCalm.current);
                    }}
                  >
                    {pauseActions.all.running
                      ? pauseCopy.resumeAllBusy(pauseActions.all.done, pauseActions.all.total)
                      : pauseCopy.resumeAll(resumeTargets.length)}
                  </button>
                ) : null}
              </summary>
              <ul className="kb-hub__list">
                {pausedRows.map((r) => (
                  <HubItem key={r.term.id} row={r} {...itemProps} />
                ))}
              </ul>
            </details>
          )}
          {killedRows.length > 0 && (
            <details className="kb-pause__group kb-hub__ended" data-testid="hub-killed" data-kind="killed" open>
              <summary>
                {phone ? <Icon.Chevron className="kb-hub__chev" aria-hidden="true" width={14} height={14} /> : null}
                <Icon.Warn aria-hidden="true" width={14} height={14} />
                <span>{pauseCopy.groupKilled(killedRows.length)}</span>
              </summary>
              <ul className="kb-hub__list">
                {killedRows.map((r) => (
                  <HubItem key={r.term.id} row={r} {...itemProps} offHint={offHint} />
                ))}
              </ul>
            </details>
          )}
          {phone && clearable.length === 0 ? null : (
            <div className="kb-hub__tools" data-testid="hub-tools">
              {phone ? null : <EndAllLive rows={rows} admitted filtered={filtered} onDone={refresh} />}
              {clearable.length > 0 && (
                <button
                  type="button"
                  className="kb-hub__clear"
                  data-testid="hub-clear-ended"
                  disabled={clearing}
                  onClick={() => void clearEnded(clearPlan)}
                >
                  <Icon.Trash aria-hidden="true" />
                  <span>Clear ended</span>
                </button>
              )}
            </div>
          )}
          {phone ? null : (
            <p className="kb-hub__note" data-testid="hub-prefs-note">
              {terms.some((t) => t.label !== undefined)
                ? "Labels and pins are the same on every device."
                : "Labels and pins stay in this browser."}
            </p>
          )}
        </Fragment>
      )}
      </>
      )}
      {state === null && choosing ? (
        <ManyBar rows={all} shown={rows} phone={phone} onLeave={() => manyDoor.current?.focus()} />
      ) : null}
      {phone ? (
        <HubFab innerRef={newBtn} extended={state !== null || shortList} hidden={fabHidden} onClick={openLaunch} />
      ) : null}
      {phone && menuOpen ? (
        <HubMenuSheet rows={rows} filtered={filtered} onDone={refresh} onClose={() => setMenuOpen(false)} />
      ) : null}
      <LaunchDialog
        busy={busyElsewhere}
        open={launchOpen}
        admitted
        prefill={prefill}
        past={launchPast}
        group={launchGroup}
        joins={ofGroup}
        first={startsDoor(scope, inside, launchFrom)}
        onClose={closeLaunch}
        onLaunched={onLaunched}
      />
    </section>
  );
}

/** The list of terminals by its key, as on the page of a terminal. */
function JumpHere(): ReactElement {
  return <TermSwitcher currentId={null} keyOnly sheet={useIsMobile()} />;
}

export default function TerminalsPageRoute(): ReactElement {
  const identity = useIdentity();
  if (identity === null) return <StateCard kind="loading" title="Loading terminals" />;
  if (identity.terminal_admitted !== true) {
    return (
      <div className="kb-page kb-page--pad">
        <StateCard
          kind="refused"
          headingLevel={1}
          title="Terminals are not enabled"
          reason="Either terminals are off in this daemon's config ([terminal] enabled), or the daemon does not accept them from this browser."
        />
      </div>
    );
  }
  return (
    <PullsProvider>
      <TurnsProvider>
        <HubList />
        <JumpHere />
      </TurnsProvider>
    </PullsProvider>
  );
}
