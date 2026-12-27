// @vitest-environment jsdom
//
// FUMINPHONE (FUKEYBAR follow-up) - the quick-reply list: what `normalizeReplies`
// keeps and what `loadReplies` falls back to when storage is empty, corrupt or
// the wrong shape. Pure helpers; the chip UI is pinned in Composer.test.tsx.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_REPLIES,
  REPLIES_KEY,
  REPLIES_MAX,
  REPLY_MAX_CHARS,
  catalogueChips,
  loadReplies,
  normalizeReplies,
} from "./QuickReplies";
import { effectiveCatalogue } from "../commands/catalog";
import { QuickReplies } from "./QuickReplies";
import { mount, type Mounted } from "./driveTestkit";

beforeEach(() => localStorage.clear());
afterEach(() => localStorage.clear());

describe("normalizeReplies", () => {
  it("trims, drops blanks and non-strings", () => {
    expect(normalizeReplies(["  go on  ", "", "   ", 7, null, { a: 1 }, "ship it"])).toEqual(["go on", "ship it"]);
  });

  it("drops a reply longer than the cap (after trimming) and keeps one exactly at the cap", () => {
    const atCap = "x".repeat(REPLY_MAX_CHARS);
    const over = "y".repeat(REPLY_MAX_CHARS + 1);
    expect(normalizeReplies([over, `  ${atCap}  `])).toEqual([atCap]);
  });

  it("drops a multi-line reply: a chip is exactly one line", () => {
    expect(normalizeReplies(["a\nb", "c\r\nd", "ok"])).toEqual(["ok"]);
  });

  it("keeps the first REPLIES_MAX valid replies in order", () => {
    const many = Array.from({ length: REPLIES_MAX + 4 }, (_, i) => `reply ${i}`);
    expect(normalizeReplies(many)).toEqual(many.slice(0, REPLIES_MAX));
  });

  it("the count cap counts kept replies, not input entries", () => {
    const input = ["", "", ...Array.from({ length: REPLIES_MAX }, (_, i) => `r${i}`)];
    expect(normalizeReplies(input)).toHaveLength(REPLIES_MAX);
  });
});

describe("loadReplies", () => {
  it("returns the defaults (a copy) when nothing is stored", () => {
    const a = loadReplies();
    expect(a).toEqual([...DEFAULT_REPLIES]);
    a.push("mutated");
    expect(loadReplies()).toEqual([...DEFAULT_REPLIES]);
  });

  it("falls back to the defaults on corrupt JSON", () => {
    localStorage.setItem(REPLIES_KEY, "{not json");
    expect(loadReplies()).toEqual([...DEFAULT_REPLIES]);
  });

  it("falls back to the defaults when the stored value is not an array", () => {
    for (const raw of ['{"a":1}', '"text"', "42", "null", "true"]) {
      localStorage.setItem(REPLIES_KEY, raw);
      expect(loadReplies(), raw).toEqual([...DEFAULT_REPLIES]);
    }
  });

  it("normalises a stored array and keeps an emptied list empty (the operator removed them all)", () => {
    localStorage.setItem(REPLIES_KEY, JSON.stringify(["  yes  ", 3, "", "a\nb"]));
    expect(loadReplies()).toEqual(["yes"]);
    localStorage.setItem(REPLIES_KEY, "[]");
    expect(loadReplies()).toEqual([]);
  });
});

describe("catalogueChips (CMDKEYS)", () => {
  it("the shipped catalogue offers the four default replies for each harness, in order, then the words that go along", () => {
    const c = effectiveCatalogue(null);
    for (const [h, words] of [["claude", ["+in parallel"]], ["omp", ["+in parallel", "+orchestrate"]]] as const) {
      expect(catalogueChips(c, h)?.map((x) => x.text)).toEqual([...DEFAULT_REPLIES, ...words]);
    }
  });

  it("is null for a harness the catalogue does not know, and for no catalogue", () => {
    expect(catalogueChips(effectiveCatalogue(null), "nope")).toBeNull();
    expect(catalogueChips(undefined, "claude")).toBeNull();
    expect(catalogueChips({} as never, "claude")).toBeNull();
  });

  it("an overlay that hides every reply leaves an empty row, not the local list", () => {
    const hidden = ["reply-yes-proceed", "reply-continue", "reply-run-tests", "reply-commit-push", "along-in-parallel"];
    const c = effectiveCatalogue({ harnesses: {}, hidden: { claude: hidden } });
    expect(catalogueChips(c, "claude")).toEqual([]);
  });

  it("drops arg-bearing, multi-line, blank and non-reply items", () => {
    const c = effectiveCatalogue({
      harnesses: {
        claude: {
          groups: [
            {
              id: "replies",
              label: "Quick replies",
              items: [
                { id: "a", kind: "reply", label: "args", text: "x {p}", args: [{ name: "p", hint: "p" }] },
                { id: "b", kind: "reply", label: "multi", text: "a\nb" },
                { id: "c", kind: "reply", label: "blank", text: "  " },
                { id: "d", kind: "command", label: "/cmd", text: "/cmd" },
                { id: "e", kind: "reply", label: "Fine", text: "fine text" },
              ],
            },
          ],
        },
      },
      hidden: {},
    });
    const chips = catalogueChips(c, "claude");
    expect(chips?.slice(-1)).toEqual([{ label: "Fine", text: "fine text" }]);
    expect(chips?.map((x) => x.text)).not.toContain("x {p}");
    expect(chips?.map((x) => x.text)).not.toContain("/cmd");
    expect(chips?.every((x) => !/\n/.test(x.text))).toBe(true);
  });
});

// PHUI-TERM - the row: tinted pills with a Send icon, no Edit chip, hidden while the soft keyboard is up and
// nothing is waiting on the operator.
const kbState = vi.hoisted(() => ({ open: false }));
vi.mock("./useKeyboardOpen", () => ({ useKeyboardOpen: () => kbState.open }));

describe("QuickReplies row (PHUI-TERM)", () => {
  let m: Mounted | null = null;
  afterEach(() => {
    m?.unmount();
    m = null;
    kbState.open = false;
  });
  const row = (): HTMLElement | null => m!.host.querySelector('[data-testid="kb-drive-replies"]');

  it("renders one pill per reply with a leading Send icon and the text; there is no Edit chip", () => {
    m = mount(<QuickReplies onSend={() => {}} along={[]} onAlong={() => {}} harness="omp" />);
    const pills = [...m.host.querySelectorAll<HTMLButtonElement>('[data-testid^="kb-drive-reply-"]')];
    expect(pills.map((p) => p.textContent)).toEqual([...DEFAULT_REPLIES]);
    for (const p of pills) {
      expect(p.className).toBe("kb-drive__reply");
      expect(p.querySelector("svg")).not.toBeNull();
    }
    expect(m.host.querySelector('[data-testid="kb-drive-replies-edit"]')).toBeNull();
    expect(row()!.getAttribute("role")).toBe("toolbar");
  });

  it("is hidden while the keyboard is up and nothing is pending, and stays (one row) while the session waits", () => {
    kbState.open = true;
    m = mount(<QuickReplies onSend={() => {}} along={[]} onAlong={() => {}} harness="omp" />);
    expect(row()).toBeNull();
    m.unmount();
    m = mount(<QuickReplies onSend={() => {}} along={[]} onAlong={() => {}} harness="omp" pending />);
    expect(row()).not.toBeNull();
    m.unmount();
    // In the landscape key row the replies are part of the keys and never hide.
    m = mount(<QuickReplies onSend={() => {}} along={[]} onAlong={() => {}} harness="omp" inKeys />);
    expect(row()).not.toBeNull();
  });

  it("a reply with a plus is a switch, not a message; one that is ticked stays when it is no reply any more", () => {
    localStorage.setItem(REPLIES_KEY, JSON.stringify(["go on", "+in parallel"]));
    const sent = vi.fn();
    const ticked = vi.fn();
    m = mount(<QuickReplies onSend={sent} along={["carefully"]} onAlong={ticked} harness="omp" />);
    expect(m.host.querySelectorAll('[data-testid^="kb-drive-reply-"]')).toHaveLength(1);
    const words = [...m.host.querySelectorAll<HTMLButtonElement>('[data-testid^="kb-drive-along-"]')];
    expect(words.map((w) => [w.textContent, w.getAttribute("aria-pressed")])).toEqual([
      ["in parallel", "false"],
      ["carefully", "true"],
    ]);
    act(() => words[0].click());
    expect(ticked.mock.calls).toEqual([["in parallel"]]);
    expect(sent).not.toHaveBeenCalled();
  });

  it("an emptied catalogue row renders nothing (no empty 44 px strip)", () => {
    localStorage.setItem(REPLIES_KEY, JSON.stringify([]));
    m = mount(<QuickReplies onSend={() => {}} along={[]} onAlong={() => {}} harness="omp" />);
    expect(row()).toBeNull();
  });
});
