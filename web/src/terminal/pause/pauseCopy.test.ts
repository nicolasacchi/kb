// BPH-S3 — the golden strings of design.md section 9, character for character, and the formatters.
// A change here is a change of what the operator reads: it must be a decision, not a drive-by.
import { describe, expect, it } from "vitest";
import { formatBytes, formatClock, formatIdle, pauseCopy } from "./pauseCopy";

const GB = 1024 ** 3;
const MB = 1024 ** 2;

describe("formatters", () => {
  it("bytes read as the design writes them", () => {
    expect(formatBytes(4.5 * GB)).toBe("4.5 GB");
    expect(formatBytes(6.1 * GB)).toBe("6.1 GB");
    expect(formatBytes(18 * GB)).toBe("18 GB");
    expect(formatBytes(812 * MB)).toBe("812 MB");
    expect(formatBytes(10)).toBe("1 MB");
  });
  it("a value that is not a number is nothing, never NaN or null", () => {
    for (const v of [undefined, null, Number.NaN, -1, Number.POSITIVE_INFINITY]) {
      expect(formatBytes(v as never)).toBe("");
      expect(formatIdle(v as never)).toBe("");
      expect(formatClock(v as never)).toBe("");
    }
    expect(formatClock(0)).toBe("");
  });
  it("idle reads as hours and minutes", () => {
    expect(formatIdle(20)).toBe("20 s");
    expect(formatIdle(47 * 60)).toBe("47 min");
    expect(formatIdle(2 * 3600)).toBe("2 h");
    expect(formatIdle(2 * 3600 + 10 * 60)).toBe("2 h 10 min");
  });
  it("the clock is the local HH:MM", () => {
    const d = new Date(2026, 11, 23, 14, 20, 0);
    expect(formatClock(Math.floor(d.getTime() / 1000))).toBe("14:20");
  });
});

describe("section 9.1 hub copy", () => {
  it("group headers", () => {
    expect(pauseCopy.groupPaused(3)).toBe("Paused to free memory (3)");
    expect(pauseCopy.groupKilled(1)).toBe("Stopped by the out-of-memory killer (1)");
    expect(pauseCopy.groupEnded(2)).toBe("Ended (2)");
    expect(pauseCopy.resumeAll(3)).toBe("Resume all (3)");
  });
  it("paused and killed rows", () => {
    expect(pauseCopy.pausedLine("14:20", "2 h 10 min", "4.5 GB")).toBe("Paused 14:20 · idle 2 h 10 min · freed about 4.5 GB");
    expect(pauseCopy.killedLine("14:22", "6.1 GB")).toBe("Stopped by the out-of-memory killer 14:22 · was using 6.1 GB");
    expect(pauseCopy.turnOnHint).toBe("Turn on automatic pausing in Settings so idle sessions make room first.");
  });
  it("a row with missing facts drops the clause, never prints a blank or NaN", () => {
    expect(pauseCopy.pausedLine("", "", "")).toBe("Paused");
    expect(pauseCopy.killedLine("", "")).toBe("Stopped by the out-of-memory killer");
  });
  it("strip lines", () => {
    expect(pauseCopy.stripCalm(71, "18 GB", 12)).toBe("Memory 71% used · 18 GB free · 12 sessions");
    expect(pauseCopy.stripCalm(null, "18 GB", 1)).toBe("Memory · 18 GB free · 1 session");
    expect(pauseCopy.stripRising).toBe("Memory is getting tight");
    expect(pauseCopy.stripTightOn).toBe("Memory is tight · pausing idle sessions");
    expect(pauseCopy.stripTightShowOnly).toBe("Memory is tight · Show only mode, nothing is paused");
    expect(pauseCopy.nextToPause).toBe("Next to pause if memory gets tight");
    expect(pauseCopy.status).toEqual({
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
    });
  });
  it("menu and warn window", () => {
    expect(pauseCopy.keepRunning).toBe("Keep running");
    expect(pauseCopy.pauseMenu).toBe("Pause to free memory");
    expect(pauseCopy.pauseMenuHint("4.5 GB")).toBe("frees about 4.5 GB");
    expect(pauseCopy.pauseConfirmTitle).toBe("Pause a working session?");
    expect(pauseCopy.pauseConfirmBody).toBe(
      "It is working right now. It will be stopped and you can resume it later. Running tasks inside it are lost.",
    );
    expect(pauseCopy.pauseConfirmLabel).toBe("Pause");
    expect(pauseCopy.pausingIn(18)).toBe("Pausing in 18 s to free memory");
    expect(pauseCopy.keptRunning).toBe("Kept running");
  });
});

describe("section 9.2 the ended card", () => {
  it("titles and reasons", () => {
    expect(pauseCopy.cardTitle).toEqual({
      paused: "Paused to free memory",
      killed: "Stopped by the out-of-memory killer",
      restarted: "Closed by a restart or a log out",
      ended: "Session ended",
    });
    expect(pauseCopy.reasonPolicy("2 h 10 min", "4.5 GB")).toBe(
      "It was idle for 2 h 10 min and the machine was running low on memory, so kb stopped it to make room for other sessions. Freed about 4.5 GB.",
    );
    expect(pauseCopy.reasonManual("4.5 GB")).toBe("You paused it. Freed about 4.5 GB.");
    expect(pauseCopy.reasonKilled("6.1 GB")).toBe("The host ran out of memory and chose this session. It was using 6.1 GB.");
  });
  it("quotes, caveats and actions", () => {
    expect(pauseCopy.yourLastMessage("fix it")).toBe('Your last message: "fix it"');
    expect(pauseCopy.lastLine("done")).toBe('Last line: "done"');
    expect(pauseCopy.dirtyCwd("/w/x")).toBe("It left uncommitted changes in /w/x.");
    expect(pauseCopy.notClean).toBe("It did not exit cleanly; the last turn may be incomplete.");
    expect(pauseCopy.resumeAnyway).toBe("Resume anyway");
    expect(pauseCopy.tightCaption).toBe("Memory is tight. Another idle session may pause to make room.");
    expect(pauseCopy.resumeLater).toBe("Resume later");
    expect(pauseCopy.backToTerminals).toBe("Back to terminals");
    expect(pauseCopy.readConversation).toBe("Read the conversation");
    expect(pauseCopy.conversationBanner).toBe("This session is paused. Resume to continue.");
    expect(pauseCopy.removeTitle).toBe("Remove paused session");
    expect(pauseCopy.removeBody).toBe("This clears the entry. The conversation stays in Sessions and can still be resumed from there.");
    expect(pauseCopy.startFresh).toBe("Start fresh here");
    expect(pauseCopy.resuming).toBe("Resuming...");
    expect(pauseCopy.announce.paused).toBe("Paused to free memory, resume available");
  });
  it("a Resume failure names its typed reason", () => {
    expect(pauseCopy.couldNotResume(pauseCopy.unavailable("no_sid"))).toBe("Could not resume: kb does not know which session ran in it");
    expect(pauseCopy.couldNotResume(pauseCopy.cwdMissing)).toBe("Could not resume: its folder no longer exists");
    expect(pauseCopy.unavailable(null)).toBe("the reason is not known");
  });
});

describe("section 9.3 notifications", () => {
  it("texts", () => {
    expect(pauseCopy.notifyPaused("callscreen audit", "4.5 GB")).toBe("Paused to free memory: callscreen audit · freed 4.5 GB");
    expect(pauseCopy.notifyPausedMany(3)).toBe("3 idle sessions paused to free memory");
    expect(pauseCopy.notifyKilled("callscreen audit", "6.1 GB")).toBe("Stopped by the out-of-memory killer: callscreen audit (6.1 GB)");
    expect(pauseCopy.notifyNothingIdle).toBe("Memory is tight and nothing idle can be paused.");
    expect(pauseCopy.notifyWouldPause("kb/lane-3", "47 min", "3.1 GB")).toBe("Would pause: kb/lane-3 (idle 47 min, 3.1 GB)");
  });
});

describe("section 9.4 settings, 9.5 dispatch", () => {
  it("settings words", () => {
    const s = pauseCopy.settings;
    expect([s.modeOff, s.modeShowOnly, s.modeOn]).toEqual(["Off", "Show only", "On"]);
    expect(s.mode).toBe("Free memory automatically");
    expect(s.idle).toBe("Pause a session after it has been idle for");
    expect(s.idleChoices.map((c) => c.label)).toEqual(["15 min", "30 min", "45 min", "1 h", "2 h"]);
    expect(s.preset).toBe("Start pausing when memory is");
    expect([s.presetEarly, s.presetBalanced, s.presetLate]).toEqual(["Early", "Balanced", "Late"]);
    expect(s.notify).toBe("Notify me when a session pauses");
    expect(s.help).toBe(
      "Only idle sessions are paused, never ones that are working or waiting for you. Resume any of them in one tap.",
    );
    expect(s.footer).toBe("Terminals are never limited in number.");
    expect(s.wouldPause(4)).toBe("Would have paused 4 sessions this week.");
    expect(s.harness).toBe("Automatic pausing: Claude. omp and codex are manual only until they report running subagents.");
  });
  it("dispatch words", () => {
    expect(pauseCopy.dispatchChip).toBe("Paused");
    expect(pauseCopy.dispatchTargetPaused).toBe("Target is paused to free memory. Resume it to deliver.");
    expect(pauseCopy.resumeAndSend).toBe("Resume and send");
    expect(pauseCopy.notNow).toBe("Not now");
  });
  it("the forbidden words never appear in a user-facing string", () => {
    const all = JSON.stringify(pauseCopy).toLowerCase();
    for (const w of ["suspend", "hibernat", "parked", "freeze"]) expect(all).not.toContain(w);
  });
});
