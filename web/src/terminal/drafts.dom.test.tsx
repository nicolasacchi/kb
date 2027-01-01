// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import {
  DRAFTS_KEEP_MS,
  DRAFTS_MAX,
  DRAFTS_MAX_CHARS,
  DRAFTS_STORE,
  clearDrafts,
  draftOf,
  endDraft,
  forgetDrafts,
  moveDraft,
  moveDrafts,
  reloadDrafts,
  useDraft,
  useDraftTerms,
  useSending,
} from "./drafts";

afterEach(() => {
  cleanup();
  clearDrafts();
  vi.restoreAllMocks();
});

/** Type `text` in a field that is on the page only for that. */
function type(termId: string, field: string, text: string): void {
  const h = renderHook(() => useDraft(termId, field));
  act(() => h.result.current[1](text));
  h.unmount();
}
function read(termId: string, field: string): string {
  const h = renderHook(() => useDraft(termId, field));
  const text = h.result.current[0];
  h.unmount();
  return text;
}

describe("useDraft", () => {
  it("keeps a text by terminal and field, on the page or not", () => {
    type("a", "queue", "for a");
    type("a", "note 1", "a note");
    expect(read("a", "queue")).toBe("for a");
    expect(read("a", "note 1")).toBe("a note");
    expect(read("b", "queue")).toBe("");
  });

  it("a field that turns to another terminal shows that one's text at once", () => {
    type("b", "queue", "for b");
    const h = renderHook(({ id }) => useDraft(id, "queue"), { initialProps: { id: "a" } });
    act(() => h.result.current[1]("for a"));
    const setOfA = h.result.current[1];
    h.rerender({ id: "b" });
    expect(h.result.current[0]).toBe("for b");
    // An answer for the first terminal that arrives now ends the first one's draft.
    act(() => setOfA((now) => (now === "for a" ? "" : now)));
    expect(h.result.current[0]).toBe("for b");
    expect(read("a", "queue")).toBe("");
  });

  it("an answer leaves a text that changed meanwhile", () => {
    type("a", "queue", "sent, and more typed");
    const h = renderHook(() => useDraft("a", "queue"));
    act(() => h.result.current[1]((now) => (now === "sent" ? "" : now)));
    expect(h.result.current[0]).toBe("sent, and more typed");
  });

  it("a text goes along when what it answers gets a new number, and never over one that is there", () => {
    type("a", "answer 5", "the long one");
    act(() => moveDraft("a", "answer 5", "answer 8"));
    expect([draftOf("a", "answer 5"), draftOf("a", "answer 8")]).toEqual(["", "the long one"]);
    type("a", "answer 9", "typed there");
    act(() => moveDraft("a", "answer 8", "answer 9"));
    expect([draftOf("a", "answer 8"), draftOf("a", "answer 9")]).toEqual(["the long one", "typed there"]);
  });

  it("what was sent ends only the text it was", () => {
    type("a", "answer 5", "sent, and more");
    act(() => endDraft("a", "answer 5", (text) => text === "sent"));
    expect(draftOf("a", "answer 5")).toBe("sent, and more");
    act(() => endDraft("a", "answer 5", (text) => text === "sent, and more"));
    expect(draftOf("a", "answer 5")).toBe("");
  });

  it("writes nothing to the browser's storage for what is not typed words", () => {
    const set = vi.spyOn(Storage.prototype, "setItem");
    type("a", "kept-filter", "png");
    type("a", "files-browse-path", "src");
    type("a", "conversation-find", "word");
    expect(set).not.toHaveBeenCalled();
  });
});

describe("useSending", () => {
  it("outlives the field on the page, by terminal and field, until the answer", () => {
    const one = renderHook(() => useSending("a", "queue"));
    const answer = one.result.current[1];
    act(() => answer(true));
    one.unmount();
    const back = renderHook(() => useSending("a", "queue"));
    expect(back.result.current[0]).toBe(true);
    expect(renderHook(() => useSending("b", "queue")).result.current[0]).toBe(false);
    act(() => answer(false));
    expect(back.result.current[0]).toBe(false);
  });
});

describe("moveDrafts", () => {
  it("gives every text of one terminal to another, and leaves the others alone", () => {
    type("a", "queue", "for a");
    type("a", "note t-1", "a note");
    type("ab", "queue", "for ab");
    const h = renderHook(() => useDraft("n", "queue"));
    act(() => moveDrafts("a", "n"));
    expect(h.result.current[0]).toBe("for a");
    expect(read("n", "note t-1")).toBe("a note");
    act(() => h.result.current[1](""));
    expect(read("a", "queue"), "one text, not a copy").toBe("");
    expect(read("ab", "queue")).toBe("for ab");
  });

  it("a text on its way stays busy under the new id, and the answer ends it there", () => {
    type("a", "remember", "once only");
    const old = renderHook(() => [useDraft("a", "remember"), useSending("a", "remember")] as const);
    const [[, setText], [, setSending]] = old.result.current;
    act(() => setSending(true));
    old.unmount();
    act(() => moveDrafts("a", "n"));
    const now = renderHook(() => [useDraft("n", "remember")[0], useSending("n", "remember")[0]] as const);
    expect(now.result.current).toEqual(["once only", true]);
    act(() => {
      setText((text) => (text === "once only" ? "" : text));
      setSending(false);
    });
    expect(now.result.current).toEqual(["", false]);
  });
});

describe("the bounds", () => {
  it("past the number of fields the ones typed in longest ago go", () => {
    for (let i = 0; i < DRAFTS_MAX; i += 1) type("a", `f${i}`, "x");
    type("a", "f0", "typed in again");
    type("a", "one more", "x");
    expect(read("a", "f0")).toBe("typed in again");
    expect(read("a", "f1")).toBe("");
    expect(read("a", "f2")).toBe("x");
  });

  it("past the number of characters too, but the one typed in last always stays", () => {
    type("a", "old", "x");
    type("a", "big", "y".repeat(DRAFTS_MAX_CHARS + 1));
    expect(read("a", "old")).toBe("");
    expect(read("a", "big")).toHaveLength(DRAFTS_MAX_CHARS + 1);
    type("a", "big", "");
    type("a", "p", "1");
    type("a", "q", "2");
    expect(read("a", "p")).toBe("1");
  });
});

describe("a terminal that left the list", () => {
  it("takes its drafts with it, once none of its fields is on the page", () => {
    type("a", "queue", "for a");
    type("b", "queue", "for b");
    const h = renderHook(() => useDraft("a", "queue"));
    forgetDrafts(new Set(["b"]));
    expect(h.result.current[0]).toBe("for a");
    h.unmount();
    forgetDrafts(new Set(["b"]));
    expect(read("a", "queue")).toBe("");
    expect(read("b", "queue")).toBe("for b");
  });

  it("clearDrafts empties the fields on the page too", () => {
    type("a", "queue", "for a");
    const h = renderHook(() => useDraft("a", "queue"));
    act(() => clearDrafts());
    expect(h.result.current[0]).toBe("");
  });
});

describe("typed words kept in this browser", () => {
  const stored = (): string[] => Object.keys(window.localStorage).filter((k) => k.startsWith(DRAFTS_STORE));

  it("are there after a new page load, and gone once sent", () => {
    type("a", "queue-new", "not sent yet");
    act(() => reloadDrafts());
    expect(read("a", "queue-new")).toBe("not sent yet");
    type("a", "queue-new", "");
    expect(stored()).toEqual([]);
  });

  it("are dropped after fourteen days", () => {
    const now = vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    type("a", "remember", "old");
    now.mockReturnValue(1_000_000 + DRAFTS_KEEP_MS + 1);
    act(() => reloadDrafts());
    expect(read("a", "remember")).toBe("");
    expect(stored()).toEqual([]);
  });

  it("stay while their terminal was never listed, and go with it once it was", () => {
    type("a", "remember", "kept");
    act(() => reloadDrafts());
    forgetDrafts(new Set(["b"]));
    expect(read("a", "remember")).toBe("kept");
    forgetDrafts(new Set(["a"]));
    forgetDrafts(new Set(["b"]));
    expect(read("a", "remember")).toBe("");
    expect(stored()).toEqual([]);
  });

  it("go from the storage with every draft", () => {
    type("a", "file-text", "x");
    clearDrafts();
    expect(stored()).toEqual([]);
  });

  it("name the terminals that have some", () => {
    type("a", "queue-new", "x");
    type("b", "kept-filter", "png");
    expect([...renderHook(() => useDraftTerms()).result.current]).toEqual([["a", true]]);
  });

  it("are not said to be kept when the browser refuses to store them", () => {
    const set = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("full");
    });
    type("a", "queue-new", "x");
    set.mockRestore();
    const terms = renderHook(() => useDraftTerms());
    expect([...terms.result.current]).toEqual([["a", false]]);
    type("a", "queue-new", "xy");
    expect([...terms.result.current]).toEqual([["a", true]]);
  });
});
