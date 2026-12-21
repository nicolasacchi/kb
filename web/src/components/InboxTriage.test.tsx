// @vitest-environment jsdom
//
// PH2-TRIAGE-B — the inbox on a phone: no inline resolve/reply buttons (the
// thumb rail and swipe are the one visible path), the "needs you" mark on an
// agent comment nobody answered, and a swipe hint shown once per browser.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import type { InboxItem } from "../api/inbox";

const m = vi.hoisted(() => ({ info: vi.fn() }));
vi.mock("../lib/toast", () => ({
  toast: { info: m.info, ok: vi.fn(), err: vi.fn() },
}));
vi.mock("./ConfirmProvider", () => ({ useConfirm: () => async () => true }));

import {
  InboxCommentRow,
  SWIPE_HINT_KEY,
  awaitingReply,
  resetSwipeHintForTest,
  showSwipeHintOnce,
} from "./InboxTriage";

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

function row(swipeEnabled: boolean, it: InboxItem = item()) {
  return render(
    <MemoryRouter>
      <ul>
        <InboxCommentRow
          kb="canon"
          artifactId="a1"
          sourceRelative="a.html"
          item={it}
          active={false}
          swipeEnabled={swipeEnabled}
          onActivate={() => {}}
          onResolve={async () => {}}
        />
      </ul>
    </MemoryRouter>,
  );
}

afterEach(() => {
  cleanup();
  m.info.mockClear();
  resetSwipeHintForTest();
  vi.unstubAllGlobals();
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
  it("keeps both inline buttons on desktop and no attention mark", () => {
    const { container } = row(false);
    expect(container.querySelector('[data-kb-act="inbox-resolve"]')).not.toBeNull();
    expect(container.querySelector('[data-kb-act="inbox-reply"]')).not.toBeNull();
    expect(container.querySelector(".kb-attmark")).toBeNull();
  });
  it("marks an unanswered agent comment on the phone only", () => {
    expect(row(true).container.querySelector('[role="img"][aria-label="needs you"]')).not.toBeNull();
    cleanup();
    expect(row(true, item({ author: "you" })).container.querySelector(".kb-attmark")).toBeNull();
    cleanup();
    expect(row(true, item({ reply_count: 2 })).container.querySelector(".kb-attmark")).toBeNull();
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
