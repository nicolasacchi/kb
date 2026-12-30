// TERMNOTIFY - mounted once at the app root beside the toast surface. Joins the
// existing terminals + live-status queries (no new fetch, stream or query key),
// derives attention events with the pure core and raises toasts (and, when the
// operator opted in and the tab is hidden, a browser Notification). A notice of
// a question goes when that question is over, wherever it was answered.

import { useContext, useEffect, useRef, useState, type ReactElement } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { useLocation, useNavigate } from "react-router-dom";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useSnoozedRows } from "../../hooks/useSnoozedRows";
import { AGENTS_WAIT_SECS, awaitsAgents } from "../../lib/liveSessionLanes";
import { useNotifyTerms } from "./useNotifyTerms";
import { dismissToast, toast } from "../../lib/toast";
import { toQuestion } from "../agentAsks";
import { askFacts, termAsks, termState } from "../asks";
import { joinHub, parseHubUrl } from "../hub/termHub";
import { useTermPrefs } from "../hub/useTermPrefs";
import { askFocus } from "../focusIntent";
import { openTerminal, seenTerminals, useSplitPage } from "../split/splitPage";
import { MAX_INDIVIDUAL, NONE_VIEWED, deriveAttention, holdStale, keepAsked, transitions, type AttnRow } from "./derive";
import { setMarks, __resetMarks, type TermMarks } from "./attention";
import { contextTag, contextText, eventLabel, eventTag, eventText, eventUrl, groupLabel, toldTag, toldText } from "./notifyText";
import { contextStep, getContextLimit } from "./contextFull";
import { getNotifyPref } from "./notifyPref";
import { setExtraAttention } from "../../hooks/useDocumentTitle";
import { finishedUnseenCount } from "./attentionCount";
import { findSwRegistration, markNotifyConstructorBroken, notifySupport } from "./notifySupport";
import { PauseNotifier } from "../pause/usePauseNotifications";
import { QuietReader } from "../push/QuietReader";
import { closeAnswered, type AskPass } from "./workerNotices";
import { mayRing } from "../push/quietHours";
import { toldSince, toldStep } from "../told/toldModel";

/** A notice of a question that this page raised. */
interface Shown {
  /** The terminals it speaks of: one, or those of a burst. */
  terms: readonly string[];
  /** When the question of its one terminal was asked. */
  asked: number | undefined;
  toast: number | undefined;
  os: Notification | null;
}

/** By then a page that came back has read its rows again. */
const RETURN_SWEEP_MS = 2_000;

function hidden(): boolean {
  return typeof document !== "undefined" && document.hidden === true;
}

export default function NotifyHost(): ReactElement | null {
  const admitted = useIdentity()?.terminal_admitted === true;
  const { terms, isLoading, isError } = useNotifyTerms(admitted);
  const { rows: live, loading: liveLoading } = useLiveSessions();
  const { snoozed } = useSnoozedRows(live);
  // The operator's labels and pins, read from storage once per change (not once per pass below).
  const prefs = useTermPrefs();
  const { pathname } = useLocation();
  const navigate = useNavigate();
  const [vis, setVis] = useState(0);
  useEffect(() => {
    const on = () => setVis((n) => n + 1);
    document.addEventListener("visibilitychange", on);
    return () => document.removeEventListener("visibilitychange", on);
  }, []);
  const prevRef = useRef<readonly AttnRow[] | null>(null);
  const finishedRef = useRef<Set<string>>(new Set());
  // The sessions whose context was named as almost full (contextFull.ts).
  const fullRef = useRef<ReadonlySet<string> | null>(null);
  // The newest line each session told (told/toldModel.ts).
  const toldRef = useRef<ReadonlyMap<string, string> | null>(null);
  const shownRef = useRef<Shown[]>([]);
  // The pass that looked last at what the service worker shows, by `vis`; and who asked in the pass before.
  const sweptRef = useRef(-1);
  // Null until a pass had both reads: before that nobody knows who asks.
  const askingRef = useRef<AskPass | null>(null);
  const qc = useContext(QueryClientContext);
  const navRef = useRef(navigate);
  navRef.current = navigate;

  // NOTIFYWIRE: the finished-unseen count rides the tab title / app badge on top of
  // the blocked count; leaving the app root drops it.
  useEffect(() => () => setExtraAttention(0), []);

  // BGDONE: a harness that never wakes sends nothing more, so the end of the hour is a pass of its own.
  useEffect(() => {
    const now = Date.now() / 1000;
    const due = live.filter((r) => awaitsAgents(r, now)).map((r) => r.since_unix + AGENTS_WAIT_SECS);
    if (due.length === 0) return undefined;
    const timer = window.setTimeout(() => setVis((n) => n + 1), (Math.min(...due) - now) * 1000 + 500);
    return () => window.clearTimeout(timer);
  }, [live, vis]);

  // `settled`: both reads delivered. A loading/errored refetch is NOT a reason to
  // forget: only a non-admitted state resets; a failed poll keeps every mark.
  const settled = !isLoading && !isError && !liveLoading;

  // What the service worker shows is looked at once more for a page that came back, when its rows were read again: an
  // answer that changed no row of this page runs no pass.
  useEffect(() => {
    if (!admitted || !settled || hidden()) return undefined;
    const timer = window.setTimeout(() => {
      if (askingRef.current !== null) void closeAnswered(qc, askingRef.current);
    }, RETURN_SWEEP_MS);
    return () => window.clearTimeout(timer);
  }, [admitted, settled, vis, qc]);

  // BPH-S3: pause and out-of-memory-kill notices ride the same rows (no new stream, one finite-stale read).
  // Mounted only under a query client (a bare unit mount of this host has none).
  const hasQueryClient = qc !== undefined;
  const pageId = parseHubUrl(pathname, "").id ?? legacyId(pathname);
  const split = useSplitPage();

  useEffect(() => {
    if (!admitted) {
      prevRef.current = null;
      finishedRef.current = new Set();
      fullRef.current = null;
      toldRef.current = null;
      for (const n of shownRef.current.splice(0)) takeAway(n);
      askingRef.current = null;
      __resetMarks();
      setExtraAttention(0);
      return;
    }
    if (!settled) return;
    // A holder that missed one probe is stale for this read and may answer the next. Such a read is not an
    // ending: nothing is raised or forgotten for it, and its last real row stays the baseline (derive.ts
    // `holdStale`). Only a dead pane or an `ended` fact (BPH-S3) ends a terminal here.
    const stale = new Set<string>();
    // The operator's hub labels name a terminal in toasts exactly as they do in the hub (label, else title).
    const joined = joinHub(terms, live, prefs);
    const read: AttnRow[] = joined.map((h) => {
      // BPH-S3: a row with an `ended` fact (paused, or killed for memory) is known over, not a missed probe.
      if (h.term.stale && !h.term.pane_dead && h.term.ended === undefined) stale.add(h.term.id);
      return {
        termId: h.term.id,
        sid: h.term.session_id ?? null,
        state: termState(h.term, h.live),
        // SNOOZE: a snoozed session asks nobody: no toast, no OS notification, no `asks` mark until it wakes.
        blocked:
          !snoozed.has(h.term.session_id ?? h.live?.session_id ?? "") && termAsks(h.term, h.live),
        askedAt: h.live?.blocked === true ? h.live.blocked_since_unix : undefined,
        stopped: askFacts(h.live).stopped,
        agents: h.live !== null && awaitsAgents(h.live, Date.now() / 1000),
        // BPH-S3: a paused or killed terminal has no pane; it is ended all the same and never notifies as "finished".
        ended: h.term.pane_dead || h.term.ended !== undefined,
        title: h.title,
        project: h.project,
      };
    });
    const rows = keepAsked(prevRef.current, holdStale(prevRef.current, read, stale), snoozed);
    const isHidden = hidden();
    // Both terminals of a page that shows two; one that another one's full screen covers is not seen.
    const viewed = isHidden ? NONE_VIEWED : seenTerminals(split, pageId);
    const { events } = deriveAttention(prevRef.current, rows, viewed);
    // Marks: finished-unseen set by finished events (also those behind a summary),
    // cleared on viewing while visible or when the terminal ends/disappears.
    const fin = finishedRef.current;
    const ids = new Map(rows.map((r) => [r.termId, r]));
    const changed = transitions(prevRef.current, rows, viewed);
    for (const e of changed) {
      if (e.kind === "finished") fin.add(e.termId);
    }
    for (const id of [...fin]) {
      const r = ids.get(id);
      // An unbound terminal's only signal IS its dead pane, so that mark outlives it until opened.
      if (r === undefined || (r.ended && r.sid !== null) || viewed.has(id)) fin.delete(id);
    }
    const next: Record<string, { asks: boolean; finishedUnseen: boolean }> = {};
    for (const r of rows) {
      // A stale terminal shows no ask while it does not answer (it cannot be answered either); the ask
      // is back, without a second toast, with the first read that finds it alive and still blocked.
      const asks = r.blocked && r.sid !== null && !r.ended && !stale.has(r.termId);
      const fu = fin.has(r.termId);
      if (asks || fu) next[r.termId] = { asks, finishedUnseen: fu };
    }
    setMarks(next as TermMarks);
    setExtraAttention(finishedUnseenCount(next as TermMarks));
    prevRef.current = rows;

    // A notice of a question that is over, was followed by another one, or is on the screen now has nothing to say.
    const says = (n: Shown, id: string): boolean => {
      const row = ids.get(id);
      if (row === undefined || !row.blocked || row.ended || viewed.has(id)) return false;
      return n.asked === undefined || row.asked === undefined || row.asked <= n.asked;
    };
    shownRef.current = shownRef.current.filter((n) => {
      if (n.terms.some((id) => says(n, id))) return true;
      takeAway(n);
      return false;
    });
    // Those the service worker shows are known to it alone. It is asked when a question ended, and when a page that
    // was away comes back; a snoozed question and a terminal that did not answer this read count as asking.
    const asking = new Set(
      joined.filter((h) => stale.has(h.term.id) || (!h.term.pane_dead && h.term.ended === undefined && termAsks(h.term, h.live))).map((h) => h.term.id),
    );
    const pass: AskPass = { asking, terms: new Set(joined.map((h) => h.term.id)) };
    if (sweptRef.current !== vis || [...(askingRef.current?.asking ?? [])].some((id) => !asking.has(id))) void closeAnswered(qc, pass);
    sweptRef.current = vis;
    askingRef.current = pass;

    const wantOs = isHidden && getNotifyPref() && osGranted();
    for (const e of events) {
      const text = eventText(e);
      const go = (): void => {
        if (e.kind === "summary") return void navRef.current(eventUrl(e));
        const there = (): void => {
          askFocus(e.termId);
          openTerminal(navRef.current, e.termId);
        };
        if (e.kind === "asks") toQuestion(qc, e.termId, there);
        else there();
      };
      const id = toast.info(text, { label: eventLabel(e), onClick: go });
      const question = e.kind === "summary" ? e.asks > 0 : e.kind === "asks";
      const os = wantOs && mayRing(question) ? osNotify(eventTag(e), text, e.kind === "summary" ? null : e.termId, go, e.kind) : null;
      // A burst that tells of a finished turn as well stays: that part of it is still so.
      if (!question || (e.kind === "summary" && e.finished > 0)) continue;
      const of = e.kind === "summary" ? changed.map((c) => c.termId) : [e.termId];
      shownRef.current.push({ terms: of, asked: of.length === 1 ? ids.get(of[0])?.asked : undefined, toast: id, os });
    }

    /** One notice for one terminal, or for a burst of `count`. */
    const announce = (one: string | null, count: number, text: string, label: string | null, tag: string): void => {
      const go = (): void => {
        if (one === null) return void navRef.current(eventUrl({ kind: "summary", count, asks: 0, finished: 0 }));
        askFocus(one);
        openTerminal(navRef.current, one);
      };
      toast.info(text, label === null ? undefined : { label, onClick: go });
      if (wantOs && mayRing(false)) osNotify(tag, text, one, go);
    };

    // The device shows no notification while this page is in front (push-sw.js), so every line gets its toast, that
    // of the terminal on screen too: looking at it takes the line off the rows.
    const told = toldStep(
      toldRef.current,
      joined.flatMap((h) => {
        const sid = h.term.session_id;
        const line = sid ? toldSince(h.live, null) : null;
        if (!sid || line === null || h.term.pane_dead || h.term.ended !== undefined) return [];
        return [{ ...line, sid, termId: h.term.id, title: h.title, project: h.project }];
      }),
    );
    toldRef.current = told.seen;
    for (const group of told.fresh.length > MAX_INDIVIDUAL ? [told.fresh] : told.fresh.map((r) => [r])) {
      const one = group.length === 1 ? group[0].termId : null;
      // There is nowhere to go from the terminal itself; a button keeps the toast long enough to read the line.
      if (one !== null && viewed.has(one)) toast.info(toldText(group), { label: "OK", onClick: () => undefined });
      else announce(one, group.length, toldText(group), groupLabel(group), toldTag(group));
    }

    const context = contextStep(
      fullRef.current,
      joined.flatMap((h) => {
        const sid = h.term.session_id;
        // BPH-S3: a paused or killed terminal is over like a dead pane: no context notice for it.
        if (!sid || h.term.pane_dead || h.term.ended !== undefined) return [];
        return [{ sid, termId: h.term.id, title: h.title, project: h.project, pct: h.activity.contextPct }];
      }),
      getContextLimit(),
    );
    fullRef.current = context.told;
    // The terminal on screen is named too: its bar only changes colour.
    for (const group of context.full.length > MAX_INDIVIDUAL ? [context.full] : context.full.map((r) => [r])) {
      const one = group.length === 1 ? group[0].termId : null;
      const label = one !== null && viewed.has(one) ? null : groupLabel(group);
      announce(one, group.length, contextText(group), label, contextTag(group));
    }
    // `prefs` is a dependency for the names only: a rename re-derives against the same states, which is no event.
  }, [admitted, settled, terms, live, split, pageId, vis, snoozed, prefs, qc]);

  if (!hasQueryClient || !admitted) return null;
  return (
    <>
      <PauseNotifier settled={settled} terms={terms} live={live} />
      {getNotifyPref() ? <QuietReader /> : null}
    </>
  );
}

function legacyId(pathname: string): string | null {
  const m = /^\/term\/([a-z0-9][a-z0-9-]{0,31})\/?$/.exec(pathname);
  return m ? m[1] : null;
}

function osGranted(): boolean {
  return typeof Notification !== "undefined" && Notification.permission === "granted";
}

/** Take a notice off the page and off the desktop. */
function takeAway(n: Shown): void {
  if (n.toast !== undefined) dismissToast(n.toast);
  n.os?.close?.();
}

/**
 * `term`: what a tap opens where only the service worker can show it (`push-sw.js`); `go` elsewhere. `kind`: what the
 * worker's notice speaks of. The notice, where the page itself shows it.
 */
function osNotify(tag: string, body: string, term: string | null, go: () => void, kind?: string): Notification | null {
  const support = notifySupport();
  if (support === "ok") {
    try {
      const n = new Notification("kb terminal", { body, tag });
      n.onclick = () => {
        try {
          window.focus();
        } catch {
          // ignore
        }
        go();
        n.close?.();
      };
      return n;
    } catch {
      // Android Chrome throws "Illegal constructor": remember it, never retry; the
      // toast, banner and tab title still carry the event.
      markNotifyConstructorBroken();
    }
    return null;
  }
  if (support === "needs-sw") {
    // Best effort: there is a registration only while push messages are on here.
    void findSwRegistration().then(
      (reg) => {
        try {
          void reg?.showNotification("kb terminal", { body, tag, data: { term, ...(kind === undefined ? {} : { kind, at: Date.now() }) } });
        } catch {
          // ignore
        }
      },
      () => {},
    );
  }
  return null;
}
