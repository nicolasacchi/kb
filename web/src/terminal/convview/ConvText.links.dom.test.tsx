// @vitest-environment jsdom
// CONVLINKS - the open/copy gesture of the Conversation view's reference chips.

import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation, useNavigate } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SessionFileOut } from "../../api/generated/SessionFileOut";

const copied = vi.hoisted(() => ({ calls: [] as string[] }));
vi.mock("../clipboard", () => ({
  tryWriteClipboardText: (t: string) => {
    copied.calls.push(t);
    return Promise.resolve(true);
  },
}));

import { ConvHighlightContext, ConvText } from "./ConvText";
import { buildCodeReader } from "./codeReaderRoots";
import { EMPTY_CTX, type LinkCtx } from "./convLinks";

const SID = "11111111-2222-3333-4444-555555555555";
const OTHER = "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";
const FILE: SessionFileOut = { path: "/r/src/a.ts", basename: "a.ts", action: "edit", in_corpus: false, via_subagent: false };

const ctx: LinkCtx = {
  files: new Map([[FILE.path, FILE]]),
  commits: new Set(),
  commitSubjects: new Map(),
  sid: SID,
  dispatch: { enabled: true },
  codeReader: { codeUrl: "https://code.example", repoFor: () => ({ repo: "r", rel: "src/a.ts" }) },
};

beforeEach(() => {
  copied.calls.length = 0;
  vi.useFakeTimers();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function Where(): null {
  const loc = useLocation();
  (globalThis as { __where?: string }).__where = loc.pathname + loc.search;
  return null;
}
const where = (): string => (globalThis as { __where?: string }).__where ?? "";

function Page({ text, c = ctx }: { text: string; c?: LinkCtx }) {
  const nav = useNavigate();
  return (
    <div>
      <button data-testid="back" onClick={() => nav(-1)} />
      <ConvText text={text} ctx={c} hitKey="k" />
    </div>
  );
}

function routed(text: string, c: LinkCtx = ctx) {
  return render(
    <MemoryRouter initialEntries={["/term"]}>
      <Where />
      <Routes>
        <Route path="*" element={<Page text={text} c={c} />} />
      </Routes>
    </MemoryRouter>,
  );
}

describe("a file chip with a code reader", () => {
  it("is a new-tab anchor at the line; a plain click writes nothing to the clipboard", () => {
    const { container } = routed("see src/a.ts:42 ok");
    const a = container.querySelector("a[data-kind=file]") as HTMLAnchorElement;
    expect(a.getAttribute("href")).toBe("https://code.example/r/r/src/a.ts?line=42");
    expect(a.getAttribute("target")).toBe("_blank");
    expect(a.getAttribute("rel")).toBe("noopener noreferrer");
    fireEvent.click(a);
    expect(copied.calls).toEqual([]);
  });

  it("without a resolver it is a copy button whose title says why", () => {
    const { container } = render(<ConvText text="src/a.ts" ctx={{ ...ctx, codeReader: undefined }} />);
    const b = container.querySelector("button[data-kind=file]") as HTMLButtonElement;
    expect(b.title.endsWith("No code reader is known for this file")).toBe(true);
    fireEvent.click(b);
    expect(copied.calls).toEqual(["src/a.ts"]);
  });

  it("a long press copies the source text and swallows the click", async () => {
    const { container } = routed("src/a.ts:42");
    const a = container.querySelector("a[data-kind=file]") as HTMLAnchorElement;
    fireEvent.pointerDown(a, { clientX: 5, clientY: 5, pointerType: "touch" });
    await act(async () => {
      vi.advanceTimersByTime(520);
    });
    expect(copied.calls).toEqual(["src/a.ts:42"]);
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true });
    fireEvent(a, ev);
    expect(ev.defaultPrevented).toBe(true);
    // The next, ordinary click is not swallowed.
    const ev2 = new MouseEvent("click", { bubbles: true, cancelable: true });
    fireEvent(a, ev2);
    expect(ev2.defaultPrevented).toBe(false);
  });

  it("a press that moves, or is lifted early, does not copy", async () => {
    const { container } = routed("src/a.ts");
    const a = container.querySelector("a[data-kind=file]") as HTMLAnchorElement;
    fireEvent.pointerDown(a, { clientX: 5, clientY: 5 });
    fireEvent.pointerMove(a, { clientX: 40, clientY: 5 });
    await act(async () => {
      vi.advanceTimersByTime(600);
    });
    fireEvent.pointerDown(a, { clientX: 5, clientY: 5 });
    fireEvent.pointerUp(a);
    await act(async () => {
      vi.advanceTimersByTime(600);
    });
    expect(copied.calls).toEqual([]);
  });

  it("Alt+click copies and does not open", async () => {
    const { container } = routed("src/a.ts");
    const a = container.querySelector("a[data-kind=file]") as HTMLAnchorElement;
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true, altKey: true });
    await act(async () => {
      fireEvent(a, ev);
    });
    expect(ev.defaultPrevented).toBe(true);
    expect(copied.calls).toEqual(["src/a.ts"]);
  });
});

describe("in-app chips", () => {
  it("a session id click pushes the route and Back returns", () => {
    const { container, getByTestId } = routed(`go ${OTHER}`);
    const a = container.querySelector("a[data-kind=session]") as HTMLAnchorElement;
    expect(a.getAttribute("href")).toBe(`/sessions/${OTHER}`);
    expect(a.getAttribute("target")).toBeNull();
    fireEvent.click(a);
    expect(where()).toBe(`/sessions/${OTHER}`);
    fireEvent.click(getByTestId("back"));
    expect(where()).toBe("/term");
  });

  it("a dispatch id click opens the board filtered by this session at that act", () => {
    const { container } = routed("act d-12 done");
    const a = container.querySelector("a[data-kind=dispatch]") as HTMLAnchorElement;
    expect(a.title).toContain("Open d-12");
    expect(a.title).toContain("Alt+click or long press to copy");
    fireEvent.click(a);
    expect(where()).toBe(`/dispatch?session=${SID}&act=d-12`);
  });

  it("a modified click is left to the browser; Alt+click copies", async () => {
    const { container } = routed("d-12");
    const a = container.querySelector("a[data-kind=dispatch]") as HTMLAnchorElement;
    const meta = new MouseEvent("click", { bubbles: true, cancelable: true, metaKey: true });
    fireEvent(a, meta);
    expect(meta.defaultPrevented).toBe(false);
    expect(where()).toBe("/term");
    await act(async () => {
      fireEvent.click(a, { altKey: true });
    });
    expect(copied.calls).toEqual(["d-12"]);
    expect(where()).toBe("/term");
  });

  it("a long press copies and does not navigate", async () => {
    const { container } = routed(OTHER);
    const a = container.querySelector("a[data-kind=session]") as HTMLAnchorElement;
    fireEvent.pointerDown(a, { clientX: 1, clientY: 1, pointerType: "touch" });
    await act(async () => {
      vi.advanceTimersByTime(520);
    });
    fireEvent.click(a);
    expect(copied.calls).toEqual([OTHER]);
    expect(where()).toBe("/term");
  });

  it("outside a router it is a plain same-tab anchor", () => {
    const { container } = render(<ConvText text={OTHER} ctx={ctx} />);
    const a = container.querySelector("a[data-kind=session]") as HTMLAnchorElement;
    expect(a.getAttribute("href")).toBe(`/sessions/${OTHER}`);
  });
});

describe("text identity and find", () => {
  const text = `see src/a.ts:42 d-12 ${OTHER} abcdef1 https://e.com/x end`;

  it("the rendered textContent equals the input", () => {
    const { container } = routed(text);
    expect(container.querySelector("div")!.textContent).toBe(text);
    const { container: plain } = render(<ConvText text={text} ctx={EMPTY_CTX} />);
    expect(plain.textContent).toBe(text);
  });

  it("a find mark still lands inside a linked d-id and inside a UUID", () => {
    const { container } = render(
      <ConvHighlightContext.Provider value={{ query: "d-12", activeKey: "k" }}>
        <ConvText text={`act d-12 and ${OTHER}`} ctx={ctx} hitKey="k" />
      </ConvHighlightContext.Provider>,
    );
    expect(container.querySelector("a[data-kind=dispatch] mark")?.textContent).toBe("d-12");
    const u = render(
      <ConvHighlightContext.Provider value={{ query: "4e5f", activeKey: "k" }}>
        <ConvText text={OTHER} ctx={ctx} hitKey="k" />
      </ConvHighlightContext.Provider>,
    );
    expect(u.container.querySelector("a[data-kind=session] mark")?.textContent).toBe("4e5f");
  });
});

describe("declared repo map chips (CONVREADER)", () => {
  const FULL = "abcdef1234567890abcdef1234567890abcdef12";
  const REAL: SessionFileOut = { path: "/work/example/src/a.rs", basename: "a.rs", action: "edit", in_corpus: false, via_subagent: false };
  const real: LinkCtx = {
    files: new Map([[REAL.path, REAL]]),
    commits: new Set([FULL]),
    commitSubjects: new Map([[FULL, "a subject"]]),
    codeReader: buildCodeReader({
      codeUrl: "https://code.example",
      codeRepos: { "/work/example": "example" },
      commits: [{ sha_full: FULL, repo_root: "/work/example" }],
    }),
  };

  it("a real click on a file chip is a new-tab anchor at the line and writes nothing to the clipboard", () => {
    const { container } = render(<ConvText text="src/a.rs:42" ctx={real} />);
    const a = container.querySelector("a[data-kind=file]") as HTMLAnchorElement;
    expect(a.getAttribute("href")).toBe("https://code.example/r/example/src/a.rs?line=42");
    expect(a.getAttribute("target")).toBe("_blank");
    expect(a.getAttribute("rel")).toBe("noopener noreferrer");
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true });
    fireEvent(a, ev);
    expect(ev.defaultPrevented).toBe(false);
    expect(copied.calls).toEqual([]);
  });

  it("a real click on a commit chip is a new-tab anchor at the commit page with the full sha", () => {
    const { container } = render(<ConvText text={`at ${FULL.slice(0, 7)} done`} ctx={real} />);
    const a = container.querySelector("a[data-kind=commit]") as HTMLAnchorElement;
    expect(a.getAttribute("href")).toBe(`https://code.example/r/example/~commit/${FULL}`);
    expect(a.getAttribute("target")).toBe("_blank");
    expect(a.getAttribute("rel")).toBe("noopener noreferrer");
    expect(a.title).toContain("Open commit in the code reader. Alt+click or long press to copy");
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true });
    fireEvent(a, ev);
    expect(ev.defaultPrevented).toBe(false);
    expect(copied.calls).toEqual([]);
  });

  it("a long press and Alt+click still copy a commit chip", async () => {
    const { container } = render(<ConvText text={FULL.slice(0, 7)} ctx={real} />);
    const a = container.querySelector("a[data-kind=commit]") as HTMLAnchorElement;
    fireEvent.pointerDown(a, { clientX: 5, clientY: 5, pointerType: "touch" });
    await act(async () => {
      vi.advanceTimersByTime(520);
    });
    expect(copied.calls).toEqual([FULL.slice(0, 7)]);
    const swallowed = new MouseEvent("click", { bubbles: true, cancelable: true });
    fireEvent(a, swallowed);
    expect(swallowed.defaultPrevented).toBe(true);
    const alt = new MouseEvent("click", { bubbles: true, cancelable: true, altKey: true });
    await act(async () => {
      fireEvent(a, alt);
    });
    expect(alt.defaultPrevented).toBe(true);
    expect(copied.calls).toEqual([FULL.slice(0, 7), FULL.slice(0, 7)]);
  });

  it("a right-button press never arms the long press; a primary mouse press still does", async () => {
    const { container } = render(<ConvText text="src/a.rs" ctx={real} />);
    const a = container.querySelector("a[data-kind=file]") as HTMLAnchorElement;
    fireEvent.pointerDown(a, { clientX: 5, clientY: 5, pointerType: "mouse", button: 2 });
    await act(async () => {
      vi.advanceTimersByTime(700);
    });
    expect(copied.calls).toEqual([]);
    fireEvent.pointerDown(a, { clientX: 5, clientY: 5, pointerType: "mouse", button: 1 });
    await act(async () => {
      vi.advanceTimersByTime(700);
    });
    expect(copied.calls).toEqual([]);
    fireEvent.pointerDown(a, { clientX: 5, clientY: 5, pointerType: "mouse", button: 0 });
    await act(async () => {
      vi.advanceTimersByTime(700);
    });
    expect(copied.calls).toEqual(["src/a.rs"]);
  });

  it("without a declared root the chips are copy buttons and the title carries the override reason", () => {
    const none: LinkCtx = { ...real, codeReader: undefined, noReaderReason: "No code_repos map is declared for this corpus" };
    const { container } = render(<ConvText text={`src/a.rs ${FULL.slice(0, 7)}`} ctx={none} />);
    const f = container.querySelector("button[data-kind=file]") as HTMLButtonElement;
    expect(f.title.endsWith("No code_repos map is declared for this corpus")).toBe(true);
    const c = container.querySelector("button[data-kind=commit]") as HTMLButtonElement;
    expect(c.title.endsWith("No code_repos map is declared for this corpus")).toBe(true);
    fireEvent.click(f);
    expect(copied.calls).toEqual(["src/a.rs"]);
  });
});
