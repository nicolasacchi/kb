// @vitest-environment jsdom
// PHUICONV - the Conversation rail on the phone: icon filter tabs, icon pager buttons, and the turn card
// as ONE row of 44 px verbs (open, copy, star, Paste prompt, More) with Paste excerpt, Save to queue,
// Copy answer and Note behind More. The desktop rail keeps its text verbs. The guards are the existing
// ones (the resend object is the real shape; only the network and the terminal are absent).

import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import type { ConvRow } from "../../api/generated/ConvRow";

const h = vi.hoisted(() => ({ phone: false }));
vi.mock("../../hooks/useIsMobile", () => ({ usePhonePanel: () => h.phone, useIsMobile: () => false }));
vi.mock("../../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));
vi.mock("../clipboard", () => ({ tryWriteClipboardText: vi.fn(async () => true) }));

import { ConversationList } from "./ConversationList";
import { ConvDetails, ConvFilterRow, ConvMetaRow } from "./ConvPagerBar";
import { mkRow } from "./convServer.testkit";
import type { ConvOrder } from "./convOrder";
import type { ConvPaging } from "./useConvPaging";
import type { ResendApi } from "./resend/useResend";
import { clearDrafts } from "../drafts";

function resendApi(phone: boolean, over: Partial<ResendApi> = {}): ResendApi {
  return {
    state: { ok: true },
    busy: false,
    project: "demo",
    phone,
    note: null,
    pastePrompt: vi.fn(async () => undefined),
    pasteExcerpt: vi.fn(async () => undefined),
    saveToQueue: vi.fn(async () => undefined),
    ...over,
  } as ResendApi;
}

function card(phone: boolean, row: ConvRow, resend = resendApi(phone)) {
  h.phone = phone;
  return render(
    <ConversationList termId="t1"
      rows={[row]}
      hrefFor={() => "/a/mem/sessions/x.html?turn=t-1"}
      resend={resend}
      mine={false}
      matches={new Set()}
      current={null}
      bookmarks={{ has: () => false, cursor: null, toggle: vi.fn() }}
      notes={{ get: () => undefined, save: () => "saved", remove: () => undefined }}
      copyAnswer={async () => ({ kind: "none" })}
    />,
  );
}

const paging = { busy: null, loaded: 3, total: 9, allHeld: false, loadEarlier: vi.fn() } as unknown as ConvPaging;
function meta(order: ConvOrder = "newest", onOrder = vi.fn()) {
  return render(
    <ConvMetaRow paging={paging} fresh="As of last capture, 2 min ago" onFirst={vi.fn()} onLatest={vi.fn()} order={order} onOrder={onOrder} bookmarkNav={null} hintOpen={false} onHintToggle={vi.fn()} />,
  );
}
function filters(onFilter = vi.fn()) {
  return render(
    <ConvFilterRow
      filters={["all", "questions", "answers", "bookmarks"]}
      filter="questions"
      onFilter={onFilter}
      bookmarkCount={4}
      noted={false}
      mine={false}
      onMine={vi.fn()}
      searchOpen={false}
      onSearchToggle={vi.fn()}
    />,
  );
}

const row = mkRow(1, 3);

afterEach(() => {
  cleanup();
  clearDrafts();
  h.phone = false;
});

describe("the pager buttons", () => {
  it("are icons on the phone with the same test ids and plain names", () => {
    h.phone = true;
    const { getByTestId } = meta();
    const first = getByTestId("conv-jump-first");
    const latest = getByTestId("conv-jump-latest");
    const details = getByTestId("conv-hint-toggle");
    expect(first.getAttribute("aria-label")).toBe("Oldest turn");
    expect(latest.getAttribute("aria-label")).toBe("Latest turn");
    expect(details.getAttribute("aria-label")).toBe("Details");
    for (const b of [first, latest, details]) {
      expect(b.textContent).toBe("");
      expect(b.querySelector("svg")).not.toBeNull();
    }
  });

  it.each([
    ["newest", ["conv-jump-latest", "conv-jump-first", "conv-hint-toggle"]],
    ["oldest", ["conv-jump-first", "conv-jump-latest", "conv-hint-toggle"]],
  ] as const)("%s first: one row, the end that is on top comes first and its arrow is up", (order, ids) => {
    h.phone = true;
    const { container } = meta(order);
    const buttons = Array.from(container.querySelectorAll<HTMLElement>(".kb-convrail__pagerbtns > button"));
    expect(buttons.map((b) => b.dataset.testid)).toEqual(ids);
    // Icon.ArrowUp, then Icon.ArrowDown.
    expect(buttons[0].querySelector("path")!.getAttribute("d")).toBe("m4 7 4-4 4 4M8 3v10");
    expect(buttons[1].querySelector("path")!.getAttribute("d")).toBe("m4 9 4 4 4-4M8 13V3");
  });

  it("the order is a word button behind Details on the phone, and an icon in the row on desktop", () => {
    h.phone = true;
    const onOrder = vi.fn();
    const details = render(<ConvDetails order="newest" onOrder={onOrder} />);
    expect(details.getByTestId("conv-order").textContent).toBe("Newest first");
    fireEvent.click(details.getByTestId("conv-order"));
    expect(onOrder).toHaveBeenLastCalledWith("oldest");
    details.unmount();

    h.phone = false;
    const row = meta("oldest", onOrder);
    const button = row.getByTestId("conv-order");
    expect(button.textContent).toBe("");
    expect(button.getAttribute("aria-label")).toBe("Oldest first");
    fireEvent.click(button);
    expect(onOrder).toHaveBeenLastCalledWith("newest");
    row.unmount();
    expect(render(<ConvDetails order="newest" onOrder={onOrder} />).queryByTestId("conv-order")).toBeNull();
  });

  it("keep their words on desktop", () => {
    const { getByTestId } = meta();
    expect(getByTestId("conv-jump-first").textContent).toBe("Oldest");
    expect(getByTestId("conv-jump-latest").textContent).toBe("Latest");
    expect(getByTestId("conv-hint-toggle").textContent).toBe("i");
    expect(getByTestId("conv-hint-toggle").getAttribute("aria-label")).toBe("About live capture");
  });
});

describe("the filter tabs", () => {
  it("are icon-only radios on the phone, named by aria-label, the selected one checked", () => {
    h.phone = true;
    const onFilter = vi.fn();
    const { getByTestId } = filters(onFilter);
    const labels = ["all", "questions", "answers", "bookmarks"].map((f) => getByTestId(`conv-filter-${f}`).getAttribute("aria-label"));
    expect(labels).toEqual(["All", "Questions", "Answers", "Bookmarks (4)"]);
    for (const f of ["all", "questions", "answers"]) {
      const b = getByTestId(`conv-filter-${f}`);
      expect(b.getAttribute("role")).toBe("radio");
      expect(b.textContent).toBe("");
      expect(b.querySelector("svg")).not.toBeNull();
    }
    expect(getByTestId("conv-filter-questions").getAttribute("aria-checked")).toBe("true");
    fireEvent.click(getByTestId("conv-filter-answers"));
    expect(onFilter).toHaveBeenCalledWith("answers");
  });

  it("keep their words on desktop", () => {
    const { getByTestId } = filters();
    expect(getByTestId("conv-filter-answers").textContent).toBe("Answers");
  });
});

describe("long-press labels (PHUIPOL1)", () => {
  const press = (el: HTMLElement) => {
    const ev = new MouseEvent("pointerdown", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 });
    Object.defineProperty(ev, "pointerType", { value: "touch" });
    act(() => void el.dispatchEvent(ev));
    act(() => void vi.advanceTimersByTime(500));
  };
  afterEach(() => vi.useRealTimers());

  it("the phone Bookmarks tab has no text content, so a long press names it with its count", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    h.phone = true;
    const r = render(
      <ConvFilterRow
        filters={["all", "bookmarks"]}
        filter="all"
        onFilter={vi.fn()}
        bookmarkCount={3}
        noted={false}
        mine={false}
        onMine={vi.fn()}
        searchOpen={false}
        onSearchToggle={vi.fn()}
      />,
    );
    const tab = r.getByTestId("conv-filter-bookmarks");
    expect(tab.textContent).toBe("");
    expect(tab.querySelector(".kb-convrail__bmcount")?.getAttribute("data-count")).toBe("3");
    press(tab);
    expect(r.container.querySelector(".kb-longlabel")?.textContent).toBe("Bookmarks (3)");
  });

  it("the desktop Bookmarks tab (DK-TERM-B) is an icon tab: the name stays as hidden text, the digit is a data-count badge", () => {
    const r = filters();
    const tab = r.getByTestId("conv-filter-bookmarks");
    expect(tab.textContent).toBe("Bookmarks");
    expect(tab.querySelector(".kb-convrail__bmcount")?.getAttribute("data-count")).toBe("4");
  });

  it("the phone More button shows its name on a long press", () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const { getByTestId, container } = card(true, row);
    press(getByTestId("conv-more"));
    expect(container.querySelector(".kb-longlabel")?.textContent).toBe(`More actions for turn ${row.n}`);
  });
});

describe("the turn card", () => {
  it("shows open, copy, star and a text Paste prompt with a Send glyph, then More, all in one actions row", () => {
    const { getByTestId, container } = card(true, row);
    const actions = getByTestId("conv-actions");
    const kids = Array.from(actions.querySelectorAll("a, button")).map((e) => (e as HTMLElement).dataset.testid);
    expect(kids).toEqual(["conv-jump", "conv-copy", "conv-bookmark", "conv-paste-prompt", "conv-more"]);
    for (const id of ["conv-jump", "conv-copy", "conv-bookmark", "conv-more"]) {
      expect(getByTestId(id).textContent, id).toBe("");
      expect(getByTestId(id).querySelector("svg"), id).not.toBeNull();
      expect(getByTestId(id).getAttribute("aria-label"), id).toBeTruthy();
    }
    const paste = getByTestId("conv-paste-prompt");
    expect(paste.textContent).toBe("Paste prompt");
    expect(paste.querySelector("svg")).not.toBeNull();
    // Nothing else is visible: the set is fixed.
    expect(container.querySelector('[data-testid="conv-paste-excerpt"]')).toBeNull();
    expect(container.querySelector('[data-testid="conv-save-queue"]')).toBeNull();
    expect(container.querySelector('[data-testid="conv-copy-answer"]')).toBeNull();
    expect(container.querySelector('[data-testid="conv-note-toggle"]')).toBeNull();
    // The prompt is one caption line led by the turn number.
    expect(container.querySelector(".kb-convrail__prompt")?.textContent).toBe(`#${row.n} ${row.prompt}`);
  });

  it("More holds Paste excerpt, Save to queue (with a Plus), Copy answer and Note", () => {
    const resend = resendApi(true);
    const { getByTestId, queryByTestId } = card(true, row, resend);
    const more = getByTestId("conv-more");
    expect(more.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(more);
    expect(getByTestId("conv-more").getAttribute("aria-expanded")).toBe("true");
    const menu = getByTestId("conv-more-menu");
    const ids = Array.from(menu.querySelectorAll("button")).map((b) => b.dataset.testid);
    expect(ids).toEqual(["conv-paste-excerpt", "conv-save-queue", "conv-copy-answer", "conv-note-toggle"]);
    expect(getByTestId("conv-save-queue").textContent).toBe("Save to queue");
    expect(getByTestId("conv-save-queue").querySelector("svg")).not.toBeNull();
    // The existing handlers are the ones that run.
    // Each action closes the menu, so it is reopened between clicks.
    fireEvent.click(getByTestId("conv-paste-excerpt"));
    expect(queryByTestId("conv-more-menu")).toBeNull();
    fireEvent.click(getByTestId("conv-more"));
    fireEvent.click(getByTestId("conv-save-queue"));
    expect(queryByTestId("conv-more-menu")).toBeNull();
    fireEvent.click(getByTestId("conv-paste-prompt"));
    expect(resend.pasteExcerpt).toHaveBeenCalledWith(row);
    expect(resend.saveToQueue).toHaveBeenCalledWith(row);
    expect(resend.pastePrompt).toHaveBeenCalledWith(row);
    expect(getByTestId("conv-more").getAttribute("aria-expanded")).toBe("false");
  });

  it("the paste guard is unchanged: a blocked or absent session disables the paste verbs, not the icons", () => {
    const { getByTestId } = card(true, row, resendApi(true, { state: { ok: false, caption: "blocked" } as ResendApi["state"] }));
    expect(getByTestId("conv-paste-prompt").hasAttribute("disabled")).toBe(true);
    expect(getByTestId("conv-copy").hasAttribute("disabled")).toBe(false);
    fireEvent.click(getByTestId("conv-more"));
    expect(getByTestId("conv-paste-excerpt").hasAttribute("disabled")).toBe(true);
  });

  it("keeps the soft keyboard: the phone buttons never take focus", () => {
    const { getByTestId } = card(true, row);
    for (const id of ["conv-paste-prompt", "conv-more"]) {
      expect(getByTestId(id).getAttribute("tabindex")).toBe("-1");
      const down = new Event("pointerdown", { bubbles: true, cancelable: true });
      getByTestId(id).dispatchEvent(down);
      expect(down.defaultPrevented, id).toBe(true);
    }
  });

  it("the desktop card keeps its text verbs and its head row", () => {
    const { getByTestId, container } = card(false, row);
    expect(container.querySelector('[data-testid="conv-actions"]')).toBeNull();
    expect(getByTestId("conv-jump").textContent).toBe("Open turn");
    expect(getByTestId("conv-copy").textContent).toBe("Copy excerpt");
    expect(getByTestId("conv-copy-answer").textContent).toBe("Copy answer");
    expect(getByTestId("conv-paste-prompt").textContent).toBe("Paste prompt");
    expect(getByTestId("conv-paste-excerpt").textContent).toBe("Paste excerpt");
    expect(getByTestId("conv-save-queue").textContent).toBe("Save to queue");
    expect(container.querySelector('[data-testid="conv-more"]')).toBeNull();
    expect(container.querySelector(".kb-convrail__head .kb-convrail__n")?.textContent).toBe(`#${row.n}`);
    expect(container.querySelector(".kb-convrail__row")?.hasAttribute("data-phone")).toBe(false);
  });
});
