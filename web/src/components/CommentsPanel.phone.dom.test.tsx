// @vitest-environment jsdom
//
// PH2-TOOLS-B - the Comments panel on a phone: one 44 px head row with a 3-way filter, a per-comment
// strip of Reply / Resolve / Jump / More, the rarer verbs in More sheets, Delete behind `useConfirm`, and
// the composer as [paperclip][editor][send] with a Format toggle and a private-note toggle. The desktop
// tree keeps every phone hook out of its markup (the byte-identical promise itself is the
// `phone2-desktop-dom` Playwright hashes; this file pins that no phone hook leaks into it).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { forwardRef, useImperativeHandle } from "react";
import CommentsPanel, { type CommentsPanelProps } from "./CommentsPanel";
import { emptyReview } from "../api/client";
import { __resetDraftsForTests } from "../lib/drafts";
import { resetLongPressHintForTests } from "@kb/ui/useLongPressLabel";

const hint = vi.hoisted(() => vi.fn());
vi.mock("../lib/iconHint", () => ({ showIconHint: hint, ICON_HINT_MESSAGE: "hint" }));

const confirmMock = vi.fn<(o: unknown) => Promise<boolean>>();

vi.mock("./ConfirmProvider", () => ({
  default: ({ children }: { children: React.ReactNode }) => children,
  useConfirm: () => confirmMock,
}));

vi.mock("./LazyMarkdownEditor", () => ({
  default: forwardRef(function StubEditor(
    props: {
      ariaLabel?: string;
      value: string;
      onChange: (v: string) => void;
      phoneComposer?: boolean;
      formatOpen?: boolean;
    },
    ref,
  ) {
    useImperativeHandle(ref, () => ({ focusWrite: () => {}, insertAtCursor: () => {} }));
    return (
      <textarea
        aria-label={props.ariaLabel}
        value={props.value}
        data-phone={props.phoneComposer ? "1" : "0"}
        data-format-open={props.formatOpen ? "1" : "0"}
        onChange={(e) => props.onChange(e.target.value)}
      />
    );
  }),
}));

vi.mock("./CommentBody", () => ({
  default: ({ body }: { body: string }) => <div>{body}</div>,
}));

vi.mock("../hooks/useReview", () => ({
  useReview: () => ({ setVerdict: vi.fn(), refetch: () => undefined }),
}));

vi.mock("../api/reviewNotes", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../api/reviewNotes")>()),
  patchCommentMeta: vi.fn().mockResolvedValue({ ok: true, changed: true, tags: [], private: false }),
}));

vi.mock("../hooks/useArtifactHost", () => ({
  useIdentity: () => null,
}));

function stubMedia(mobile: boolean) {
  window.matchMedia = ((q: string) => ({
    matches: q.includes("max-width") ? mobile : false,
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
    setItem: (k: string, v: string) => {
      store.set(k, v);
    },
    removeItem: (k: string) => {
      store.delete(k);
    },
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

beforeEach(() => {
  __resetDraftsForTests();
  stubLocalStorage();
  confirmMock.mockReset();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

// A glyph that used to be a text label on a button: none may survive on a phone.
const TEXT_GLYPHS = /[✎¶⤓⤒\u{1F512}\u{1F513}\u{1F3F7}↗↩✓↺⌫⤢❝]/u;

describe("CommentsPanel on a phone - head and strip", () => {
  beforeEach(() => stubMedia(true));

  it("is one head row with a 3-way filter, annotate and More", () => {
    const { container } = render(
      <CommentsPanel {...props({ onToggleAnnotate: () => undefined, onToggleErrata: () => undefined })} />,
    );
    const heads = container.querySelectorAll(".cp__head");
    expect(heads).toHaveLength(1);
    expect(heads[0].classList.contains("cp__head--phone")).toBe(true);
    const tabs = within(heads[0] as HTMLElement).getAllByRole("tab");
    expect(tabs.map((t) => t.textContent)).toEqual(["open 1", "resolved 1", "all 2"]);
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");
    expect(screen.getByRole("tab", { name: /^all/ })).toBeTruthy();
    expect(screen.getByLabelText("toggle annotate mode").getAttribute("aria-pressed")).toBe("false");
    expect(screen.getByLabelText("more comment actions")).toBeTruthy();
    // The errata toggle and the verdict left the head: they live in the More sheet.
    expect(container.querySelector(".cp__errata")).toBeNull();
    expect(container.querySelector(".cp__verdict")).toBeNull();
    expect(container.querySelector(".cp__foot")).toBeNull();
    expect(container.querySelector('[data-testid="comments-import-input"]')).not.toBeNull();
  });

  it("has no text-glyph buttons anywhere in the panel", () => {
    const { container } = render(<CommentsPanel {...props({ onToggleAnnotate: () => undefined, onRequestFlash: () => undefined })} />);
    for (const b of container.querySelectorAll("button")) expect(b.textContent ?? "").not.toMatch(TEXT_GLYPHS);
  });

  it("gives each comment exactly Reply, Resolve, Jump, More as direct children", () => {
    const { container } = render(<CommentsPanel {...props({ onRequestFlash: () => undefined })} />);
    const strip = container.querySelector('.cp__row[data-comment-id="c1"] .cp__row-actions')!;
    expect([...strip.children].map((c) => c.getAttribute("data-cp-act"))).toEqual(["reply", "resolve", "jump", "more"]);
    expect([...strip.children].every((c) => c.tagName === "BUTTON")).toBe(true);
  });

  it("drops Jump when there is no iframe to jump to, and keeps the resolve name", () => {
    const { container } = render(<CommentsPanel {...props()} />);
    const strip = container.querySelector('.cp__row[data-comment-id="c1"] .cp__row-actions')!;
    expect([...strip.children].map((c) => c.getAttribute("data-cp-act"))).toEqual(["reply", "resolve", "more"]);
    expect(within(strip as HTMLElement).getByRole("button", { name: /resolve/ })).toBeTruthy();
  });

  it("resolve flips the comment and a resolved comment offers reopen", () => {
    const p = props();
    render(<CommentsPanel {...p} />);
    fireEvent.click(screen.getByRole("tab", { name: /^all/ }));
    const open = document.querySelector('[data-comment-id="c1"]') as HTMLElement;
    fireEvent.click(within(open).getByRole("button", { name: /resolve/ }));
    expect(p.onResolveComment).toHaveBeenCalledWith("c1");
    const done = document.querySelector('[data-comment-id="c2"]') as HTMLElement;
    fireEvent.click(within(done).getByRole("button", { name: /reopen/ }));
    expect(p.onUnresolveComment).toHaveBeenCalledWith("c2");
  });
});

describe("CommentsPanel on a phone - More sheets", () => {
  beforeEach(() => stubMedia(true));

  it("the head More sheet holds errata, verdict, export and import", () => {
    const onToggleErrata = vi.fn();
    render(<CommentsPanel {...props({ onToggleErrata })} />);
    fireEvent.click(screen.getByLabelText("more comment actions"));
    const dlg = screen.getByRole("dialog", { name: "comment actions" });
    // Portalled into <body>, never inside the (transformed) reader sheet.
    expect(dlg.closest(".cp__portal")).not.toBeNull();
    expect(dlg.closest(".comments-panel")).toBeNull();
    expect(dlg.querySelector('[data-kb-act="verdict-approve"]')).not.toBeNull();
    expect(within(dlg).getByRole("button", { name: /^export/ })).toBeTruthy();
    expect(within(dlg).getByRole("button", { name: /^import/ })).toBeTruthy();
    fireEvent.click(dlg.querySelector('[data-kb-act="errata-toggle"]')!);
    expect(onToggleErrata).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog", { name: "comment actions" })).toBeNull();
  });

  it("Esc in the verdict note belongs to the field; Esc elsewhere in the sheet still closes it", () => {
    render(<CommentsPanel {...props()} />);
    fireEvent.click(screen.getByLabelText("more comment actions"));
    const dlg = screen.getByRole("dialog", { name: "comment actions" });
    fireEvent.click(dlg.querySelector('[data-kb-act="verdict-approve"]')!);
    const note = within(dlg).getByRole("dialog", { name: "verdict note" }).querySelector("textarea")!;
    fireEvent.keyDown(note, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "comment actions" })).not.toBeNull();
    expect(within(dlg).queryByRole("dialog", { name: "verdict note" })).not.toBeNull();
    fireEvent.click(within(dlg).getByRole("button", { name: "cancel" }));
    expect(within(dlg).queryByRole("dialog", { name: "verdict note" })).toBeNull();
    fireEvent.keyDown(dlg, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "comment actions" })).toBeNull();
  });

  it("the row More sheet keeps every verb: expand, cite, tags, private, keep, delete", () => {
    render(<CommentsPanel {...props()} />);
    const row = document.querySelector('[data-comment-id="c1"]') as HTMLElement;
    fireEvent.click(within(row).getByLabelText("more comment verbs"));
    const dlg = screen.getByRole("dialog", { name: "comment verbs" });
    expect(within(dlg).getByRole("button", { name: /expand/ })).toBeTruthy();
    expect(dlg.querySelector('[data-kb-act="cite-comment"]')).not.toBeNull();
    expect(within(dlg).getByRole("button", { name: /tags/ })).toBeTruthy();
    expect(within(dlg).getByRole("button", { name: /make private/ }).getAttribute("aria-pressed")).toBe("false");
    expect(dlg.querySelector('[data-kb-act="keep-comment"]')).not.toBeNull();
    expect(within(dlg).getByRole("button", { name: "delete comment" })).toBeTruthy();
  });

  it("Keep is offered on open comments only", () => {
    render(<CommentsPanel {...props()} />);
    fireEvent.click(screen.getByRole("tab", { name: /^resolved/ }));
    const row = document.querySelector('[data-comment-id="c2"]') as HTMLElement;
    fireEvent.click(within(row).getByLabelText("more comment verbs"));
    const dlg = screen.getByRole("dialog", { name: "comment verbs" });
    expect(dlg.querySelector('[data-kb-act="keep-comment"]')).toBeNull();
  });

  it("Tags opens the existing inline tag editor", () => {
    render(<CommentsPanel {...props()} />);
    const row = document.querySelector('[data-comment-id="c1"]') as HTMLElement;
    fireEvent.click(within(row).getByLabelText("more comment verbs"));
    fireEvent.click(within(screen.getByRole("dialog", { name: "comment verbs" })).getByRole("button", { name: /tags/ }));
    expect(within(row).getByLabelText("comment tags")).toBeTruthy();
  });
});

describe("CommentsPanel on a phone - Delete goes through useConfirm", () => {
  beforeEach(() => stubMedia(true));

  function openDelete() {
    const row = document.querySelector('[data-comment-id="c1"]') as HTMLElement;
    fireEvent.click(within(row).getByLabelText("more comment verbs"));
    fireEvent.click(within(screen.getByRole("dialog", { name: "comment verbs" })).getByRole("button", { name: "delete comment" }));
  }

  it("a cancelled confirm never deletes", async () => {
    confirmMock.mockResolvedValue(false);
    const p = props();
    render(<CommentsPanel {...p} />);
    openDelete();
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(confirmMock.mock.calls[0][0]).toMatchObject({ title: "Delete this comment?", confirmLabel: "Delete" });
    await Promise.resolve();
    expect(p.onDeleteComment).not.toHaveBeenCalled();
  });

  it("a confirmed one deletes exactly once, and only after the confirm", async () => {
    let release: (v: boolean) => void = () => undefined;
    confirmMock.mockReturnValue(new Promise<boolean>((r) => (release = r)));
    const p = props();
    render(<CommentsPanel {...p} />);
    openDelete();
    await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
    expect(p.onDeleteComment).not.toHaveBeenCalled();
    release(true);
    await waitFor(() => expect(p.onDeleteComment).toHaveBeenCalledTimes(1));
    expect(p.onDeleteComment).toHaveBeenCalledWith("c1");
  });
});

describe("CommentsPanel on a phone - composer", () => {
  beforeEach(() => stubMedia(true));

  it("file-scope: [paperclip][editor][send] with a Format toggle and the mirror textarea", () => {
    const { container } = render(<CommentsPanel {...props()} />);
    const main = container.querySelector(".cp__file-scope .cp__pc-main")!;
    expect([...main.children].map((c) => c.getAttribute("data-cp-act") ?? c.className)).toEqual(["attach", "cp__pc-ed", "send"]);
    const send = within(main as HTMLElement).getByRole("button", { name: "add comment" });
    expect(send.className).toContain("cp__file-scope-btn");
    expect((send as HTMLButtonElement).disabled).toBe(true);
    const mirror = screen.getByLabelText("file-scope comment");
    expect(mirror.tagName).toBe("TEXTAREA");
    expect(mirror.getAttribute("data-phone")).toBe("1");
    fireEvent.change(mirror, { target: { value: "hello" } });
    expect((send as HTMLButtonElement).disabled).toBe(false);
    // The 15-button toolbar is not drawn by the panel; the editor owns the format row.
    expect(container.querySelector(".cme__toolbar")).toBeNull();
  });

  it("the Format toggle opens and closes the editor's format row", () => {
    render(<CommentsPanel {...props()} />);
    const fmt = screen.getByLabelText("format text");
    const mirror = screen.getByLabelText("file-scope comment");
    expect(fmt.getAttribute("aria-pressed")).toBe("false");
    expect(mirror.getAttribute("data-format-open")).toBe("0");
    fireEvent.click(fmt);
    expect(fmt.getAttribute("aria-pressed")).toBe("true");
    expect(fmt.getAttribute("aria-expanded")).toBe("true");
    expect(mirror.getAttribute("data-format-open")).toBe("1");
    fireEvent.click(fmt);
    expect(mirror.getAttribute("data-format-open")).toBe("0");
  });

  it("the private toggle reveals the tags input, and the note flag rides the create", () => {
    const p = props();
    render(<CommentsPanel {...p} />);
    expect(screen.queryByLabelText("tags for this comment")).toBeNull();
    const lock = screen.getByLabelText(/private note/);
    expect(lock.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(lock);
    expect(lock.getAttribute("aria-pressed")).toBe("true");
    fireEvent.change(screen.getByLabelText("tags for this comment"), { target: { value: "wording, fleet" } });
    fireEvent.change(screen.getByLabelText("file-scope comment"), { target: { value: "a note" } });
    fireEvent.click(screen.getByRole("button", { name: "add comment" }));
    const opts = (p.onAddComment as ReturnType<typeof vi.fn>).mock.calls[0][2];
    expect(opts.private).toBe(true);
    expect(opts.tags).toEqual(["wording", "fleet"]);
  });

  it("routed composer: cancel is an X in the caption, Send keeps its name", () => {
    const onCloseCompose = vi.fn();
    const { container } = render(
      <CommentsPanel
        {...props({
          composeAnchor: { kind: "section", id: "h1", tag: null, snippet: null },
          onCloseCompose,
        })}
      />,
    );
    const label = container.querySelector(".cp__compose-label")!;
    expect(label.textContent).toContain("commenting on:");
    expect(within(label as HTMLElement).getByLabelText("cancel comment")).toBeTruthy();
    expect(within(container.querySelector(".cp__compose") as HTMLElement).getByRole("button", { name: "add comment" })).toBeTruthy();
    expect(screen.getByLabelText("new comment body").getAttribute("data-phone")).toBe("1");
    expect(container.querySelector(".cp__compose-actions")).not.toBeNull();
  });
});

describe("CommentsPanel on a phone - states", () => {
  beforeEach(() => stubMedia(true));

  it("an empty list and a loading panel are StateCards", () => {
    const file = emptyReview("kb1", "art1", "Doc Title");
    const { container, rerender } = render(<CommentsPanel {...props({ file })} />);
    expect(container.querySelector(".cp__list .kb-statecard")?.textContent).toContain("no open comments");
    expect(container.querySelector(".cp__empty")).toBeNull();
    rerender(<CommentsPanel {...props({ file, loading: true })} />);
    expect(container.querySelector(".kb-statecard")).not.toBeNull();
    expect(container.querySelector(".cp__hint")).toBeNull();
  });
});

describe("CommentsPanel on desktop keeps no phone hook (the desktop tree itself is pinned by CommentsPanel.desk.dom.test)", () => {
  beforeEach(() => stubMedia(false));

  it("leaks no phone hook into the desktop markup", () => {
    const { container } = render(
      <CommentsPanel {...props({ onToggleAnnotate: () => undefined, onToggleErrata: () => undefined, onRequestFlash: () => undefined })} />,
    );
    for (const hook of ["data-cp-act", "cp__head--phone", "cp__row-actions--phone", "cp__portal", "cp__pc", "cme--phone", "kb-statecard"]) {
      expect(container.innerHTML).not.toContain(hook);
    }
    expect(container.querySelector(".cp__errata")).not.toBeNull();
    expect(container.querySelector(".cp__verdict")).not.toBeNull();
    expect(container.querySelector(".cp__file-scope-btn")?.textContent).toBe("add comment");
    expect(screen.getByLabelText(/private note/).tagName).toBe("INPUT");
  });
});

// POLISH-WEB - the one-time long-press hint reaches the phone comments head (it had no caller).
describe("CommentsPanel on a phone - long-press hint", () => {
  beforeEach(() => {
    stubMedia(true);
    vi.useFakeTimers();
    resetLongPressHintForTests();
    hint.mockClear();
  });
  afterEach(() => vi.useRealTimers());

  const hold = (el: Element) => {
    act(() => {
      const ev = new MouseEvent("pointerdown", { bubbles: true, cancelable: true, clientX: 10, clientY: 10 });
      Object.defineProperty(ev, "pointerType", { value: "touch" });
      el.dispatchEvent(ev);
    });
    act(() => void vi.advanceTimersByTime(1000));
    act(() => {
      const ev = new MouseEvent("pointerup", { bubbles: true, cancelable: true });
      Object.defineProperty(ev, "pointerType", { value: "touch" });
      el.dispatchEvent(ev);
    });
  };

  it("fires showIconHint on the first long press only, not the second", () => {
    render(<CommentsPanel {...props({ onToggleAnnotate: () => undefined })} />);
    hold(screen.getByLabelText("more comment actions"));
    expect(hint).toHaveBeenCalledTimes(1);
    hold(screen.getByLabelText("toggle annotate mode"));
    expect(hint).toHaveBeenCalledTimes(1);
  });
});
