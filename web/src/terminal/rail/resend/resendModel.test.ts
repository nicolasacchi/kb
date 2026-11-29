import { describe, expect, it } from "vitest";
import { BLOCKED_CAPTION } from "../now/NowQueueSeam";
import { LOADING_CAPTION, NOT_LIVE_CAPTION, resendState } from "./resendModel";

describe("resendState", () => {
  it("live and unblocked is ok", () => {
    expect(resendState({ termId: "t1", paneDead: false, blocked: false })).toEqual({ ok: true });
  });
  it("blocked uses the prompt queue's own caption", () => {
    expect(resendState({ termId: "t1", paneDead: false, blocked: true })).toEqual({ ok: false, caption: BLOCKED_CAPTION });
  });
  it("a dead pane, a missing row or no terminal is not running", () => {
    const off = { ok: false, caption: NOT_LIVE_CAPTION };
    expect(resendState({ termId: "t1", paneDead: true, blocked: false })).toEqual(off);
    expect(resendState({ termId: "t1", paneDead: null, blocked: false })).toEqual(off);
    expect(resendState({ termId: "", paneDead: false, blocked: false })).toEqual(off);
  });
  it("a missing row while the terminals list is loading reads loading, once settled it is not running", () => {
    expect(resendState({ termId: "t1", paneDead: null, blocked: false, loading: true })).toEqual({ ok: false, caption: LOADING_CAPTION });
    expect(resendState({ termId: "t1", paneDead: null, blocked: false, loading: false })).toEqual({ ok: false, caption: NOT_LIVE_CAPTION });
    // A row that is known wins over the loading flag; an empty termId is never "loading".
    expect(resendState({ termId: "t1", paneDead: false, blocked: false, loading: true })).toEqual({ ok: true });
    expect(resendState({ termId: "", paneDead: null, blocked: false, loading: true })).toEqual({ ok: false, caption: NOT_LIVE_CAPTION });
    expect(LOADING_CAPTION).toBe("Loading terminal...");
  });
  it("not running outranks blocked", () => {
    expect(resendState({ termId: "t1", paneDead: true, blocked: true })).toEqual({ ok: false, caption: NOT_LIVE_CAPTION });
  });
  it("the not-running caption is the brief's text", () => {
    expect(NOT_LIVE_CAPTION).toBe("Terminal is not running");
  });
});
