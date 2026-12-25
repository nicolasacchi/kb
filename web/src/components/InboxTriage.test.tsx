// @vitest-environment jsdom
//
// PH2-TRIAGE-B — the inbox on a phone: no inline resolve/reply buttons (the
// thumb rail and swipe are the one visible path), the "needs you" mark on an
// agent comment nobody answered, and a swipe hint shown once per browser.
// And the answer in place: its text outlives a reload and a failed send.
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { InboxItem } from "../api/inbox";
import type { Comment } from "../api/client";

const m = vi.hoisted(() => ({
  info: vi.fn(),
  ok: vi.fn(),
  err: vi.fn(),
  review: { file: null as null | { comments: unknown[] }, loading: false, error: null as string | null },
}));
vi.mock("../lib/toast", () => ({
  toast: { info: m.info, ok: m.ok, err: m.err },
}));
vi.mock("./ConfirmProvider", () => ({ useConfirm: () => async () => true }));
vi.mock("../hooks/useReview", () => ({ useReview: () => m.review }));
vi.mock("./CommentBody", () => ({
  default: ({ body }: { body: string }) => <div data-testid="md">{body}</div>,
}));

import {
  InboxCommentRow,
  SWIPE_HINT_KEY,
  awaitingReply,
  resetSwipeHintForTest,
  resolveWithUndo,
  showSwipeHintOnce,
} from "./InboxTriage";
import { readDraft, writeDraft } from "../lib/drafts";

function item(over: Partial<InboxItem> = {}): InboxItem {
  return {
    kb: "canon",
    artifact_id: "a1",
    source_relative: "a.html",
    title: "A",
    comment_id: "c1",
    excerpt: "please check",
    author: "claude",
    reply_count: 0,
    anchor: "file",
    stale: false,
    created_at: 1,
    updated_at: 1,
    ...over,
  };
}

type RowActions = {
  onAnswer?: (kb: string, artifactId: string, commentId: string, body: string) => Promise<void>;
  onResolve?: () => Promise<void>;
};

function Row({ swipeEnabled, it, onAnswer, onResolve }: { swipeEnabled: boolean; it: InboxItem } & RowActions) {
  const [answering, setAnswering] = useState<string | null>(null);
  return (
    <MemoryRouter>
      <ul>
        <InboxCommentRow
          kb="canon"
          artifactId="a1"
          sourceRelative="a.html"
          item={it}
          active={false}
          answering={answering === it.comment_id}
          swipeEnabled={swipeEnabled}
          onActivate={() => {}}
          onAnswering={setAnswering}
          onAnswer={onAnswer ?? (async () => {})}
          onResolve={onResolve ?? (async () => {})}
          onReopen={async () => {}}
        />
      </ul>
    </MemoryRouter>
  );
}

function row(swipeEnabled: boolean, it: InboxItem = item(), actions: RowActions = {}) {
  return render(<Row swipeEnabled={swipeEnabled} it={it} {...actions} />);
}

afterEach(() => {
  cleanup();
  m.review.file = null;
  resetSwipeHintForTest();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("InboxCommentRow provenance", () => {
  it("shows reader link, not the operator's role, for a reader-link row", () => {
    const { container } = row(false, item({ author: "you", user: "kindle-pw.3214b89c@reader" }));
    expect(container.querySelector(".inbox-comment__author")?.textContent).toBe("reader link");
  });

  it("keeps the role for an operator row", () => {
    const { container } = row(false, item({ author: "you", user: "alice" }));
    expect(container.querySelector(".inbox-comment__author")?.textContent).toBe("you");
  });
});

describe("InboxCommentRow phone branch", () => {
  it("renders no inline resolve/reply buttons when swipe (phone) is on", () => {
    const { container } = row(true);
    expect(container.querySelector('[data-kb-act="inbox-resolve"]')).toBeNull();
    expect(container.querySelector('[data-kb-act="inbox-reply"]')).toBeNull();
    expect(container.querySelector(".inbox-comment__actions")).toBeNull();
  });
  it("keeps the inline buttons on desktop, each with its word", () => {
    row(false);
    expect(screen.getByRole("button", { name: "resolve comment" }).textContent).toContain("Resolve");
    expect(screen.getByRole("button", { name: "reply to comment" }).textContent).toContain("Reply");
    expect(screen.getByRole("link", { name: "Open" }).getAttribute("href")).toContain("comment=c1");
  });
  it("marks an unanswered agent comment by shape and word, on both", () => {
    for (const phone of [true, false]) {
      const { container } = row(phone);
      expect(container.querySelector('[role="img"][aria-label="needs you"]')).not.toBeNull();
      expect(container.querySelector(".inbox-comment__needs")?.textContent).toContain("needs you");
      cleanup();
    }
    expect(row(true, item({ author: "you" })).container.querySelector(".kb-attmark")).toBeNull();
    cleanup();
    expect(row(true, item({ reply_count: 2 })).container.querySelector(".kb-attmark")).toBeNull();
  });
});

describe("answering in place", () => {
  const thread = (over: Partial<Comment> = {}): void => {
    m.review.file = {
      comments: [
        {
          id: "c1",
          author: "claude",
          body: "please check, the whole text",
          createdAt: "2026-01-01T00:00:00Z",
          replies: [],
          choices: [],
          ...over,
        },
      ],
    };
  };
  const field = () => screen.getByTestId("inbox-answer-text") as HTMLTextAreaElement;
  const openAnswer = () => fireEvent.click(screen.getByRole("button", { name: "reply to comment" }));

  it("opens the thread with its whole text and puts the keyboard in the field", () => {
    thread({ replies: [{ id: "r1", author: "you", body: "an earlier answer", createdAt: "2026-01-01T00:00:00Z", editedAt: null, choices: [], attachments: [] }] });
    row(false);
    openAnswer();
    expect(screen.getAllByTestId("md").map((n) => n.textContent)).toEqual([
      "please check, the whole text",
      "an earlier answer",
    ]);
    expect(document.activeElement).toBe(field());
  });

  it("sends the text, then drops the draft and closes", async () => {
    thread();
    const onAnswer = vi.fn(async () => {});
    row(false, item(), { onAnswer });
    openAnswer();
    fireEvent.change(field(), { target: { value: "  41 is right " } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(screen.queryByTestId("inbox-answer")).toBeNull());
    expect(onAnswer).toHaveBeenCalledWith("canon", "a1", "c1", "41 is right");
    expect(readDraft("canon", "a1", "reply:c1")).toBe("");
  });

  it("a failed send keeps the field and the text", async () => {
    thread();
    row(false, item(), { onAnswer: () => Promise.reject(new Error("down")) });
    openAnswer();
    fireEvent.change(field(), { target: { value: "41 is right" } });
    fireEvent.click(screen.getByRole("button", { name: "Send and resolve" }));
    await waitFor(() => expect(m.err).toHaveBeenCalled());
    expect(field().value).toBe("41 is right");
  });

  it("closing keeps the text for later and says so on the row; a reload finds it", () => {
    thread();
    const first = row(false);
    openAnswer();
    fireEvent.change(field(), { target: { value: "half an answer" } });
    fireEvent.keyDown(field(), { key: "Escape" });
    expect(screen.queryByTestId("inbox-answer")).toBeNull();
    expect(screen.getByText("answer not sent")).toBeTruthy();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "reply to comment" }));
    first.unmount();
    row(false);
    expect(screen.getByText("answer not sent")).toBeTruthy();
    openAnswer();
    expect(field().value).toBe("half an answer");
  });

  it("shares its draft with the reader's reply box for the same comment", () => {
    thread();
    writeDraft("canon", "a1", "reply:c1", "begun in the reader");
    row(false);
    openAnswer();
    expect(field().value).toBe("begun in the reader");
  });

  it("one tap sends an answer the agent offered, and resolves when it says so", async () => {
    thread({ choices: [{ label: "Apply", reply: "Apply it.", resolve: true }] });
    const onAnswer = vi.fn(async () => {});
    const onResolve = vi.fn(async () => {});
    row(false, item(), { onAnswer, onResolve });
    openAnswer();
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(onResolve).toHaveBeenCalled());
    expect(onAnswer).toHaveBeenCalledWith("canon", "a1", "c1", "Apply it.");
  });
});

describe("resolveWithUndo", () => {
  it("offers Undo, which reopens the same comment", async () => {
    const reopen = vi.fn(async () => {});
    resolveWithUndo("canon", "a1", "c1", async () => {}, reopen);
    await waitFor(() => expect(m.ok).toHaveBeenCalled());
    const action = m.ok.mock.calls[0]![1] as { label: string; onClick: () => void };
    expect(action.label).toBe("Undo");
    action.onClick();
    expect(reopen).toHaveBeenCalledWith("canon", "a1", "c1");
  });
});

describe("awaitingReply", () => {
  it("is true only for an agent comment with no reply", () => {
    expect(awaitingReply({ author: "claude", reply_count: 0 })).toBe(true);
    expect(awaitingReply({ author: "claude", reply_count: 1 })).toBe(false);
    expect(awaitingReply({ author: "you", reply_count: 0 })).toBe(false);
  });
});

describe("showSwipeHintOnce", () => {
  beforeEach(() => {
    localStorage.clear();
  });
  it("shows once, sets the browser-local flag, never again", () => {
    expect(showSwipeHintOnce()).toBe(true);
    expect(m.info).toHaveBeenCalledTimes(1);
    expect(m.info.mock.calls[0][0]).toBe("Swipe a row right to resolve, left to reply.");
    expect(localStorage.getItem(SWIPE_HINT_KEY)).toBe("1");
    resetSwipeHintForTest(); // a new page load: the flag in storage still holds
    expect(showSwipeHintOnce()).toBe(false);
    expect(m.info).toHaveBeenCalledTimes(1);
  });
  it("does not show when the flag is already set", () => {
    localStorage.setItem(SWIPE_HINT_KEY, "1");
    expect(showSwipeHintOnce()).toBe(false);
    expect(m.info).not.toHaveBeenCalled();
  });
  it("with throwing storage shows once per load", () => {
    const boom = {
      getItem: () => {
        throw new Error("denied");
      },
      setItem: () => {
        throw new Error("denied");
      },
    };
    vi.stubGlobal("localStorage", boom);
    expect(showSwipeHintOnce()).toBe(true);
    expect(showSwipeHintOnce()).toBe(false);
    expect(m.info).toHaveBeenCalledTimes(1);
  });
});
