// @vitest-environment jsdom
//
// DKSHELLA - the PHONE Spine is frozen while the desktop Spine is rebuilt. This test renders `Header` with
// `useIsMobile` true and pins the phone-branch DOM (the closed workspace pill, the search icon button and
// the crossing slot carrying Capture) as a string, taken on the base commit before any desktop change. The
// desktop-only right cluster and the door strip are CSS-hidden at <=860px and are not part of this string.
// Svg bodies are collapsed to `<svg/>`: the icon set is not what this test guards.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import Header from "./Header";

vi.mock("../../hooks/useIsMobile", () => ({ useIsMobile: () => true }));
vi.mock("../../hooks/useKbs", () => ({
  useKbs: () => ({
    data: [
      { name: "canon", doc_count: 3 },
      { name: "notes", doc_count: 2 },
      { name: "sessions", kind: "sessions", doc_count: 9 },
    ],
  }),
}));
vi.mock("../../hooks/useActiveKb", () => ({ useActiveKb: () => "canon", useExplicitKb: () => "canon" }));
vi.mock("../../hooks/useAnchors", () => ({ useAnchors: () => ({ count: 0 }) }));
vi.mock("../../hooks/useInbox", () => ({ useInbox: () => ({ totalOpen: 0 }) }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => null }));
vi.mock("../../hooks/useNavState", () => ({ useNavItems: () => [] }));
vi.mock("../../hooks/useSiblingChip", () => ({ useSiblingChip: () => null }));
vi.mock("../../hooks/useSavedQueries", () => ({
  useSavedQueries: () => ({ queries: [], save: () => true, remove: () => {}, matchesCurrent: () => undefined }),
}));
vi.mock("./WaitingChip", () => ({ default: () => null }));
vi.mock("./DeskPill", () => ({ default: () => null }));
vi.mock("./DaemonStatus", () => ({ default: () => null }));

afterEach(cleanup);

const flat = (el: Element | null) => (el?.outerHTML ?? "").replace(/<svg[\s\S]*?<\/svg>/g, "<svg/>");

describe("Header phone branch (frozen)", () => {
  it("renders the phone Spine slots exactly as before the desktop rebuild", () => {
    const { container } = render(
      <MemoryRouter initialEntries={["/notes?kb=canon"]}>
        <Header onOpenCmdk={() => {}} onToggleDrawer={() => {}} />
      </MemoryRouter>,
    );
    expect(flat(container.querySelector(".kb-selector-wrap"))).toBe(
      '<div class="kb-selector-wrap"><button class="kb-ws" data-scope="one" aria-haspopup="listbox" aria-expanded="false"><span class="kb-ws-k" aria-hidden="true">K</span><span class="kb-ws-name">canon</span><svg/></button></div>',
    );
    expect(flat(container.querySelector('[data-kb-spine-slot="search"]'))).toBe(
      '<div data-kb-spine-slot="search" class="kb-spine__slot kb-spine__search"><button type="button" aria-label="open search (cmd-k)" title="search" data-testid="spine-search" class="kb-iconbtn kb-spine-iconbtn"><svg/></button></div>',
    );
    expect(flat(container.querySelector('[data-kb-spine-slot="crossing"]'))).toBe(
      '<div data-kb-spine-slot="crossing" class="kb-spine__slot kb-spine__crossing"><button type="button" class="kb-iconbtn" data-kb-act="capture" title="Capture files or text" aria-label="capture"><svg/></button></div>',
    );
    expect(container.querySelector('[data-kb-act="keyhelp"]')).toBeNull();
    expect(container.querySelector(".kb-search-mini")).toBeNull();
  });

  it("leaves Add to the Library, which has its own, and keeps the search icon there", () => {
    const { container } = render(
      <MemoryRouter initialEntries={["/?kb=canon"]}>
        <Header onOpenCmdk={() => {}} onToggleDrawer={() => {}} />
      </MemoryRouter>,
    );
    expect(container.querySelector('[data-kb-act="capture"]')).toBeNull();
    expect(container.querySelector('[data-testid="spine-search"]')).not.toBeNull();
  });

  it("the phone selector is a slim sheet, never the anchored popover", () => {
    const { container } = render(
      <MemoryRouter initialEntries={["/?kb=canon"]}>
        <Header onOpenCmdk={() => {}} onToggleDrawer={() => {}} />
      </MemoryRouter>,
    );
    fireEvent.click(container.querySelector(".kb-selector-wrap .kb-ws")!);
    expect(document.querySelector("#kb-picker")).not.toBeNull();
    expect(document.querySelector('[role="listbox"][aria-label="corpora"]')).not.toBeNull();
    expect(document.querySelector(".kb-popover")).toBeNull();
    expect(document.querySelectorAll('[role="option"]').length).toBe(2);
    // The search field is there, but the on-screen keyboard stays down.
    const field = document.querySelector('[role="combobox"]');
    expect(field).not.toBeNull();
    expect(document.activeElement).not.toBe(field);
    expect(document.querySelector('[data-testid="kb-picker-caption"]')).toBeNull();
  });

  it("on Memory the pill says Corpora and the sheet says what a pick does", () => {
    const { container } = render(
      <MemoryRouter initialEntries={["/memory"]}>
        <Header onOpenCmdk={() => {}} onToggleDrawer={() => {}} />
      </MemoryRouter>,
    );
    const pill = container.querySelector(".kb-selector-wrap .kb-ws")!;
    expect(pill.querySelector(".kb-ws-name")!.textContent).toBe("Corpora");
    expect(pill.classList.contains("kb-ws--unscoped")).toBe(true);
    fireEvent.click(pill);
    expect(document.querySelector('[data-testid="kb-picker-caption"]')!.textContent).toBe(
      "Pick a corpus to open its documents.",
    );
  });
});
