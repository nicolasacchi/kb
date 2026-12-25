// @vitest-environment jsdom
//
// What was underlined in a book comes back as a private comment. The page never
// gets it, so the panel's row is the only place where it is seen: the whole
// passage, and there as soon as the panel is opened.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { emptyReview, type Comment, type ReviewFile } from "../api/client";
import { useReview } from "../hooks/useReview";
import { installMemStorage } from "../lib/memStorage.testutil";

vi.mock("../api/sse", () => ({ sse: { subscribeEvent: () => () => undefined } }));
vi.mock("./LazyMarkdownEditor", () => ({ default: () => null }));

import CommentsPanel from "./CommentsPanel";
import ConfirmProvider from "./ConfirmProvider";

const PASSAGE = `Elmer salì la scala con la lampada in mano, ${"un gradino dopo l'altro, ".repeat(30)}e in cima trovò Egon.`;

const comment = (over: Partial<Comment> & { id: string }): Comment =>
  ({
    status: "open",
    body: `> ${PASSAGE}\n\nUnderlined on the Kindle`,
    file: "faro",
    fileLabel: "Il faro",
    anchor: { kind: "selection", css_path: "p", offset: 0, snippet: PASSAGE.slice(0, 200) },
    author: "you",
    user: "serena",
    private: true,
    createdAt: "2026-12-20T10:00:00Z",
    replies: [],
    ...over,
  }) as Comment;

/// The review files of the daemon, by document.
let daemon: Record<string, Comment[]>;
const review = (id: string): ReviewFile => ({
  ...emptyReview("canon", id, "Il faro"),
  comments: daemon[id] ?? [],
});

function Reader({ id, open }: { id: string; open: boolean }) {
  const r = useReview("canon", id);
  if (!open || !r.file) return null;
  return (
    <CommentsPanel
      kb="canon"
      artifactId={id}
      sourceRelative={`${id}.md`}
      file={r.file}
      loading={r.loading}
      error={r.error}
      staleCommentIds={r.staleCommentIds}
      onAddComment={r.addComment}
      onAddReply={r.addReply}
      onResolveComment={r.resolveComment}
      onUnresolveComment={r.unresolveComment}
      onEditComment={r.editComment}
      onDeleteComment={r.deleteComment}
      onDetachAttachment={r.detachAttachment}
      onDetachReplyAttachment={r.detachReplyAttachment}
      onRequestFlash={() => undefined}
      activeCommentId={null}
    />
  );
}

function mount(id = "faro", open = true) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  const ui = (id: string, open: boolean) => (
    <QueryClientProvider client={client}>
      <ConfirmProvider>
        <Reader id={id} open={open} />
      </ConfirmProvider>
    </QueryClientProvider>
  );
  const c = render(ui(id, open));
  return { client, show: (id: string, open: boolean) => c.rerender(ui(id, open)) };
}

const row = async (words: string | RegExp) =>
  (await screen.findByText(words)).closest<HTMLElement>("[data-comment-id]")!;

/// jsdom has no layout: a folded passage is this much higher than its box.
function layOut({ hidden }: { hidden: number }) {
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(120);
  vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(120 + hidden);
}

beforeEach(() => {
  installMemStorage();
  daemon = { faro: [comment({ id: "u1" })] };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const id = /\/review\/([^/?]+)/.exec(url)?.[1];
      if (id) return Response.json(review(id), { headers: { etag: '"1"' } });
      throw new Error(`no answer for ${url}`);
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the row of an underline", () => {
  it("shows the whole passage once, and what it is", async () => {
    mount();
    const r = await row("Underlined on the Kindle");
    expect(r.querySelector("blockquote")!.textContent!.trim()).toBe(PASSAGE);
    // No cut-off copy of its first words beside it.
    expect(r.textContent!.split("Elmer salì").length - 1).toBe(1);
  });

  it("offers no jump, which would do nothing; a public comment keeps it", async () => {
    daemon.faro.push(comment({ id: "c1", private: false, body: "Chi è Egon?" }));
    mount();
    const jump = { name: "jump to anchor" };
    expect(within(await row("Underlined on the Kindle")).queryByRole("button", jump)).toBeNull();
    expect(within(await row("Chi è Egon?")).getByRole("button", jump)).toBeTruthy();
  });

  it("a long passage unfolds and folds again", async () => {
    layOut({ hidden: 200 });
    mount();
    const r = within(await row("Underlined on the Kindle"));
    fireEvent.click(r.getByRole("button", { name: "Show all" }));
    expect(document.querySelector(".cp__passage--folded")).toBeNull();
    fireEvent.click(r.getByRole("button", { name: "Show less" }));
    expect(document.querySelector(".cp__passage--folded")).not.toBeNull();
    expect(r.getByRole("button", { name: "Show all" })).toBeTruthy();
  });

  it("a short one has nothing to unfold", async () => {
    layOut({ hidden: 0 });
    mount();
    expect(within(await row("Underlined on the Kindle")).queryByRole("button", { name: "Show all" })).toBeNull();
  });
});

describe("underlines that came in meanwhile", () => {
  it("are there when the panel is opened, without a reload", async () => {
    daemon.faro = [];
    const { client, show } = mount("faro", false);
    await vi.waitFor(() => expect(client.getQueryData(["review", "canon", "faro"])).toBeTruthy());

    daemon.faro = [comment({ id: "u1" })];
    show("faro", true);
    expect(await row("Underlined on the Kindle")).toBeTruthy();
  });

  it("are there when another document comes under the open panel", async () => {
    daemon.nebbia = [];
    const { client, show } = mount("nebbia");
    await vi.waitFor(() => expect(client.getQueryData(["review", "canon", "nebbia"])).toBeTruthy());
    show("faro", true);
    await row("Underlined on the Kindle");

    daemon.nebbia = [comment({ id: "u2", body: "> La nebbia era fitta.\n\nUnderlined in Folio" })];
    show("nebbia", true);
    expect(await row("Underlined in Folio")).toBeTruthy();
  });
});
