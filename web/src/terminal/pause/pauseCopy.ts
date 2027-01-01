// BPH-S3 — ALL the words of "Pause to free memory", in one file so a translation can follow.
//
// Copy is design.md section 9, verbatim, and is the golden of `pauseCopy.test.ts`. Rules the design
// states and this file keeps: the user-facing word is "Paused" (never killed, suspended, hibernated or
// parked, except that the host's own out-of-memory killer is named as what it is); three words, three
// tones (Paused is calm, Stopped by the out-of-memory killer is a warning, Ended is neutral); the
// meaning is always in words, never in colour alone. Formatting helpers are pure and total.

import type { TermPauseVeto } from "../../api/generated/TermPauseVeto";
import type { TermResumeUnavailable } from "../../api/generated/TermResumeUnavailable";

/** Bytes as the design writes them: "4.5 GB", "812 MB". Decimal digits only above 1 GB; "" for a non-number. */
export function formatBytes(bytes: number | null | undefined): string {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes < 0) return "";
  const GB = 1024 ** 3;
  const MB = 1024 ** 2;
  if (bytes >= GB) return `${(Math.round((bytes / GB) * 10) / 10).toString()} GB`;
  return `${Math.max(1, Math.round(bytes / MB))} MB`;
}

/** "47 min", "2 h", "2 h 10 min", "20 s". "" for a non-number. */
export function formatIdle(secs: number | null | undefined): string {
  if (typeof secs !== "number" || !Number.isFinite(secs) || secs < 0) return "";
  if (secs < 60) return `${Math.floor(secs)} s`;
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins} min`;
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  return m === 0 ? `${h} h` : `${h} h ${m} min`;
}

/** Local "HH:MM" of a unix second; "" for 0 or a non-number. */
export function formatClock(unix: number | null | undefined): string {
  if (typeof unix !== "number" || !Number.isFinite(unix) || unix <= 0) return "";
  const d = new Date(unix * 1000);
  const p = (n: number): string => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}`;
}

const join = (parts: readonly string[]): string => parts.filter((p) => p !== "").join(" · ");

/** A unix second as "14:20" today and "Dec 23, 14:20" on any other day; "" for 0 or a non-number. */
export function formatWhen(unix: number | null | undefined, nowMs: number): string {
  const clock = formatClock(unix);
  if (clock === "" || typeof unix !== "number") return "";
  const d = new Date(unix * 1000);
  if (d.toDateString() === new Date(nowMs).toDateString()) return clock;
  return `${d.toLocaleDateString("en-US", { month: "short", day: "numeric" })}, ${clock}`;
}

/** The typed reason a Resume was refused, in the card's words. */
const UNAVAILABLE_WORDS: Record<TermResumeUnavailable, string> = {
  no_sid: "kb does not know which session ran in it",
  harness_unsupported: "what ran in it has no session",
  cwd_missing: "its folder no longer exists",
  sid_unverified: "its session id could not be verified",
  record_lost: "kb no longer has the record of it",
  already_open: "its session runs somewhere else already",
  unknown: "the reason is not known",
};

export const pauseCopy = {
  // The three words.
  paused: "Paused to free memory",
  killed: "Stopped by the out-of-memory killer",
  ended: "Ended",
  sessionEnded: "Session ended",

  // 9.1 Hub groups.
  groupPaused: (n: number): string => `Paused to free memory (${n})`,
  groupKilled: (n: number): string => `Stopped by the out-of-memory killer (${n})`,
  groupEnded: (n: number): string => `Ended (${n})`,
  resumeAll: (n: number): string => `Resume all (${n})`,
  resumeAllBusy: (done: number, n: number): string => `Resuming ${done} of ${n}`,
  resumeAllDone: (n: number): string => `Resumed ${n} of ${n}`,
  resumeAllPartial: (ok: number, n: number): string => `Resumed ${ok} of ${n}`,

  // Terminals that were open when the machine restarted, or when the login they ran under ended: the words fit both.
  groupRestarted: (n: number): string => (n === 1 ? "1 terminal was open" : `${n} terminals were open`),
  restartNote: "The conversations are all there. A server or a build that ran inside a terminal does not come back.",
  restartedLine: (when: string): string => (when === "" ? "Closed by a restart or a log out" : `Closed by a restart or a log out, ${when}`),
  reopenAll: (n: number): string => `Reopen all (${n})`,
  reopening: (done: number, n: number): string => `Reopening ${done} of ${n}`,
  reopened: (n: number): string => (n === 1 ? "Reopened 1 terminal" : `Reopened ${n} terminals`),
  reopenedPartly: (ok: number, n: number, why: string): string => `Reopened ${ok} of ${n}. ${why}`,
  dropRestarted: "Remove all",
  dropRestartedTitle: (n: number): string => `Remove ${n} ${n === 1 ? "terminal" : "terminals"}`,
  dropRestartedBody: "They leave this list. Their conversations stay in Sessions and can still be resumed from there.",

  // 9.1 Rows.
  pausedLine: (clock: string, idle: string, freed: string): string =>
    join([clock === "" ? "Paused" : `Paused ${clock}`, idle === "" ? "" : `idle ${idle}`, freed === "" ? "" : `freed about ${freed}`]),
  killedLine: (clock: string, used: string): string =>
    join([clock === "" ? "Stopped by the out-of-memory killer" : `Stopped by the out-of-memory killer ${clock}`, used === "" ? "" : `was using ${used}`]),
  turnOnHint: "Turn on automatic pausing in Settings so idle sessions make room first.",
  resume: "Resume",
  resuming: "Resuming...",
  remove: "Remove",
  openConversation: "Open conversation",
  keepRunning: "Keep running",
  keptRunning: "Kept running",
  stopKeeping: "Stop keeping running",
  pauseNow: "Pause now",
  pauseMenu: "Pause to free memory",
  pauseMenuHint: (freed: string): string => (freed === "" ? "" : `frees about ${freed}`),
  pauseConfirmTitle: "Pause a working session?",
  pauseConfirmBody:
    "It is working right now. It will be stopped and you can resume it later. Running tasks inside it are lost.",
  pauseConfirmLabel: "Pause",
  unsavedConfirmTitle: "Pause a session that is not saved?",
  /** When the daemon knows it and this page does not yet. */
  unsavedConfirmBody:
    "It is not saved any more. What was said since then does not come back with Resume. Have it write what matters to a file first.",
  unsavedConfirmLabel: "Pause and lose it",
  pausingIn: (secs: number): string => `Pausing in ${Math.max(0, Math.ceil(secs))} s to free memory`,
  pausing: "Pausing to free memory",
  keep: "Keep",

  // 9.1 Pressure strip.
  stripCalm: (usedPct: number | null, free: string, sessions: number): string =>
    join([usedPct === null ? "Memory" : `Memory ${usedPct}% used`, free === "" ? "" : `${free} free`, `${sessions} ${sessions === 1 ? "session" : "sessions"}`]),
  stripRising: "Memory is getting tight",
  stripTightOn: "Memory is tight · pausing idle sessions",
  stripTightShowOnly: "Memory is tight · Show only mode, nothing is paused",
  stripTightOff: "Memory is tight",
  stripBrake: "Memory is still tight after several pauses. Pausing is on hold for a while.",
  atRisk: (name: string, bytes: string): string => `The machine may stop ${name}${bytes === "" ? "" : `, which holds ${bytes}`}. Pause it, and you can resume it later.`,
  atRiskUnsaved: (name: string, bytes: string, note: string): string =>
    `The machine may stop ${name}${bytes === "" ? "" : `, which holds ${bytes}`}. ${note}: have it write what matters to a file now.`,
  nearLimit: (name: string, used: string, limit: string): string => `${name} uses ${used} of the ${limit} it may use, and gets slower.`,
  // Who loads the machine: said only while it is busy. "other programs of yours" are many, so their verb is.
  load: {
    disks: "The disks are busy",
    processor: "The processor is busy",
    both: "The disks and the processor are busy",
    sentence: (what: string, who: string): string => (who === "" ? `${what}.` : `${what}: ${who}.`),
    calmAgain: "The machine is calm again.",
    container: (name: string): string => (name === "" ? "a container" : `a container (${name})`),
    service: (name: string): string => (name === "" ? "a service" : `the service ${name}`),
    own: "other programs of yours",
    reads: (many: boolean): string => (many ? "read" : "reads"),
    writes: (many: boolean): string => (many ? "write" : "writes"),
    uses: (many: boolean): string => (many ? "use" : "uses"),
    cores: (n: string): string => (n === "1" ? "1 core" : `${n} cores`),
    waits: "waits for the disk",
    expand: "Show who loads the machine",
    sheetTitle: "What loads the machine",
  },
  nextToPause: "Next to pause if memory gets tight",
  nextToPauseEmpty: "Nothing is queued to pause.",
  queueIdle: (idle: string): string => `idle ${idle}`,
  // One chip word per veto the daemon can name, plus "eligible"; a word this build does not know reads "not known".
  status: {
    eligible: "eligible",
    shell: "a shell",
    keep_running: "Keep running",
    already_paused: "already paused",
    not_observed: "not observed yet",
    working: "working",
    blocked: "waiting for you",
    needs_count: "needs a count from omp",
    background_running: "background tasks running",
    dispatch_in_flight: "a message is on its way",
    draft_queued: "has a draft queued",
    viewed: "open in a window",
    recently_active: "recently active",
    not_saved: "last turn not proved saved",
    too_new: "just started",
    recently_resumed: "just resumed",
    recently_refused: "could not be paused just now",
    no_resume: "cannot be resumed",
    small_gain: "would free little",
    unknown: "not known",
  } satisfies Record<TermPauseVeto | "eligible", string>,
  stripExpand: "Show what would pause next",
  stripCollapse: "Hide what would pause next",

  // 9.2 The ended card.
  cardTitle: {
    paused: "Paused to free memory",
    killed: "Stopped by the out-of-memory killer",
    restarted: "Closed by a restart or a log out",
    ended: "Session ended",
  },
  yourLastMessage: (text: string): string => `Your last message: "${text}"`,
  lastLine: (text: string): string => `Last line: "${text}"`,
  reasonPolicy: (idle: string, freed: string): string =>
    `${idle === "" ? "It was idle" : `It was idle for ${idle}`} and the machine was running low on memory, so kb stopped it to make room for other sessions.${freed === "" ? "" : ` Freed about ${freed}.`}`,
  reasonManual: (freed: string): string => `You paused it.${freed === "" ? "" : ` Freed about ${freed}.`}`,
  reasonKilled: (used: string): string =>
    `The host ran out of memory and chose this session.${used === "" ? "" : ` It was using ${used}.`}`,
  reasonRestarted: (when: string): string =>
    `It was open when the machine restarted or you logged out${when === "" ? "" : ` (${when})`}. The conversation is all there. A server or a build that ran inside it does not come back.`,
  reasonExited: (how: string): string => `It ${how}.`,
  dirtyCwd: (cwd: string): string => `It left uncommitted changes in ${cwd}.`,
  notClean: "It did not exit cleanly; the last turn may be incomplete.",
  resumeAnyway: "Resume anyway",
  tightCaption: "Memory is tight. Another idle session may pause to make room.",
  resumeLater: "Resume later",
  backToTerminals: "Back to terminals",
  readConversation: "Read the conversation",
  conversationBanner: "This session is paused. Resume to continue.",
  removeTitle: "Remove paused session",
  removeTitleEnded: "Remove this terminal",
  removeBody: "This clears the entry. The conversation stays in Sessions and can still be resumed from there.",
  removeConfirm: "Remove",
  startFresh: "Start fresh here",
  continueElsewhere: "Continue in a new terminal",
  chooseSession: "Choose its session",
  openItsTerminal: "Open its terminal",
  runnerTooOld: "The terminal runner is too old for this. Update the terminal runner, then try again.",
  couldNotResume: (why: string): string => `Could not resume: ${why}`,
  unavailable: (reason: TermResumeUnavailable | null): string => UNAVAILABLE_WORDS[reason ?? "unknown"],
  cwdMissing: "its folder no longer exists",
  announce: {
    paused: "Paused to free memory, resume available",
    killed: "Stopped by the out-of-memory killer, resume available",
    restarted: "Closed by a restart or a log out",
    ended: "Session ended",
  },
  announceEndedResumable: "Session ended, resume available",
  announceRestartedResumable: "Closed by a restart or a log out, resume available",
  notAnswering: "Not answering",
  textKept: "Paused. Your text is kept. Resume to send it",

  // 9.3 Notifications.
  notifyPaused: (name: string, freed: string): string =>
    `Paused to free memory: ${name}${freed === "" ? "" : ` · freed ${freed}`}`,
  notifyPausedMany: (n: number): string => `${n} idle sessions paused to free memory`,
  notifyKilled: (name: string, used: string): string =>
    `Stopped by the out-of-memory killer: ${name}${used === "" ? "" : ` (${used})`}`,
  notifyNothingIdle: "Memory is tight and nothing idle can be paused.",
  notifyWouldPause: (name: string, idle: string, size: string): string =>
    `Would pause: ${name}${idle === "" && size === "" ? "" : ` (${[idle === "" ? "" : `idle ${idle}`, size].filter((p) => p !== "").join(", ")})`}`,
  notifyAction: { resume: "Resume", show: "Show", pauseIt: "Pause it", notThisOne: "Not this one" },
  tabBarKilled: (n: number): string => `Terminals, ${n} stopped by the out-of-memory killer`,

  // 9.4 Settings > Terminals > Memory.
  settings: {
    title: "Memory",
    mode: "Free memory automatically",
    modeOff: "Off",
    modeShowOnly: "Show only",
    modeOn: "On",
    firstEnable: "Started in Show only. Choose On to pause idle sessions for real.",
    idle: "Pause a session after it has been idle for",
    idleChoices: [
      { secs: 900, label: "15 min" },
      { secs: 1800, label: "30 min" },
      { secs: 2700, label: "45 min" },
      { secs: 3600, label: "1 h" },
      { secs: 7200, label: "2 h" },
    ],
    preset: "Start pausing when memory is",
    presetEarly: "Early",
    presetBalanced: "Balanced",
    presetLate: "Late",
    presetDetails: (psi: number, swap: number): string => `Pressure at ${psi}% or swap at ${swap}%.`,
    notify: "Notify me when a session pauses",
    help: "Only idle sessions are paused, never ones that are working or waiting for you. Resume any of them in one tap.",
    footer: "Terminals are never limited in number.",
    wouldPause: (n: number): string => `Would have paused ${n} ${n === 1 ? "session" : "sessions"} this week.`,
    lastActs: "Last acts",
    outcome: { paused: "paused", would_pause: "would pause", cancelled: "cancelled", failed: "failed", unknown: "not known" },
    saveFailed: "Not saved",
    harness: "Automatic pausing: Claude. omp and codex are manual only until they report running subagents.",
    save: "Save",
    saving: "Saving",
    saved: "Saved",
    loadFailed: "Cannot read the daemon settings.",
  },

  // 9.5 Dispatch board.
  dispatchChip: "Paused",
  dispatchTargetPaused: "Target is paused to free memory. Resume it to deliver.",
  resumeAndSend: "Resume and send",
  notNow: "Not now",

  // 9.6 Phone.
  stripSheetTitle: "Memory",
  moreSheetTitle: (name: string): string => `${name} actions`,
} as const;
