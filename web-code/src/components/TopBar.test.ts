// @vitest-environment jsdom
// OL-SIBL1 - the TopBar's Spine `crossing` slot: the Cited-by chip appears on
// a reader file route with claims, is absent elsewhere and with zero claims,
// and its open-strip mode expands CitedBy.
import { afterEach, describe, expect, it, vi } from "vitest";
import { createElement, Fragment } from "react";
import { createRoot, type Root } from "react-dom/client";
import { act } from "react-dom/test-utils";
import { MemoryRouter } from "react-router";
import type { DocRefClaim, DocRefsOut } from "../api/types";

type LiveLookup = DocRefsOut["live_lookup"];

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const h = vi.hoisted(() => ({
  refs: null as null | { data: unknown },
  mobile: false,
  attention: null as number | null,
}));

vi.mock("./RepoPill", () => ({ default: () => null }));
vi.mock("./RefChip", () => ({ default: () => null }));
vi.mock("./CurrentReviewChip", () => ({ default: () => null }));
vi.mock("./PresencePulse", () => ({ PresenceChip: () => null }));
vi.mock("./NavSheet", () => ({ default: () => null }));
vi.mock("./trail/TrailIndicator", () => ({ default: () => null }));
vi.mock("../commands/learn", () => ({ SpaceHint: () => null }));
vi.mock("../hooks/useActiveRepo", () => ({ useExplicitRepo: () => "x" }));
vi.mock("../hooks/useRepos", () => ({ useRepos: () => ({ data: { repos: [{ name: "x" }] } }) }));
vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => h.mobile }));
// PH2-CSHELL - the menu mark reads the inbox CACHE; no QueryClient is mounted here.
vi.mock("../hooks/useInboxAttention", () => ({ useInboxAttention: () => h.attention }));
vi.mock("../hooks/useDocRefs", () => ({ useDocRefs: (repo?: string, path?: string) =>
    repo && path ? (h.refs ?? { data: undefined }) : { data: undefined } }));

import TopBar from "./TopBar";
import CitedBy from "./lens/CitedBy";

function claim(o: Partial<DocRefClaim>): DocRefClaim {
  return {
    kb: "platform",
    doc_id: "doc1",
    doc_title: "Fixture Doc",
    doc_path: "docs/fixture-doc.html",
    doc_public_href: "https://kb.example/a/platform/docs/fixture-doc.html",
    group_anchor: "kb-h-a",
    doc_section_href: "https://kb.example/a/platform/docs/fixture-doc.html?sec=kb-h-a",
    group_label: "A",
    raw_hint: "y.rs:2",
    line_start: 2,
    line_end: 2,
    line_state: "confirmed",
    seen_at: 1,
    source: "pinned",
    ...o,
  };
}

const OK_LOOKUP: LiveLookup = { state: "ok", kbs: ["platform"], failed: [] };

function refs(claims: DocRefClaim[], live_lookup: LiveLookup = OK_LOOKUP): { data: DocRefsOut } {
  return { data: { schema: "doc-refs/1", repo: "x", path: "y.rs", live: true, claims, live_lookup } };
}

let root: Root | null = null;
let host: HTMLElement | null = null;

function mount(url: string) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => {
    root!.render(
      createElement(
        MemoryRouter,
        { initialEntries: [url] },
        createElement(Fragment, null, createElement(TopBar), createElement(CitedBy, { repo: "x", path: "y.rs" })),
      ),
    );
  });
  return host;
}

afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
  h.refs = null;
  h.mobile = false;
  h.attention = null;
});

describe("TopBar crossing chip", () => {
  it("renders on a reader file route as a link to the section href", () => {
    h.refs = refs([claim({})]);
    const el = mount("/r/x/y.rs");
    const slot = el.querySelector("[data-kb-spine-slot=crossing]");
    expect(slot).not.toBeNull();
    const chip = slot!.querySelector<HTMLAnchorElement>("[data-testid=sibling-doc-chip]");
    expect(chip?.tagName).toBe("A");
    expect(chip?.getAttribute("href")).toBe(
      "https://kb.example/a/platform/docs/fixture-doc.html?sec=kb-h-a",
    );
  });

  it("is absent on /search even when claims exist", () => {
    h.refs = refs([claim({})]);
    const el = mount("/search");
    expect(el.querySelector("[data-testid=sibling-doc-chip]")).toBeNull();
    expect(el.querySelector("[data-kb-spine-slot=crossing]")).toBeNull();
  });

  it("is absent on a reader tool route (a ~segment is not a file)", () => {
    h.refs = refs([claim({})]);
    const el = mount("/r/x/~prs");
    expect(el.querySelector("[data-testid=sibling-doc-chip]")).toBeNull();
  });

  it("is absent with zero claims, and leaves no empty slot", () => {
    h.refs = refs([]);
    const el = mount("/r/x/y.rs");
    expect(el.querySelector("[data-testid=sibling-doc-chip]")).toBeNull();
    expect(el.querySelector("[data-kb-spine-slot=crossing]")).toBeNull();
  });

  it("open-strip (two docs) is a button that expands the Cited-by strip", () => {
    h.refs = refs([claim({}), claim({ doc_id: "doc4", doc_title: "Other" })]);
    const el = mount("/r/x/y.rs");
    const chip = el.querySelector<HTMLButtonElement>("[data-testid=sibling-doc-chip]");
    expect(chip?.tagName).toBe("BUTTON");
    expect(el.querySelector("[data-kbc-citedby-list]")).toBeNull();
    act(() => chip!.click());
    expect(el.querySelector("[data-kbc-citedby-list]")).not.toBeNull();
  });

  it("CitedBy rows link to the section href when the claim has one", () => {
    h.refs = refs([claim({})]);
    const el = mount("/r/x/y.rs");
    act(() => el.querySelector<HTMLButtonElement>("[data-kbc-citedby-toggle]")!.click());
    expect(el.querySelector("[data-kbc-citedby-link]")?.getAttribute("href")).toBe(
      "https://kb.example/a/platform/docs/fixture-doc.html?sec=kb-h-a",
    );
  });

  // OL-SIBL3 - three distinct absences, each its own muted line.
  it("zero claims after kb answered says no document cites the file", () => {
    h.refs = refs([]);
    const el = mount("/r/x/y.rs");
    const note = el.querySelector("[data-kbc-citedby-absence]");
    expect(note?.getAttribute("data-kbc-citedby-absence")).toBe("none");
    expect(note?.textContent).toBe("No document cites this file");
    expect(el.querySelector("[data-kbc-citedby]")).toBeNull();
  });

  it("zero claims with kb unreachable is not the same sentence", () => {
    h.refs = refs([], { state: "failed", kbs: ["platform"], failed: [{ kb: "platform", reason: "unreachable" }] });
    const el = mount("/r/x/y.rs");
    const note = el.querySelector("[data-kbc-citedby-absence]");
    expect(note?.getAttribute("data-kbc-citedby-absence")).toBe("unreachable");
    expect(note?.textContent).toContain("did not answer");
  });

  it("a sibling mismatch is named as such", () => {
    h.refs = refs([], { state: "failed", kbs: ["platform"], failed: [{ kb: "platform", reason: "sibling_mismatch" }] });
    const el = mount("/r/x/y.rs");
    expect(el.querySelector("[data-kbc-citedby-absence]")?.getAttribute("data-kbc-citedby-absence")).toBe("mismatch");
  });

  it("with the live lookup off the line says only pinned documents were checked", () => {
    h.refs = refs([], { state: "off", kbs: [], failed: [] });
    const el = mount("/r/x/y.rs");
    const note = el.querySelector("[data-kbc-citedby-absence]");
    expect(note?.getAttribute("data-kbc-citedby-absence")).toBe("no-pinned");
    expect(note?.textContent).toBe("No pinned document cites this file");
  });

  it("claims plus a failed kb keep the strip and add an incomplete-list note", () => {
    h.refs = refs([claim({})], { state: "partial", kbs: ["platform", "b"], failed: [{ kb: "b", reason: "timeout" }] });
    const el = mount("/r/x/y.rs");
    expect(el.querySelector("[data-kbc-citedby]")).not.toBeNull();
    expect(el.querySelector("[data-kbc-citedby-note]")?.textContent).toContain("may be incomplete");
  });

  it("a kb-live row is labelled unpinned; a pinned row is not", () => {
    h.refs = refs([claim({ source: "kb-live", line_state: null }), claim({ doc_id: "doc2", source: "pinned" })]);
    const el = mount("/r/x/y.rs");
    act(() => el.querySelector<HTMLButtonElement>("[data-kbc-citedby-toggle]")!.click());
    expect(el.querySelectorAll("[data-kbc-citedby-source=kb-live]").length).toBe(1);
  });
});

// PH2-CSHELL - the phone menu button carries an attention mark when the inbox
// cache has items; nothing when it is empty or not loaded, and no menu at all
// on desktop (so the desktop DOM is unchanged).
describe("TopBar menu attention mark", () => {
  it("draws the mark on the phone menu when the inbox has items", () => {
    h.mobile = true;
    h.attention = 3;
    const el = mount("/r/x");
    expect(el.querySelector("[data-kb-spine-menu] [data-kbc-menu-attention]")).not.toBeNull();
    expect(el.querySelector("[data-kb-spine-menu] [role=img]")?.getAttribute("aria-label")).toBe("needs you");
  });

  it("draws nothing when the inbox is empty or not loaded", () => {
    h.mobile = true;
    h.attention = 0;
    expect(mount("/r/x").querySelector("[data-kbc-menu-attention]")).toBeNull();
    act(() => root?.unmount());
    host?.remove();
    h.attention = null;
    expect(mount("/r/x").querySelector("[data-kbc-menu-attention]")).toBeNull();
  });

  it("desktop has no menu button, hence no mark", () => {
    h.mobile = false;
    h.attention = 5;
    const el = mount("/r/x");
    expect(el.querySelector("[data-kb-spine-menu]")).toBeNull();
    expect(el.querySelector("[data-kbc-menu-attention]")).toBeNull();
  });
});

// DK-CODE-A - the desktop right cluster and doors ride the shared primitives
// while every name, attribute and hook the e2e suite selects on is kept; the
// phone branch is untouched.
describe("TopBar desktop right cluster and doors (DK-CODE-A)", () => {
  it("Inbox keeps aria-label=Inbox; the cached count is a badge described by a hidden element", () => {
    h.attention = 3;
    const el = mount("/r/x/y.rs");
    const inbox = el.querySelector<HTMLAnchorElement>("[data-kbc-topbar-inbox]");
    expect(inbox?.getAttribute("aria-label")).toBe("Inbox");
    expect(inbox?.className).toContain("kb-ibtn");
    const descId = inbox?.getAttribute("aria-describedby");
    expect(descId).toBeTruthy();
    expect(el.querySelector(`#${descId}`)?.textContent).toBe("3 need attention");
    expect(inbox?.querySelector(".kb-ibtn__badge")?.textContent).toBe("3");
  });

  it("an unknown or empty count draws no badge and no description", () => {
    h.attention = null;
    const el = mount("/r/x/y.rs");
    const inbox = el.querySelector<HTMLAnchorElement>("[data-kbc-topbar-inbox]");
    expect(inbox?.getAttribute("aria-label")).toBe("Inbox");
    expect(inbox?.hasAttribute("aria-describedby")).toBe(false);
    expect(inbox?.querySelector(".kb-ibtn__badge")).toBeNull();
  });

  it("Settings is an icon-button link with its hook and an active mark on its page", () => {
    const el = mount("/~settings");
    const settings = el.querySelector<HTMLAnchorElement>("[data-kbc-topbar-settings]");
    expect(settings?.className).toContain("kb-ibtn");
    expect(settings?.getAttribute("aria-label")).toBe("Settings");
    expect(settings?.getAttribute("aria-current")).toBe("page");
  });

  it("Theme is an IconBtn that keeps its toggle attribute, name and popup state", () => {
    const el = mount("/r/x/y.rs");
    const theme = el.querySelector<HTMLButtonElement>("[data-kbc-theme-toggle]");
    expect(theme?.tagName).toBe("BUTTON");
    expect(theme?.getAttribute("aria-label")).toBe("choose theme");
    expect(theme?.getAttribute("aria-haspopup")).toBe("dialog");
    expect(theme?.getAttribute("aria-pressed")).toBe("false");
    expect(theme?.className).toContain("kb-ibtn");
  });

  it("four labelled doors through DoorStrip, each with its data hook", () => {
    const el = mount("/r/x/y.rs");
    const nav = el.querySelector("nav.kb-doors");
    expect(nav?.getAttribute("aria-label")).toBe("Sections");
    const doors = nav!.querySelectorAll("a.kb-door");
    expect(doors.length).toBe(4);
    for (const d of Array.from(doors)) {
      expect(d.textContent?.trim().length).toBeGreaterThan(0);
      expect(Array.from(d.attributes).some((a) => a.name.startsWith("data-kbc-topbar-"))).toBe(true);
    }
    expect(el.querySelector(".kbc-topbar__door")).toBeNull();
    // the door's own hook class survives beside kb-door (probes select `.kbc-topbar__search`)
    expect(el.querySelector("nav.kb-doors a.kbc-topbar__search")).not.toBeNull();
  });

  it("search is the shared launcher on desktop and keeps its name", () => {
    const el = mount("/r/x/y.rs");
    const search = el.querySelector<HTMLButtonElement>(".kbc-topbar__launcher");
    expect(search?.className).toContain("kb-searchlauncher");
    expect(search?.getAttribute("aria-label")).toBe("open search (cmd-k)");
  });

  it("the phone keeps its own search button, has no doors strip and no right cluster", () => {
    h.mobile = true;
    const el = mount("/r/x/y.rs");
    expect(el.querySelector(".kbc-topbar__search")?.className).toContain("kbc-search-mini");
    expect(el.querySelector(".kb-searchlauncher")).toBeNull();
    expect(el.querySelector("nav.kb-doors")).toBeNull();
    expect(el.querySelector("[data-kbc-topbar-inbox]")).toBeNull();
  });
});
