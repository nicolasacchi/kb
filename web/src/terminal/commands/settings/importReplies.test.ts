import { describe, expect, it } from "vitest";
import type { OverlayPut } from "../../../api/generated/OverlayPut";
import { effectiveCatalogue, forHarness } from "../catalog";
import { EMPTY_OVERLAY, sameOverlay, validateOverlay } from "./overlayOps";
import { importOverlay, importWouldChange, replyHash, replyItemId } from "./importReplies";

const replies = (o: OverlayPut, h: string): string[] =>
  forHarness(effectiveCatalogue(o), h)
    .filter((e) => e.item.kind === "reply")
    .map((e) => e.item.text ?? "");

describe("importOverlay", () => {
  it("ids are deterministic qr-<8 hex> of the text", () => {
    expect(replyHash("ship it")).toMatch(/^[0-9a-f]{8}$/);
    expect(replyItemId("ship it")).toBe(`qr-${replyHash("ship it")}`);
    expect(replyItemId("ship it")).not.toBe(replyItemId("go on"));
    expect(replyHash("")).toBe("811c9dc5");
  });

  it("makes both harnesses offer the local replies: adds the missing, hides the unlisted shipped ones, keeps the shipped words", () => {
    const next = importOverlay(EMPTY_OVERLAY, ["ship it", "continue"]);
    expect(replies(next, "claude").sort()).toEqual(["+in parallel", "continue", "ship it"]);
    expect(replies(next, "omp").sort()).toEqual(["+in parallel", "+orchestrate", "continue", "ship it"]);
    const added = next.harnesses.claude.groups.find((g) => g.id === "replies");
    expect(added?.label).toBe("Quick replies");
    expect(added?.items).toEqual([{ id: replyItemId("ship it"), kind: "reply", label: "ship it", text: "ship it" }]);
    expect(next.hidden.claude).toEqual(expect.arrayContaining(["reply-yes-proceed", "reply-run-tests", "reply-commit-push"]));
    expect(next.hidden.claude).not.toContain("reply-continue");
    expect(validateOverlay(next)).toEqual([]);
  });

  it("is idempotent", () => {
    const once = importOverlay(EMPTY_OVERLAY, ["ship it", "go on"]);
    expect(sameOverlay(importOverlay(once, ["ship it", "go on"]), once)).toBe(true);
    expect(JSON.stringify(importOverlay(once, ["ship it", "go on"]))).toBe(JSON.stringify(once));
  });

  it("leaves a reply the operator already edited in the catalogue alone", () => {
    const own: OverlayPut = {
      harnesses: { claude: { groups: [{ id: "replies", label: "Quick replies", items: [{ id: "mine", kind: "reply", label: "mine", text: "mine" }] }] } },
      hidden: {},
    };
    const next = importOverlay(own, ["ship it"]);
    expect(replies(next, "claude")).toContain("mine");
    expect(replies(next, "claude")).toContain("ship it");
  });
});

describe("importWouldChange", () => {
  it("is false for no local replies, true for unseen ones, false once imported", () => {
    expect(importWouldChange(EMPTY_OVERLAY, [])).toBe(false);
    expect(importWouldChange(EMPTY_OVERLAY, ["ship it"])).toBe(true);
    expect(importWouldChange(importOverlay(EMPTY_OVERLAY, ["ship it"]), ["ship it"])).toBe(false);
  });
});
