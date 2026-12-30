// @vitest-environment jsdom
//
// OL R1 — the ContextBar keeps four actions visible (annotate, add to list,
// share, More); anchor / copy link / split / folio / fullscreen / bare live in
// the More menu, each row keeping its `data-kb-act` and showing its key.
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { renderToStaticMarkup } from "react-dom/server";
import { Icon } from "@kb/ui/icons";
import ContextBar from "./ContextBar";
import { resetLongPressHintForTests } from "@kb/ui/useLongPressLabel";

const hintMock = vi.hoisted(() => vi.fn());
vi.mock("../../lib/iconHint", () => ({ showIconHint: hintMock, ICON_HINT_MESSAGE: "hint" }));

const toggleMock = vi.hoisted(() => vi.fn());
vi.mock("../../hooks/useAnchors", () => ({
  useAnchors: () => ({ isAnchored: () => false, toggle: toggleMock }),
}));
// PH2-BAR: `useIsMobile` is switchable per test (default: desktop).
const phone = vi.hoisted(() => ({ on: false }));
vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => phone.on }));
vi.mock("../lists/AddToListButton", () => ({
  // Headless on a phone (the list sheet is the component's own).
  default: () => (phone.on ? null : <button data-kb-act="add-to-list" type="button" />),
}));
vi.mock("../ShareModal", () => ({
  default: () => <div data-testid="share-modal" />,
}));
vi.mock("../EbookModal", () => ({
  default: ({ source }: { source: { kb: string; target: string } }) => (
    <div data-testid="ebook-modal">{`${source.kb} ${source.target}`}</div>
  ),
}));
const confirmMock = vi.hoisted(() => vi.fn());
const excludeMock = vi.hoisted(() => vi.fn());
vi.mock("../ConfirmProvider", () => ({ useConfirm: () => confirmMock }));
vi.mock("../../api/client", () => ({ excludeArtifact: excludeMock }));

afterEach(cleanup);

const acts = (root: ParentNode) =>
  Array.from(root.querySelectorAll("[data-kb-act]")).map((n) =>
    n.getAttribute("data-kb-act"),
  );

function bar(extra: Partial<React.ComponentProps<typeof ContextBar>> = {}) {
  return render(
    <MemoryRouter>
      <ContextBar
        kb="k"
        id="a1"
        title="T"
        filename="f.html"
        isIndex={false}
        sourceRelative="f.html"
        reviewActive
        onToggleAnnotate={() => {}}
        onFullscreen={() => {}}
        onSplit={() => {}}
        onToggleFolio={() => {}}
        bareUrl="https://example.test/f.html"
        {...extra}
      />
    </MemoryRouter>,
  );
}

describe("ContextBar desktop bar (DK-READER)", () => {
  // Both sides go through the same jsdom serializer, so a glyph compares by its drawing.
  const svg = (el: React.ReactElement) => {
    const host = document.createElement("div");
    host.innerHTML = renderToStaticMarkup(el);
    return host.firstElementChild!.outerHTML;
  };
  const iconOf = (n: Element | null) => n?.querySelector("svg")?.outerHTML ?? "";

  it("back is an icon button with the arrow glyph, the tooltip and no literal arrow character", () => {
    const { container } = bar();
    const back = container.querySelector<HTMLElement>(".kb-ctxbar__back")!;
    expect(back.tagName).toBe("BUTTON");
    expect(back.getAttribute("aria-label")).toBe("Back to Library");
    expect(back.getAttribute("title")).toBe("Back to Library");
    expect(back.textContent).toBe("");
    expect(back.textContent).not.toContain("\u2190");
    expect(back.className).toContain("kb-ibtn");
    expect(iconOf(back)).toBe(svg(<Icon.ArrowLeft aria-hidden="true" />));
  });

  it("shows the title of the document, with the file name as its tooltip", () => {
    const { container } = bar({ title: "Backup plan", filename: "note-7.md" });
    const name = container.querySelector<HTMLElement>(".kb-ctxbar__crumb b")!;
    expect(name.textContent).toBe("Backup plan");
    expect(name.getAttribute("title")).toBe("note-7.md");
    cleanup();
    expect(bar({ title: "", filename: "note-7.md" }).container.querySelector(".kb-ctxbar__crumb b")?.textContent).toBe("note-7.md");
  });

  it("the neighbours of the folder are the first rows of More, with their keys and where you are", () => {
    const onPrev = vi.fn();
    const onNext = vi.fn();
    const { container } = bar({ onPrev, onNext, position: 2, total: 9 });
    expect(acts(container)).not.toContain("next");
    const open = () => fireEvent.click(container.querySelector('[data-kb-act="more"]')!);
    const row = (a: string) => container.querySelector<HTMLElement>(`[role="menu"] [data-kb-act="${a}"]`)!;
    open();
    expect(acts(container.querySelector('[role="menu"]')!).slice(0, 2)).toEqual(["next", "prev"]);
    expect(container.querySelector('[role="menu"]')!.textContent).toContain("2 of 9 in this folder");
    expect(row("next").textContent).toContain("Next in this folder");
    expect(row("next").querySelector(".kb-keycap")?.textContent).toBe("]");
    expect(row("prev").textContent).toContain("Previous in this folder");
    expect(row("prev").querySelector(".kb-keycap")?.textContent).toBe("[");
    fireEvent.click(row("next"));
    open();
    fireEvent.click(row("prev"));
    expect(onNext).toHaveBeenCalledTimes(1);
    expect(onPrev).toHaveBeenCalledTimes(1);
  });

  it("annotate is a pressed-state icon button and the list button is an icon", () => {
    const { container, rerender } = bar({ annotateMode: false });
    const pen = () => container.querySelector<HTMLElement>('[data-kb-act="annotate"]')!;
    expect(pen().textContent).toBe("");
    expect(pen().getAttribute("aria-pressed")).toBe("false");
    rerender(
      <MemoryRouter>
        <ContextBar
          kb="k"
          id="a1"
          title="T"
          filename="f.html"
          isIndex={false}
          sourceRelative="f.html"
          reviewActive
          annotateMode
          onToggleAnnotate={() => {}}
        />
      </MemoryRouter>,
    );
    expect(pen().getAttribute("aria-pressed")).toBe("true");
  });

  it("Share keeps its visible word", () => {
    const { container } = bar();
    const share = container.querySelector<HTMLElement>('[data-kb-act="share"]')!;
    expect(share.textContent).toContain("share");
    expect(share.querySelector(".kb-ctxbar__lbl")?.textContent).toBe("share");
  });

  it("More is a Menu: role=menu, every data-kb-act row, menuitem roles, and the glyphs the unit names", () => {
    const { container } = bar({
      reading: { pressed: false, onToggle: () => {} },
    });
    const more = container.querySelector<HTMLElement>('[data-kb-act="more"]')!;
    expect(more.getAttribute("aria-haspopup")).toBe("menu");
    fireEvent.click(more);
    expect(more.getAttribute("aria-expanded")).toBe("true");
    const menu = container.querySelector('[role="menu"]')!;
    const rows = Array.from(menu.querySelectorAll<HTMLElement>('[role^="menuitem"]'));
    expect(rows.map((r) => r.getAttribute("data-kb-act"))).toEqual([
      "reading",
      "anchor",
      "copy-link",
      "split",
      "folio",
      "fullscreen",
      "bare",
      "download",
      "ebook",
      "exclude",
    ]);
    // On/off rows are checkboxes: aria-pressed is not allowed inside a menu.
    expect(menu.querySelector("[aria-pressed]")).toBeNull();
    expect(
      Array.from(menu.querySelectorAll('[role="menuitemcheckbox"][aria-checked="false"]')).map((r) =>
        r.getAttribute("data-kb-act"),
      ),
    ).toEqual(["reading", "anchor", "folio"]);
    const row = (a: string) => menu.querySelector(`[data-kb-act="${a}"]`);
    expect(iconOf(row("exclude"))).toBe(svg(<Icon.EyeOff aria-hidden="true" />));
    expect(iconOf(row("split"))).toBe(svg(<Icon.SplitView aria-hidden="true" />));
    expect(iconOf(row("folio"))).toBe(svg(<Icon.File aria-hidden="true" />));
    const key = (a: string) => row(a)!.querySelector(".kb-keycap")?.textContent;
    expect(key("reading")).toBe("r");
    expect(key("fullscreen")).toBe("o");
    expect(key("bare")).toBe("b");
    expect(key("split")).toBe("w v");
  });

  it("Open bare opens the artifact origin without a referrer", () => {
    const open = vi.spyOn(window, "open").mockImplementation(() => null);
    const { container } = bar();
    fireEvent.click(container.querySelector('[data-kb-act="more"]')!);
    fireEvent.click(container.querySelector('[data-kb-act="bare"]')!);
    expect(open).toHaveBeenCalledWith(
      "https://example.test/f.html",
      "_blank",
      "noopener,noreferrer",
    );
    open.mockRestore();
  });
});

describe("ContextBar More menu", () => {
  it("shows only annotate, add-to-list, share and More until opened", () => {
    const { container } = bar();
    expect(acts(container)).toEqual(["annotate", "add-to-list", "share", "more"]);
  });

  it("moves the other verbs into the menu with their data-kb-act and keys", () => {
    const { container } = bar();
    fireEvent.click(container.querySelector('[data-kb-act="more"]')!);
    const menu = container.querySelector('[role="menu"]')!;
    expect(acts(menu)).toEqual([
      "anchor",
      "copy-link",
      "split",
      "folio",
      "fullscreen",
      "bare",
      "download",
      "ebook",
      "exclude",
    ]);
    const key = (a: string) =>
      menu.querySelector(`[data-kb-act="${a}"] .kb-keycap`)?.textContent;
    expect(key("anchor")).toBe("a");
    expect(key("fullscreen")).toBe("o");
    expect(key("bare")).toBe("b");
  });

  it("runs the action and closes; Escape closes too", () => {
    const onFullscreen = vi.fn();
    const { container } = bar({ onFullscreen });
    const more = () => container.querySelector('[data-kb-act="more"]')!;
    fireEvent.click(more());
    fireEvent.click(container.querySelector('[data-kb-act="fullscreen"]')!);
    expect(onFullscreen).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[role="menu"]')).toBeNull();
    fireEvent.click(more());
    expect(container.querySelector('[role="menu"]')).not.toBeNull();
    // The Menu owns Escape (it listens inside its own wrapper, not on document).
    fireEvent.keyDown(container.querySelector('[role="menu"]')!, { key: "Escape" });
    expect(container.querySelector('[role="menu"]')).toBeNull();
  });

  it("Download triggers the raw-source download and closes the menu", () => {
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const { container } = bar();
    fireEvent.click(container.querySelector('[data-kb-act="more"]')!);
    fireEvent.click(container.querySelector('[data-kb-act="download"]')!);
    expect(click).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[role="menu"]')).toBeNull();
    click.mockRestore();
  });

  it("Make an ebook opens the dialog for this document", () => {
    const { container, getByTestId } = bar();
    fireEvent.click(container.querySelector('[data-kb-act="more"]')!);
    const row = container.querySelector('[data-kb-act="ebook"]')!;
    expect(row.textContent).toContain("Make an ebook");
    fireEvent.click(row);
    expect(container.querySelector('[role="menu"]')).toBeNull();
    expect(getByTestId("ebook-modal").textContent).toBe("k f.html");
  });

  it("omits rows whose handler is absent", () => {
    const { container } = bar({
      onSplit: undefined,
      onToggleFolio: undefined,
      bareUrl: undefined,
    });
    fireEvent.click(container.querySelector('[data-kb-act="more"]')!);
    expect(acts(container.querySelector('[role="menu"]')!)).toEqual([
      "anchor",
      "copy-link",
      "fullscreen",
      "download",
      "ebook",
      "exclude",
    ]);
  });

  it("Exclude from index asks via useConfirm first and only then calls the API", async () => {
    confirmMock.mockResolvedValueOnce(false);
    const { container } = bar();
    fireEvent.click(container.querySelector('[data-kb-act="more"]')!);
    fireEvent.click(container.querySelector('[data-kb-act="exclude"]')!);
    await Promise.resolve();
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(excludeMock).not.toHaveBeenCalled();

    confirmMock.mockResolvedValueOnce(true);
    excludeMock.mockResolvedValueOnce(undefined);
    fireEvent.click(container.querySelector('[data-kb-act="more"]')!);
    fireEvent.click(container.querySelector('[data-kb-act="exclude"]')!);
    await vi.waitFor(() => expect(excludeMock).toHaveBeenCalledWith("k", "f.html"));
  });
});

describe("ContextBar reading-mode row (OL READ2)", () => {
  const open = (c: HTMLElement) =>
    fireEvent.click(c.querySelector('[data-kb-act="more"]')!);
  const row = (c: HTMLElement) =>
    c.querySelector<HTMLButtonElement>('[role="menu"] [data-kb-act="reading"]')!;

  it("is the FIRST menu row, shows its key, and leaves the folio row where it was", () => {
    const { container } = bar({
      reading: { pressed: false, onToggle: () => {} },
    });
    open(container);
    expect(acts(container.querySelector('[role="menu"]')!)).toEqual([
      "reading",
      "anchor",
      "copy-link",
      "split",
      "folio",
      "fullscreen",
      "bare",
      "download",
      "ebook",
      "exclude",
    ]);
    expect(row(container).querySelector(".kb-keycap")?.textContent).toBe("r");
  });

  it("is absent without a reading prop (native notes, panes with no iframe)", () => {
    const { container } = bar();
    open(container);
    expect(row(container)).toBeNull();
  });

  it("pressed follows the prop (the ack), and a click toggles and closes", () => {
    const onToggle = vi.fn();
    const { container, rerender } = bar({ reading: { pressed: false, onToggle } });
    open(container);
    expect(row(container).getAttribute("aria-checked")).toBe("false");
    fireEvent.click(row(container));
    expect(onToggle).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[role="menu"]')).toBeNull();
    rerender(
      <MemoryRouter>
        <ContextBar
          kb="k"
          id="a1"
          title="T"
          filename="f.html"
          isIndex={false}
          sourceRelative="f.html"
          onFullscreen={() => {}}
          reading={{ pressed: true, onToggle }}
        />
      </MemoryRouter>,
    );
    open(container);
    expect(row(container).getAttribute("aria-checked")).toBe("true");
    expect(row(container).className).toContain("is-on");
  });

  it("an unsuitable page disables the row, shows why, and a click does nothing", () => {
    const onToggle = vi.fn();
    const { container } = bar({
      reading: { pressed: false, unsuitable: "This page opts out", onToggle },
    });
    open(container);
    expect(row(container).disabled).toBe(true);
    expect(row(container).parentElement!.querySelector(".kb-menu__reason")?.textContent).toBe(
      "This page opts out",
    );
    fireEvent.click(row(container));
    expect(onToggle).not.toHaveBeenCalled();
  });

  it("folio and reading toggle independently", () => {
    const onToggle = vi.fn();
    const onToggleFolio = vi.fn();
    const { container } = bar({
      folio: true,
      onToggleFolio,
      reading: { pressed: false, onToggle },
    });
    open(container);
    expect(
      container.querySelector('[data-kb-act="folio"]')!.getAttribute("aria-checked"),
    ).toBe("true");
    expect(row(container).getAttribute("aria-checked")).toBe("false");
    fireEvent.click(row(container));
    expect(onToggle).toHaveBeenCalledTimes(1);
    expect(onToggleFolio).not.toHaveBeenCalled();
  });
});


// PH2-BAR - the phone bar: one row of six controls, every other verb in the
// More sheet, each keeping its `data-kb-act`.
describe("ContextBar phone bar (PH2-BAR)", () => {
  const flow = {
    entries: [
      { kb: "k", sourceRelative: "a.html", title: "First", ts: 1 },
      { kb: "k", sourceRelative: "b.html", title: "Second", ts: 2, sec: "s1" },
    ],
    onBack: vi.fn(),
    onJump: vi.fn(),
  } as unknown as NonNullable<React.ComponentProps<typeof ContextBar>["flow"]>;

  const phoneBar = (extra: Partial<React.ComponentProps<typeof ContextBar>> = {}) => {
    phone.on = true;
    return bar({
      onPrev: vi.fn(),
      onNext: vi.fn(),
      position: 3,
      total: 40,
      onToggleInspector: vi.fn(),
      onOpenComments: vi.fn(),
      commentCount: 2,
      reading: { pressed: false, onToggle: vi.fn() },
      flow,
      ...extra,
    });
  };
  const openMore = (c: HTMLElement) =>
    fireEvent.click(c.querySelector('[data-kb-act="more"]')!);
  const sheet = (c: HTMLElement) => c.querySelector<HTMLElement>("[data-kb-sheet]")!;
  const row = (c: HTMLElement, a: string) =>
    sheet(c).querySelector<HTMLElement>(`[data-kb-act="${a}"]`)!;

  afterEach(() => {
    phone.on = false;
    vi.clearAllMocks();
  });

  it("renders exactly back, title, full screen, comments, tools and More", () => {
    const { container } = phoneBar();
    const barEl = container.querySelector(".kb-ctxbar")!;
    expect(barEl.classList.contains("kb-ctxbar--phone")).toBe(true);
    expect(
      Array.from(barEl.children).map(
        (n) => n.getAttribute("data-kb-act") ?? n.className.split(" ")[0],
      ),
    ).toEqual([
      "kb-ctxbar__back",
      "kb-ctxbar__title",
      "fullscreen",
      "comments",
      "inspect",
      "more",
    ]);
    expect(barEl.querySelector(".kb-ctxbar__title")!.textContent).toBe("T");
    for (const gone of [
      ".kb-ctxbar__crumb",
      '[data-kb-act="share"]',
      '[data-kb-act="add-to-list"]',
      '[data-kb-act="annotate"]',
    ])
      expect(barEl.querySelector(gone)).toBeNull();
  });

  it("the comments icon calls onOpenComments and carries the open count", () => {
    const onOpenComments = vi.fn();
    const { container } = phoneBar({ onOpenComments });
    const btn = container.querySelector<HTMLElement>('[data-kb-act="comments"]')!;
    expect(btn.getAttribute("aria-label")).toBe("comments, 2 open");
    expect(btn.querySelector(".kb-ibtn__badge")!.textContent).toBe("2");
    fireEvent.click(btn);
    expect(onOpenComments).toHaveBeenCalledTimes(1);
  });

  it("the comments icon is absent without onOpenComments (no active review)", () => {
    const { container } = phoneBar({ onOpenComments: undefined });
    expect(container.querySelector('[data-kb-act="comments"]')).toBeNull();
  });

  it("the tools button keeps its aria contract and toggles the inspector", () => {
    const onToggleInspector = vi.fn();
    const { container } = phoneBar({ onToggleInspector, inspectorOpen: true });
    const btn = container.querySelector<HTMLElement>('[data-kb-act="inspect"]')!;
    expect(btn.getAttribute("aria-controls")).toBe("kb-reader-sheet");
    expect(btn.getAttribute("aria-expanded")).toBe("true");
    expect(btn.getAttribute("aria-label")).toBe("reader tools, 2 open comments");
    fireEvent.click(btn);
    expect(onToggleInspector).toHaveBeenCalledTimes(1);
  });

  it("the back control keeps its class and name", () => {
    const { container } = phoneBar();
    const back = container.querySelector(".kb-ctxbar__back")!;
    expect(back.getAttribute("aria-label")).toBe("Back to Library");
  });

  it("the full screen icon calls onFullscreen", () => {
    const onFullscreen = vi.fn();
    const { container } = phoneBar({ onFullscreen });
    fireEvent.click(container.querySelector('[data-kb-act="fullscreen"]')!);
    expect(onFullscreen).toHaveBeenCalledTimes(1);
  });

  it("More opens a sheet (not the popover) holding every other act, once each", () => {
    const { container } = phoneBar();
    openMore(container);
    expect(container.querySelector('[role="menu"]')).toBeNull();
    const got = acts(sheet(container));
    expect(got).toEqual([
      "next",
      "prev",
      "annotate",
      "reading",
      "add-to-list",
      "share",
      "anchor",
      "copy-link",
      "folio",
      "fullscreen",
      "bare",
      "download",
      "ebook",
      "exclude",
      "flow-back",
      "flow-jump-0",
      "flow-jump-1",
    ]);
    // split is desktop-only.
    expect(got).not.toContain("split");
  });

  it("omits rows whose handler is absent", () => {
    const { container } = phoneBar({
      onPrev: undefined,
      onNext: undefined,
      onToggleAnnotate: undefined,
      onToggleFolio: undefined,
      bareUrl: undefined,
      reading: undefined,
      flow: undefined,
    });
    openMore(container);
    expect(acts(sheet(container))).toEqual([
      "add-to-list",
      "share",
      "anchor",
      "copy-link",
      "fullscreen",
      "download",
      "ebook",
      "exclude",
    ]);
  });

  const selects: Array<[string, Partial<React.ComponentProps<typeof ContextBar>>, string]> = [
    ["prev", { onPrev: vi.fn() }, "onPrev"],
    ["next", { onNext: vi.fn() }, "onNext"],
    ["annotate", { onToggleAnnotate: vi.fn() }, "onToggleAnnotate"],
    ["folio", { onToggleFolio: vi.fn() }, "onToggleFolio"],
    ["fullscreen", { onFullscreen: vi.fn() }, "onFullscreen"],
  ];
  for (const [a, props, key] of selects) {
    it(`${a} row fires its handler and closes the sheet`, () => {
      const { container } = phoneBar(props);
      openMore(container);
      fireEvent.click(row(container, a));
      expect((props as unknown as Record<string, ReturnType<typeof vi.fn>>)[key]).toHaveBeenCalledTimes(1);
      expect(container.querySelector("[data-kb-sheet]")).toBeNull();
    });
  }

  it("shows the whole title in More and names no keys", () => {
    const { container } = phoneBar({ title: "A title longer than the bar" });
    openMore(container);
    expect(sheet(container).querySelector(".kb-more__heading")!.textContent).toBe("A title longer than the bar");
    const captions = Array.from(sheet(container).querySelectorAll(".kb-more__caption")).map((c) => c.textContent);
    expect(captions.filter((c) => (c ?? "").length < 2)).toEqual([]);
  });

  it("prev/next say what they are and where you are", () => {
    const { container } = phoneBar();
    openMore(container);
    expect(row(container, "next").textContent).toContain("Next in this folder");
    expect(row(container, "prev").textContent).toContain("Previous in this folder");
    expect(row(container, "prev").textContent).toContain("3 of 40");
    expect(row(container, "next").textContent).toContain("3 of 40");
  });

  it("reading row toggles, shows pressed, and an unsuitable page disables it", () => {
    const onToggle = vi.fn();
    const first = phoneBar({ reading: { pressed: true, onToggle } });
    openMore(first.container);
    expect(row(first.container, "reading").getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(row(first.container, "reading"));
    expect(onToggle).toHaveBeenCalledTimes(1);
    first.unmount();

    const second = phoneBar({
      reading: { pressed: false, unsuitable: "This page opts out", onToggle },
    });
    openMore(second.container);
    expect((row(second.container, "reading") as HTMLButtonElement).disabled).toBe(true);
    expect(row(second.container, "reading").textContent).toContain("This page opts out");
  });

  it("add-to-list row raises the list event and closes the sheet", () => {
    const heard = vi.fn();
    window.addEventListener("kb:add-to-list.open", heard);
    const { container } = phoneBar();
    openMore(container);
    fireEvent.click(row(container, "add-to-list"));
    window.removeEventListener("kb:add-to-list.open", heard);
    expect(heard).toHaveBeenCalledTimes(1);
    expect(container.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("share row closes More and opens the share modal (never both)", () => {
    const { container } = phoneBar();
    openMore(container);
    fireEvent.click(row(container, "share"));
    expect(container.querySelector("[data-kb-sheet]")).toBeNull();
    expect(container.querySelector('[data-testid="share-modal"]')).not.toBeNull();
  });

  it("ebook row closes More and opens the ebook dialog", () => {
    const { container, getByTestId } = phoneBar();
    openMore(container);
    fireEvent.click(row(container, "ebook"));
    expect(container.querySelector("[data-kb-sheet]")).toBeNull();
    expect(getByTestId("ebook-modal").textContent).toBe("k f.html");
  });

  it("anchor row toggles", () => {
    const { container } = phoneBar();
    openMore(container);
    expect(row(container, "anchor").textContent).toContain("Anchor");
    fireEvent.click(row(container, "anchor"));
    expect(toggleMock).toHaveBeenCalledWith("k", "a1");
    expect(container.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("copy-link row writes the permalink and shows Copied", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { container } = phoneBar();
    openMore(container);
    fireEvent.click(row(container, "copy-link"));
    await vi.waitFor(() => expect(writeText).toHaveBeenCalledTimes(1));
    expect(String(writeText.mock.calls[0][0])).toContain("f.html");
    await vi.waitFor(() => expect(row(container, "copy-link").textContent).toContain("Copied"));
  });

  it("bare row is a new-tab link with no referrer", () => {
    const { container } = phoneBar();
    openMore(container);
    const a = row(container, "bare");
    expect(a.tagName).toBe("A");
    expect(a.getAttribute("href")).toBe("https://example.test/f.html");
    expect(a.getAttribute("target")).toBe("_blank");
    expect(a.getAttribute("rel")).toContain("noreferrer");
  });

  it("download row triggers the raw download", () => {
    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const { container } = phoneBar();
    openMore(container);
    fireEvent.click(row(container, "download"));
    expect(click).toHaveBeenCalledTimes(1);
    click.mockRestore();
  });

  it("exclude row asks via useConfirm first and only then calls the API", async () => {
    confirmMock.mockResolvedValueOnce(false);
    const { container } = phoneBar();
    openMore(container);
    fireEvent.click(row(container, "exclude"));
    await Promise.resolve();
    expect(confirmMock).toHaveBeenCalledTimes(1);
    expect(excludeMock).not.toHaveBeenCalled();
    confirmMock.mockResolvedValueOnce(true);
    excludeMock.mockResolvedValueOnce(undefined);
    openMore(container);
    fireEvent.click(row(container, "exclude"));
    await vi.waitFor(() => expect(excludeMock).toHaveBeenCalledWith("k", "f.html"));
  });

  it("flow rows: Return to the newest, jump rows address the same display index", () => {
    const { container } = phoneBar();
    openMore(container);
    expect(row(container, "flow-back").textContent).toContain("Return to");
    fireEvent.click(row(container, "flow-back"));
    expect(flow.onBack).toHaveBeenCalledTimes(1);
    openMore(container);
    fireEvent.click(row(container, "flow-jump-1"));
    expect(flow.onJump).toHaveBeenCalledWith(1);
  });

  // POLISH-WEB - the one-time long-press hint reaches the phone bar (it had no caller).
  it("the phone bar's icons raise the one-time hint on the first long press only", () => {
    vi.useFakeTimers();
    try {
      resetLongPressHintForTests();
      hintMock.mockClear();
      const { container } = phoneBar();
      const hold = (el: Element) => {
        const ev = new MouseEvent("pointerdown", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 });
        Object.defineProperty(ev, "pointerType", { value: "touch" });
        act(() => void el.dispatchEvent(ev));
        act(() => void vi.advanceTimersByTime(1000));
        const up = new MouseEvent("pointerup", { bubbles: true, cancelable: true });
        Object.defineProperty(up, "pointerType", { value: "touch" });
        act(() => void el.dispatchEvent(up));
      };
      hold(container.querySelector(".kb-ctxbar__back")!);
      expect(hintMock).toHaveBeenCalledTimes(1);
      hold(container.querySelector('[data-kb-act="fullscreen"]')!);
      expect(hintMock).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });
});
