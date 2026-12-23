import { describe, expect, it, vi } from "vitest";
import type { TermRow } from "../../api/terms";
import { resumeAndSend, targetTerm, type ResumeSendDeps } from "./resumeAndSend";

const row = (o: Partial<TermRow> = {}): TermRow => ({
  id: "t1",
  harness: "claude",
  cwd: "/w/a",
  started_unix: 1,
  resume_sid: null,
  pane_pid: null,
  cols: null,
  rows: null,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: null,
  ...o,
});
const pausedRow = row({
  ended: { reason: "paused_memory", by: "policy", at_unix: 1, resume: { available: true, harness: "claude", cwd: "/w/a", resume_sid: "sid-1" } },
});
const liveRow = row({ session_id: "sid-1" });

function deps(over: Partial<ResumeSendDeps> & { lists: TermRow[][] }): ResumeSendDeps & { sent: Array<[string, string]> } {
  let i = 0;
  let t = 0;
  const sent: Array<[string, string]> = [];
  return {
    resume: over.resume ?? (async () => ({ ok: true, advisory: null })),
    listTerms: async () => over.lists[Math.min(i++, over.lists.length - 1)],
    send: over.send ?? (async (to, text) => void sent.push([to, text])),
    sleep: async (ms) => void (t += ms),
    now: () => t,
    sent,
  };
}

describe("targetTerm", () => {
  it("finds by term id, else by the session it carries", () => {
    expect(targetTerm([pausedRow], "t1", undefined)?.id).toBe("t1");
    expect(targetTerm([pausedRow], undefined, "sid-1")?.id).toBe("t1");
    expect(targetTerm([liveRow], undefined, "sid-1")?.id).toBe("t1");
    expect(targetTerm([pausedRow], "nope", "other")).toBeUndefined();
    expect(targetTerm([pausedRow], undefined, undefined)).toBeUndefined();
  });
});

describe("resumeAndSend", () => {
  it("resumes, waits until the target is live and bound, then sends once", async () => {
    const d = deps({ lists: [[pausedRow], [pausedRow], [row({ session_id: null })], [liveRow]] });
    const out = await resumeAndSend(d, { termId: "t1", sid: "sid-1", text: "do it" });
    expect(out).toEqual({ ok: true });
    expect(d.sent).toEqual([["sid-1", "do it"]]);
  });
  it("a refused resume sends nothing and says so", async () => {
    const send = vi.fn();
    const d = deps({
      lists: [[pausedRow]],
      resume: async () => ({ ok: false, error: { message: "folder gone" } as never }),
      send,
    });
    const out = await resumeAndSend(d, { termId: "t1", text: "x" });
    expect(out).toEqual({ ok: false, why: "resume", detail: "folder gone" });
    expect(send).not.toHaveBeenCalled();
  });
  it("a target that never comes back times out and nothing is sent", async () => {
    const send = vi.fn();
    const d = deps({ lists: [[pausedRow]], send });
    const out = await resumeAndSend(d, { termId: "t1", sid: "sid-1", text: "x" }, { timeoutMs: 6000, pollMs: 2000 });
    expect(out).toEqual({ ok: false, why: "timeout" });
    expect(send).not.toHaveBeenCalled();
  });
  it("an unknown target is no-target and no resume is attempted", async () => {
    const resume = vi.fn();
    const d = deps({ lists: [[]], resume });
    expect(await resumeAndSend(d, { termId: "gone", text: "x" })).toEqual({ ok: false, why: "no-target" });
    expect(resume).not.toHaveBeenCalled();
  });
  it("a target already live skips the resume and sends", async () => {
    const resume = vi.fn();
    const d = deps({ lists: [[liveRow]], resume });
    expect(await resumeAndSend(d, { termId: "t1", sid: "sid-1", text: "hi" })).toEqual({ ok: true });
    expect(resume).not.toHaveBeenCalled();
    expect(d.sent).toEqual([["sid-1", "hi"]]);
  });
  it("a failed send is reported, not thrown", async () => {
    const d = deps({
      lists: [[liveRow]],
      send: async () => {
        throw new Error("denied");
      },
    });
    expect(await resumeAndSend(d, { termId: "t1", sid: "sid-1", text: "x" })).toEqual({ ok: false, why: "send", detail: "denied" });
  });
});
