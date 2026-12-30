// BSTATE — the state overlay's markup per phase (server render; no DOM needed).

import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { TermRestartContext, type TermRestartContextValue } from "./TermRestartContext";
import { TermStateOverlay, announceText, overlayKind, type TermStateOverlayProps } from "./TermStateOverlay";

const base: TermStateOverlayProps = {
  phase: "live",
  caption: "live",
  exitCode: null,
  blockedReason: null,
  firstConnect: false,
  onReconnect: () => {},
  onBack: () => {},
  compact: false,
};
const html = (over: Partial<TermStateOverlayProps>): string => renderToString(<TermStateOverlay {...base} {...over} />);

describe("TermStateOverlay", () => {
  it("renders no node at all for live and sleeping", () => {
    expect(html({ phase: "live" })).toBe("");
    expect(html({ phase: "sleeping" })).toBe("");
  });

  it("first connect shows the connecting card with no action; a later connecting is the reconnecting treatment", () => {
    const first = html({ phase: "connecting", firstConnect: true });
    expect(first).toContain("Connecting");
    expect(first).not.toContain("<button");
    const later = html({ phase: "connecting", firstConnect: false });
    expect(later).toContain("Reconnecting");
    expect(later).not.toContain("<button");
  });

  it("reconnecting shows the caption and one primary action", () => {
    const out = html({ phase: "reconnecting", caption: "reconnecting in 3s (offline)" });
    expect(out).toContain("Reconnecting");
    expect(out).toContain("reconnecting in 3s (offline)");
    expect(out).toContain("Reconnect now");
    expect(out.match(/<button/g)).toHaveLength(1);
  });

  it("expired says you are signed out, with Reload first and Reconnect second", () => {
    const out = html({ phase: "expired" });
    expect(out).toContain("You are signed out");
    expect(out).toContain("The terminal keeps running. Reload the page to sign in again.");
    expect(out.match(/<button/g)).toHaveLength(2);
    expect(out.indexOf(">Reload<")).toBeGreaterThan(-1);
    expect(out.indexOf(">Reload<")).toBeLessThan(out.indexOf(">Reconnect<"));
    expect(out).not.toContain("Session expired");
    expect(announceText("expired", false, null, null)).toBe("You are signed out");
  });

  it("a terminal that is not there is not found; any other refusal cannot be opened, with its reason under it", () => {
    const gone = html({ phase: "blocked", blockedReason: "terminal not found" });
    expect(gone).toContain("Terminal not found");
    expect(gone).not.toContain("kb-term-overlay-detail");
    expect(announceText("blocked", false, null, "terminal not found")).toBe("Terminal not found");
    const refused = html({ phase: "blocked", blockedReason: "not permitted" });
    expect(refused).toContain("Cannot open this terminal");
    expect(refused).toContain(">not permitted<");
    expect(refused).not.toContain(">Blocked<");
    expect(announceText("blocked", false, null, null)).toBe("Cannot open this terminal");
  });

  it("ended says how it ended and offers only Back to terminals", () => {
    const code = html({ phase: "ended", exitCode: 3 });
    expect(code).toContain("Session ended");
    expect(code).toContain("exited with code 3");
    expect(code).toContain("Back to terminals");
    expect(code).not.toContain("Reconnect now");
    expect(html({ phase: "ended", exitCode: null })).toContain(">exited<");
  });

  it("blocked names its reason and offers Back to terminals", () => {
    const out = html({ phase: "blocked", blockedReason: "width table unavailable" });
    expect(out).toContain("width table unavailable");
    expect(out).toContain("Back to terminals");
  });

  it("an action without a callback renders no button", () => {
    expect(html({ phase: "ended", onBack: undefined })).not.toContain("<button");
  });

  it("the card carries no live region and the raw phase token is never the visible copy", () => {
    for (const phase of ["connecting", "reconnecting", "expired", "ended", "blocked"]) {
      const out = html({ phase, firstConnect: true, blockedReason: "x" });
      expect(out).not.toContain("aria-live");
      expect(out).not.toContain("role=");
    }
  });

  it("compact adds the phone modifier", () => {
    expect(html({ phase: "ended", compact: true })).toContain("kb-term-state-overlay--compact");
  });

  it("overlayKind and announceText agree on which phases speak", () => {
    expect(overlayKind("live", false)).toBeNull();
    expect(announceText("live", false, null, null)).toBe("");
    expect(announceText("reconnecting", false, null, null)).toBe("Reconnecting");
    expect(announceText("ended", false, 1, null)).toBe("Session ended, exited with code 1");
    expect(announceText("blocked", false, null, "nope")).toBe("Cannot open this terminal, nope");
  });
});

describe("TermStateOverlay Restart (TIDY2)", () => {
  const withRestart = (over: Partial<TermStateOverlayProps>, v: TermRestartContextValue): string =>
    renderToString(
      <TermRestartContext.Provider value={v}>
        <TermStateOverlay {...base} {...over} />
      </TermRestartContext.Provider>,
    );
  const ok: TermRestartContextValue = { run: () => {}, busy: false, why: null };

  it("ended with a provider shows Restart and Back to terminals", () => {
    const out = withRestart({ phase: "ended", exitCode: 3 }, ok);
    expect(out).toContain('data-testid="kb-term-overlay-restart"');
    expect(out).toContain("Restart");
    expect(out).toContain('data-testid="kb-term-overlay-action"');
    expect(out).toContain("Back to terminals");
    expect(out).not.toContain("disabled");
  });

  it("without a provider there is no Restart", () => {
    expect(html({ phase: "ended" })).not.toContain("kb-term-overlay-restart");
  });

  it("a reason disables Restart and becomes its title; busy disables it too", () => {
    const why = withRestart({ phase: "ended" }, { ...ok, why: "this terminal never bound a session to resume" });
    expect(why).toMatch(/<button[^>]*disabled[^>]*data-testid="kb-term-overlay-restart"|<button[^>]*data-testid="kb-term-overlay-restart"[^>]*disabled/);
    expect(why).toContain('title="this terminal never bound a session to resume"');
    expect(withRestart({ phase: "ended" }, { ...ok, busy: true })).toContain("disabled");
  });

  it("reconnecting, expired and blocked never show Restart", () => {
    for (const phase of ["reconnecting", "expired", "blocked", "connecting"]) {
      expect(withRestart({ phase, firstConnect: phase === "connecting", blockedReason: "x" }, ok)).not.toContain("kb-term-overlay-restart");
    }
  });
});
