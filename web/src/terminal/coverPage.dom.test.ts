// @vitest-environment jsdom
import { act, createElement, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ConfirmProvider, { useConfirm } from "../components/ConfirmProvider";
import Toasts from "../components/Toasts";
import { __resetToasts, toast } from "../lib/toast";
import { coverPage } from "./coverPage";
import { createFullscreen, type FsDoc, type FsNav, type FsPanel } from "./fullscreen";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The app's shape: the panel deep in the page, the app-wide hosts beside the page, portals beside the root. */
const PAGE = `
  <script id="script"></script>
  <div id="root">
    <div id="app">
      <a id="skip" href="#main">Skip</a>
      <header id="bar"><button>Menu</button><div role="menu"></div></header>
      <div id="notice" role="alert"></div>
      <main id="main">
        <aside id="side"><a href="#other">Other</a></aside>
        <section id="view"><p id="note"></p><div id="panel"><button id="inside">Fit</button></div><div id="rail"></div></section>
      </main>
      <div id="tabs" inert></div>
      <div id="toasts" role="status" aria-live="polite"></div>
      <div id="palette" role="presentation"><div role="dialog" aria-modal="true"></div></div>
    </div>
    <dialog id="confirm"></dialog>
  </div>
  <div id="card" role="tooltip"></div>
  <div id="scrim" data-kb-scrim></div>
  <div id="sheet" role="dialog" aria-modal="true"></div>
  <div id="menu" role="menu"></div>
  <div id="probe"></div>`;

const $ = (id: string): HTMLElement => document.getElementById(id)!;
const inert = (): string[] => Array.from(document.querySelectorAll("[inert]"), (e) => e.id);
const UNCOVERED = ["tabs"];
const COVERED = ["skip", "bar", "side", "note", "rail", "tabs", "probe"];

beforeEach(() => {
  document.body.innerHTML = PAGE;
});
afterEach(() => {
  document.body.replaceChildren();
});

function add(parent: Element, id: string, attrs: Record<string, string> = {}): HTMLElement {
  const el = document.createElement("div");
  el.id = id;
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v);
  parent.append(el);
  return el;
}

describe("coverPage", () => {
  it("makes the page beside the panel inert at every level, and leaves what shows above it or speaks", () => {
    coverPage($("panel"));
    expect(inert()).toEqual(COVERED);
    expect($("inside").closest("[inert]")).toBeNull();
  });

  it("gives back exactly what it took: a node that was inert before stays inert", () => {
    const end = coverPage($("panel"));
    end();
    expect(inert()).toEqual(UNCOVERED);
  });

  it.each(["first", "second"] as const)("two covers: the page stays covered until both ended, the %s one first", (which) => {
    const first = coverPage($("panel"));
    const second = coverPage($("panel"));
    const [a, b] = which === "first" ? [first, second] : [second, first];
    a();
    // Ended twice, it must not take the other one's hold.
    a();
    expect(inert()).toEqual(COVERED);
    b();
    expect(inert()).toEqual(UNCOVERED);
  });

  it("gives the page back after the panel left the document, and never touches the page that comes next", async () => {
    const end = coverPage($("panel"));
    const view = $("view");
    $("panel").remove();
    const next = add(view, "next");
    await Promise.resolve();
    expect(next.hasAttribute("inert")).toBe(false);
    end();
    expect(inert()).toEqual(UNCOVERED);
  });

  it("while covered: a portal added to body and a toast are live, a page part that appears beside the panel is not", async () => {
    const end = coverPage($("panel"));
    add(document.body, "portal");
    add($("app"), "late-toasts", { role: "status" });
    add($("view"), "late-rail");
    await Promise.resolve();
    expect($("portal").hasAttribute("inert")).toBe(false);
    expect($("late-toasts").hasAttribute("inert")).toBe(false);
    expect($("late-rail").hasAttribute("inert")).toBe(true);
    end();
    expect(inert()).toEqual(UNCOVERED);
  });
});

describe("the maximised overlay", () => {
  const overlay = (nav: FsNav = {}, doc: object = document) =>
    createFullscreen({ panel: $("panel") as unknown as FsPanel, doc: doc as FsDoc, nav, onChange: () => {} });

  it("covers the page while it is on; leaving it and closing the panel under it both give the page back", async () => {
    const ctl = overlay();
    await ctl.enter();
    expect(inert()).toEqual(COVERED);
    await ctl.exit();
    expect(inert()).toEqual(UNCOVERED);
    await ctl.enter();
    expect(inert()).toEqual(COVERED);
    $("panel").remove();
    ctl.dispose();
    expect(inert()).toEqual(UNCOVERED);
  });

  it("the browser's own full screen leaves the page alone", async () => {
    const doc = {
      fullscreenElement: null as unknown,
      addEventListener: () => {},
      removeEventListener: () => {},
    };
    Object.assign($("panel"), { requestFullscreen: async () => void (doc.fullscreenElement = $("panel")) });
    const ctl = overlay({ keyboard: { lock: async () => {} } }, doc);
    await ctl.enter();
    expect(ctl.active()).toBe(true);
    expect(inert()).toEqual(UNCOVERED);
  });
});

describe("with the app's own hosts", () => {
  it("a confirm and a toast asked for from the covered panel can be used", async () => {
    const proto = HTMLDialogElement.prototype;
    const had = Object.getOwnPropertyDescriptor(proto, "showModal");
    proto.showModal = function (this: HTMLDialogElement) {
      this.setAttribute("open", "");
    };
    const answered = vi.fn();
    const undo = vi.fn();
    function Panel(): ReactElement {
      const confirm = useConfirm();
      return createElement("div", { id: "live-panel" }, createElement("button", { id: "ask", onClick: () => void confirm({ title: "End it?", body: "" }).then(answered) }));
    }
    const root = createRoot($("root"));
    let end = (): void => {};
    try {
      act(() =>
        root.render(
          createElement(
            ConfirmProvider,
            null,
            createElement("div", { className: "app" }, createElement("header", { id: "top" }), createElement("main", null, createElement(Panel)), createElement(Toasts)),
          ),
        ),
      );
      end = coverPage($("live-panel"));
      await act(async () => $("ask").click());
      await act(async () => void toast.info("Sent", { label: "Undo", onClick: undo }));
      expect($("top").hasAttribute("inert")).toBe(true);
      const go = document.querySelector<HTMLElement>(".confirm__go")!;
      const action = document.querySelector<HTMLElement>(".kb-toast__action")!;
      expect(go.closest("[inert]")).toBeNull();
      expect(action.closest("[inert]")).toBeNull();
      await act(async () => action.click());
      expect(undo).toHaveBeenCalledTimes(1);
      await act(async () => go.click());
      expect(answered).toHaveBeenCalledWith(true);
    } finally {
      end();
      act(() => root.unmount());
      act(() => __resetToasts());
      if (had) Object.defineProperty(proto, "showModal", had);
      else delete (proto as unknown as Record<string, unknown>).showModal;
    }
  });
});
