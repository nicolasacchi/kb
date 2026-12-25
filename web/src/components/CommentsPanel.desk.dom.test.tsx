// @vitest-environment jsdom
//
// DK-COMMENTS - the desktop comments panel in the Spine vocabulary: visible expand / reply / resolve / jump,
// one row Menu for the rarer verbs (delete last, after a rule), one header row with a verdict menu button and
// a More that holds export / import, no footer, the composer's buttons still in the DOM, no text glyphs.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { forwardRef, useImperativeHandle } from "react";
import CommentsPanel, { type CommentsPanelProps } from "./CommentsPanel";
import { emptyReview } from "../api/client";
import { __resetDraftsForTests } from "../lib/drafts";

const confirmMock = vi.fn<(o: unknown) => Promise<boolean>>();
const setVerdictMock = vi.hoisted(() => vi.fn());

vi.mock("./ConfirmProvider", () => ({
  default: ({ children }: { children: React.ReactNode }) => children,
  useConfirm: () => confirmMock,
}));

vi.mock("./LazyMarkdownEditor", () => ({
  default: forwardRef(function StubEditor(
    props: { ariaLabel?: string; value: string; onChange: (v: string) => void },
    ref,
  ) {
    useImperativeHandle(ref, () => ({ focusWrite: () => {}, insertAtCursor: () => {} }));
    return <textarea aria-label={props.ariaLabel} value={props.value} onChange={(e) => props.onChange(e.target.value)} />;
  }),
}));

vi.mock("./CommentBody", () => ({
  default: ({ body }: { body: string }) => <div>{body}</div>,
}));

vi.mock("../hooks/useReview", () => ({
  useReview: () => ({ setVerdict: setVerdictMock, refetch: () => undefined }),
}));

vi.mock("../api/reviewNotes", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/reviewNotes")>()),
  patchCommentMeta: vi.fn().mockResolvedValue({ ok: true, changed: true, tags: [], private: false }),
}));

vi.mock("../hooks/useArtifactHost", () => ({
  useIdentity: () => null,
}));

function stubDesktop() {
  window.matchMedia = ((q: string) => ({
    matches: false,
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof window.matchMedia;
}

function stubLocalStorage() {
  const store = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => (store.has(k) ? store.get(k)! : null),
    setItem: (k: string, v: string) => void store.set(k, v),
    removeItem: (k: string) => void store.delete(k),
    get length() {
      return store.size;
    },
    key: (i: number) => Array.from(store.keys())[i] ?? null,
    clear: () => store.clear(),
  });
}

function comment(id: string, status: "open" | "resolved", extra: Record<string, unknown> = {}) {
  return {
    id,
    status,
    body: `body of ${id}`,
    file: "art1",
    fileLabel: "art1",
    anchor: { kind: "file" },
    author: "you",
    createdAt: "2026-01-01T00:00:00Z",
    editedAt: null,
    replies: [],
    ...extra,
  };
}

function props(overrides: Partial<CommentsPanelProps> = {}): CommentsPanelProps {
  const file = emptyReview("kb1", "art1", "Doc Title");
  file.comments = [comment("c1", "open"), comment("c2", "resolved")] as unknown as typeof file.comments;
  return {
    kb: "kb1",
    artifactId: "art1",
    sourceRelative: "doc.html",
    file,
    loading: false,
    error: null,
    staleCommentIds: new Set(),
    onAddComment: vi.fn().mockResolvedValue({}),
    onAddReply: vi.fn().mockResolvedValue({}),
    onResolveComment: vi.fn().mockResolvedValue(undefined),
    onUnresolveComment: vi.fn().mockResolvedValue(undefined),
    onEditComment: vi.fn().mockResolvedValue(undefined),
    onDeleteComment: vi.fn().mockResolvedValue(undefined),
    onDetachAttachment: vi.fn(),
    onDetachReplyAttachment: vi.fn(),
    activeCommentId: null,
    ...overrides,
  };
}

const GLYPHS = /[⤓⤒⤢❝🏷🔒🔓⌫↗↩↺✓✎¶×●○]/u;
const row = (id: string) => document.querySelector(`[data-comment-id="${id}"]`) as HTMLElement;

beforeEach(() => {
  __resetDraftsForTests();
  stubLocalStorage();
  stubDesktop();
  confirmMock.mockReset();
  setVerdictMock.mockReset();
  setVerdictMock.mockResolvedValue(undefined);
  // jsdom has no <dialog>.show(); the export modal opens through it.
  if (!HTMLDialogElement.prototype.show) {
    HTMLDialogElement.prototype.show = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("CommentsPanel on desktop - row verbs", () => {
  it("shows expand, reply, resolve and jump as buttons, and a verb Menu", () => {
    render(<CommentsPanel {...props({ onRequestFlash: () => undefined })} />);
    const r = within(row("c1"));
    for (const name of [/expand/, /^reply$/, /resolve/, /jump/, /^comment verbs$/]) {
      expect(r.getByRole("button", { name })).toBeTruthy();
    }
    // The rarer verbs are NOT visible buttons any more.
    expect(r.queryByRole("button", { name: /cite/ })).toBeNull();
    expect(r.queryByRole("button", { name: /delete comment/ })).toBeNull();
    expect(r.queryByRole("button", { name: /tags/ })).toBeNull();
  });

  it("drops jump without an iframe, and offers reopen on a resolved row", () => {
    render(<CommentsPanel {...props()} />);
    fireEvent.click(screen.getByRole("tab", { name: /^all/ }));
    expect(within(row("c1")).queryByRole("button", { name: /jump/ })).toBeNull();
    expect(within(row("c2")).getByRole("button", { name: /reopen/ })).toBeTruthy();
  });

  it("reply toggles the composer and is named cancel reply while open", () => {
    render(<CommentsPanel {...props()} />);
    fireEvent.click(within(row("c1")).getByRole("button", { name: "reply" }));
    expect(within(row("c1")).getByRole("button", { name: "cancel reply" })).toBeTruthy();
    expect(within(row("c1")).getByLabelText("reply body")).toBeTruthy();
  });

  it("opens a menu with cite, tags, private, keep, a rule, then delete - in that order", () => {
    render(<CommentsPanel {...props()} />);
    fireEvent.click(within(row("c1")).getByRole("button", { name: "comment verbs" }));
    const menu = screen.getByRole("menu");
    const kids = [...menu.children].map((el) => (el.getAttribute("role") === "separator" ? "---" : el.textContent));
    expect(kids).toEqual(["cite", "tags", "make private", "keep", "---", "delete comment"]);
    expect(screen.getAllByRole("menuitem").map((m) => m.getAttribute("data-kb-act"))).toEqual([
      "cite-comment",
      null,
      null,
      "keep-comment",
      null,
    ]);
    expect(screen.getByRole("menuitem", { name: "keep" }).getAttribute("data-keep-state")).toBe("keep");
    expect(screen.getByRole("menuitem", { name: "delete comment" }).className).toContain("kb-menu__item--danger");
  });

  it("offers no keep on a resolved row", () => {
    render(<CommentsPanel {...props()} />);
    fireEvent.click(screen.getByRole("tab", { name: /^all/ }));
    fireEvent.click(within(row("c2")).getByRole("button", { name: "comment verbs" }));
    expect(screen.queryByRole("menuitem", { name: /keep/ })).toBeNull();
  });

  it("delete goes through the existing confirm and then the delete callback", async () => {
    confirmMock.mockResolvedValue(true);
    const p = props();
    render(<CommentsPanel {...p} />);
    fireEvent.click(within(row("c1")).getByRole("button", { name: "comment verbs" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "delete comment" }));
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(p.onDeleteComment).toHaveBeenCalledWith("c1"));
  });

  it("tags opens the inline editor from the menu", () => {
    render(<CommentsPanel {...props()} />);
    fireEvent.click(within(row("c1")).getByRole("button", { name: "comment verbs" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "tags" }));
    expect(within(row("c1")).getByLabelText("comment tags")).toBeTruthy();
  });

  it("resolve flips the comment from the visible button", () => {
    const p = props();
    render(<CommentsPanel {...p} />);
    fireEvent.click(within(row("c1")).getByRole("button", { name: /resolve/ }));
    expect(p.onResolveComment).toHaveBeenCalledWith("c1");
  });

  it("Esc closes the menu and returns focus to its trigger", () => {
    render(<CommentsPanel {...props()} />);
    const trigger = within(row("c1")).getByRole("button", { name: "comment verbs" });
    fireEvent.click(trigger);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});

describe("CommentsPanel on desktop - header", () => {
  it("is one row: filter, annotate, errata, verdict, More; no footer", () => {
    const { container } = render(
      <CommentsPanel {...props({ onToggleAnnotate: () => undefined, onToggleErrata: () => undefined })} />,
    );
    const heads = container.querySelectorAll("header.cp__head");
    expect(heads).toHaveLength(1);
    const head = heads[0] as HTMLElement;
    // One flex row: the filter and the action cluster are its only children (the verdict lives in the cluster).
    expect([...head.children].map((c) => c.className)).toEqual(["cp__filter", "cp__head-actions"]);
    expect(within(head).getAllByRole("tab").map((t) => t.textContent)).toEqual(["open (1)", "resolved (1)", "all (2)"]);
    expect(within(head).getByRole("button", { name: "annotate" }).getAttribute("aria-pressed")).toBe("false");
    expect(head.querySelector('[data-kb-act="errata-toggle"]')).not.toBeNull();
    expect(within(head).getByRole("group", { name: "review verdict" })).toBeTruthy();
    expect(within(head).getByRole("button", { name: "more comment actions" })).toBeTruthy();
    expect(container.querySelector(".cp__foot")).toBeNull();
    expect(container.querySelector('[data-testid="comments-import-input"]')).not.toBeNull();
    // The dashed second row of the old verdict strip is gone.
    expect(container.querySelector(".cp__verdict-seg")).toBeNull();
  });

  it("keeps export and import in the header More, with the .cp__export-btn class", () => {
    const { container } = render(<CommentsPanel {...props()} />);
    expect(container.querySelector(".cp__export-btn")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "more comment actions" }));
    const items = screen.getAllByRole("menuitem");
    expect(items.map((i) => i.textContent)).toEqual(["export…", "import…"]);
    for (const i of items) expect(i.classList.contains("cp__export-btn")).toBe(true);
    fireEvent.click(items[0]);
    expect(document.querySelector("dialog.cp__export, .cp__export")).not.toBeNull();
  });

  it("import opens the hidden file input", () => {
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(() => undefined);
    render(<CommentsPanel {...props()} />);
    fireEvent.click(screen.getByRole("button", { name: "more comment actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "import…" }));
    expect(click).toHaveBeenCalled();
    click.mockRestore();
  });

  it("the verdict is one menu button with the three states and a clear item once set", () => {
    const withVerdict = props();
    withVerdict.file.verdict = { state: "approve", at: "2026-01-02T00:00:00Z" } as never;
    render(<CommentsPanel {...withVerdict} />);
    const group = screen.getByRole("group", { name: "review verdict" });
    fireEvent.click(within(group).getByRole("button", { name: /^verdict: approve/ }));
    expect(screen.getAllByRole("menuitem").map((m) => m.textContent)).toEqual([
      "comment",
      "approve",
      "request changes",
      "clear verdict",
    ]);
    expect(screen.getByRole("menuitem", { name: "approve" }).getAttribute("data-kb-act")).toBe("verdict-approve");
    expect(screen.getByRole("menuitem", { name: "clear verdict" }).getAttribute("data-kb-act")).toBe("verdict-clear");
  });
});

describe("CommentsPanel on desktop - composer and glyphs", () => {
  it("keeps the file-scope composer's buttons in the DOM, enabled by the draft", () => {
    render(<CommentsPanel {...props()} />);
    const add = screen.getByRole("button", { name: "add comment" }) as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("file-scope comment"), { target: { value: "hello" } });
    expect(add.disabled).toBe(false);
    expect(screen.getByLabelText("tags for this comment")).toBeTruthy();
    expect(screen.getByLabelText(/private note/).tagName).toBe("INPUT");
  });

  it("draws the composer note toggle and a private row's strip with an icon, not an emoji", () => {
    const p = props();
    p.file.comments = [comment("c1", "open", { private: true, tags: ["wording"] })] as never;
    const { container } = render(<CommentsPanel {...p} />);
    expect(container.querySelector(".cp__compose-note svg")).not.toBeNull();
    expect(container.querySelector(".cp__note-lock svg")).not.toBeNull();
    expect(container.querySelector(".cp__note-lock")?.textContent?.trim()).toBe("note");
  });

  it("has no text glyph on any button, title or menu item (menus opened)", () => {
    const p = props({ onToggleAnnotate: () => undefined, onToggleErrata: () => undefined, onRequestFlash: () => undefined });
    const { container } = render(<CommentsPanel {...p} />);
    const names = () =>
      [...document.querySelectorAll("button, [role=menuitem]")].flatMap((b) => [
        b.textContent ?? "",
        b.getAttribute("aria-label") ?? "",
        b.getAttribute("title") ?? "",
      ]);
    for (const n of names()) expect(n).not.toMatch(GLYPHS);
    for (const t of ["comment verbs", "more comment actions", "set verdict"]) {
      fireEvent.click(container.querySelector(`[aria-label="${t}"]`)!);
      for (const n of names()) expect(n).not.toMatch(GLYPHS);
      fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    }
  });
});

describe("CommentsPanel on desktop - review fixes", () => {
  it("marks a resolved comment with a Check icon in its meta, never on its replies", () => {
    const p = props();
    p.file.comments = [
      comment("c2", "resolved", {
        replies: [{ id: "r1", author: "claude", body: "answer", createdAt: "2026-01-02T00:00:00Z", attachments: [] }],
      }),
    ] as never;
    render(<CommentsPanel {...p} />);
    fireEvent.click(screen.getByRole("tab", { name: /^all/ }));
    const marks = row("c2").querySelectorAll(".cp__row-resolved");
    expect(marks).toHaveLength(1);
    expect(marks[0].querySelector("svg")).not.toBeNull();
    expect(marks[0].textContent?.trim()).toBe("resolved");
    expect(marks[0].closest(".cp__reply")).toBeNull();
    expect(row("c2").querySelector(".cp__reply .cp__row-resolved")).toBeNull();
  });

  it("keeps a constant annotate name and reports the state through aria-pressed", () => {
    render(<CommentsPanel {...props({ onToggleAnnotate: () => undefined, annotateMode: true })} />);
    expect(screen.getByRole("button", { name: "annotate" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("shows the verdict state, age and note in the menu; choosing a state opens the note popover and confirm sets it", () => {
    const p = props();
    p.file.verdict = { state: "approve", at: "2026-01-02T00:00:00Z", note: "ship it" } as never;
    render(<CommentsPanel {...p} />);
    fireEvent.click(screen.getByRole("button", { name: /^verdict: approve/ }));
    expect(document.querySelector(".kb-menu__heading")?.textContent).toMatch(/^approve · .* — ship it$/);
    fireEvent.click(screen.getByRole("menuitem", { name: "request changes" }));
    const dlg = screen.getByRole("dialog", { name: "verdict note" });
    fireEvent.change(within(dlg).getByPlaceholderText("optional note…"), { target: { value: "fix x" } });
    fireEvent.click(within(dlg).getByRole("button", { name: /^set request changes/ }));
    expect(setVerdictMock).toHaveBeenCalledWith({ state: "request_changes", note: "fix x" });
  });
});
