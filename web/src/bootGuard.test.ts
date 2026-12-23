// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installMemStorage } from "./lib/memStorage.testutil";

// BPH-A1 layer (a): the classic boot guard inline in index.html. The test loads the real
// file, rebuilds the #root + #kb-crash markup and evaluates the real script, so the
// shipped text is what is tested.

// The web tsconfig carries no Node types, so the file is read the repo's usual way (?raw glob).
const html = Object.values(
  import.meta.glob("../index.html", { query: "?raw", import: "default", eager: true }) as Record<string, string>,
)[0];
if (!html) throw new Error("index.html not found by the ?raw glob");

function guardScript(): string {
  const m = /<script>([\s\S]*?)<\/script>/.exec(html);
  if (!m) throw new Error("boot guard script missing from index.html");
  return m[1];
}
function cardMarkup(): string {
  const m = /<div id="kb-crash"[\s\S]*?<\/textarea>\s*<\/div>\s*<\/div>/.exec(html);
  if (!m) throw new Error("#kb-crash card missing from index.html");
  return m[0];
}

const card = () => document.getElementById("kb-crash") as HTMLElement;
const text = (id: string) => document.getElementById(id)?.textContent ?? "";

function load() {
  document.body.innerHTML = `<div id="root"></div>${cardMarkup()}`;
  document.documentElement.removeAttribute("data-kb-booted");
  new Function(guardScript())();
}

describe("boot guard (index.html)", () => {
  // jsdom reports location.reload() as "not implemented"; not a failure here.
  vi.spyOn(console, "error").mockImplementation(() => {});
  beforeEach(() => {
    vi.useFakeTimers();
    installMemStorage();
  });
  afterEach(() => {
    window.__kbBooted?.();
    delete window.__kbShowCrash;
    delete window.__kbBooted;
    vi.useRealTimers();
    vi.unstubAllGlobals();
    document.body.innerHTML = "";
  });

  it("the static card is hidden by default and the guard is a classic script", () => {
    expect(guardScript()).not.toMatch(/\bimport\b|\bexport\b/);
    expect(html).not.toMatch(/<script[^>]*type="module"[^>]*>\s*[^<\s]/);
    load();
    expect(card().hidden).toBe(true);
  });

  it("a window error before mount shows the card with the message as text", () => {
    load();
    window.dispatchEvent(new ErrorEvent("error", { message: "<img src=x onerror=alert(1)>", error: new Error("<b>boom</b>") }));
    expect(card().hidden).toBe(false);
    expect(text("kb-crash-msg")).toBe("<b>boom</b>");
    expect(card().querySelector("img")).toBeNull();
    expect(card().querySelector("b")).toBeNull();
  });

  it("an unhandled rejection before mount shows the card", () => {
    load();
    window.dispatchEvent(Object.assign(new Event("unhandledrejection"), { reason: new Error("nope") }));
    expect(card().hidden).toBe(false);
    expect(text("kb-crash-msg")).toBe("nope");
  });

  it("a failed script load (capture phase) names the script", () => {
    load();
    const s = document.createElement("script");
    s.src = "/assets/index-abc.js";
    document.body.appendChild(s);
    s.dispatchEvent(new Event("error"));
    expect(card().hidden).toBe(false);
    expect(text("kb-crash-msg")).toContain("/assets/index-abc.js");
  });

  it("errors after the app booted are left to the app", () => {
    load();
    window.__kbBooted?.("abc");
    // The guard has detached, so vitest's jsdom env would report this as unhandled; a bystander
    // listener (standing in for the app's own reporter) cancels it.
    const bystander = (e: Event) => e.preventDefault();
    window.addEventListener("error", bystander);
    window.dispatchEvent(new ErrorEvent("error", { message: "late", error: new Error("late"), cancelable: true }));
    window.removeEventListener("error", bystander);
    expect(card().hidden).toBe(true);
  });

  it("the watchdog shows a 'still loading' card after 10 s with an empty root, and booting hides it", () => {
    load();
    vi.advanceTimersByTime(9_999);
    expect(card().hidden).toBe(true);
    vi.advanceTimersByTime(2);
    expect(card().hidden).toBe(false);
    expect(text("kb-crash-lead")).toContain("taking a long time");
    window.__kbBooted?.("abc");
    expect(card().hidden).toBe(true);
  });

  it("the watchdog stays quiet when something rendered into #root", () => {
    load();
    document.getElementById("root")!.appendChild(document.createElement("div"));
    vi.advanceTimersByTime(20_000);
    expect(card().hidden).toBe(true);
  });

  it("__kbShowCrash fills the card for a post-boot root failure", () => {
    load();
    window.__kbBooted?.("abc");
    window.__kbShowCrash?.({ kind: "root", label: "uncaught", message: "cwd.split", build: "abc1234" });
    expect(card().hidden).toBe(false);
    expect(text("kb-crash-msg")).toBe("cwd.split");
    expect(text("kb-crash-build")).toBe("Build abc1234");
  });

  it("two boot failures in a minute turn safe mode on and say so", () => {
    load();
    window.dispatchEvent(new ErrorEvent("error", { message: "a", error: new Error("a") }));
    expect(localStorage.getItem("kb:safe")).toBeNull();
    window.dispatchEvent(new ErrorEvent("error", { message: "b", error: new Error("b") }));
    expect(localStorage.getItem("kb:safe")).toBe("auto");
    expect(document.getElementById("kb-crash-note")?.hidden).toBe(false);
    expect(text("kb-crash-note")).toContain("automatically");
  });

  it("Reload in safe mode sets the flag; Reset needs a second tap and keeps cursors", () => {
    load();
    window.__kbShowCrash?.({ message: "x" });
    localStorage.setItem("kb:prefs", "{}");
    localStorage.setItem("kb:lid:d", "9");
    const click = (act: string) =>
      (card().querySelector(`[data-kb-crash="${act}"]`) as HTMLElement).dispatchEvent(new MouseEvent("click", { bubbles: true }));
    click("safe");
    expect(localStorage.getItem("kb:safe")).toBe("1");
    click("reset");
    expect(localStorage.getItem("kb:prefs")).toBe("{}");
    click("reset");
    expect(localStorage.getItem("kb:prefs")).toBeNull();
    expect(localStorage.getItem("kb:lid:d")).toBe("9");
  });
});
