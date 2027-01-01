import { describe, expect, it } from "vitest";
import { parse } from "@babel/parser";

// BPH-A1 structural guard (invariant #32): every app-wide region mounted by app.tsx sits in
// its own labeled HostBoundary (or the route ErrorBoundary), so one region throwing cannot
// unmount the React root and blank the page (2026-12-22: NotifyHost, outside any boundary).
// Parses app.tsx rather than rendering it: App needs a router, a query client and a dozen
// lazy routes, and a rendered test would not notice a NEW host added without a boundary.

type Node = { type: string; [k: string]: unknown };

// The web tsconfig carries no Node types, so the source is read the repo's usual way (?raw glob).
const src = Object.values(
  import.meta.glob("./app.tsx", { query: "?raw", import: "default", eager: true }) as Record<string, string>,
)[0];
if (!src) throw new Error("app.tsx not found by the ?raw glob");
const ast = parse(src, { sourceType: "module", plugins: ["typescript", "jsx"] });

function walk(n: unknown, visit: (n: Node) => void): void {
  if (Array.isArray(n)) {
    for (const c of n) walk(c, visit);
  } else if (n && typeof n === "object") {
    const node = n as Node;
    if (typeof node.type === "string") visit(node);
    for (const [k, v] of Object.entries(node)) {
      if (k === "loc" || k === "start" || k === "end" || k === "extra") continue;
      walk(v, visit);
    }
  }
}

function tagName(el: Node): string {
  const open = el.openingElement as Node;
  const name = open.name as Node;
  return name.type === "JSXIdentifier" ? (name.name as string) : "";
}

function attrString(el: Node, attr: string): string | null {
  const open = el.openingElement as { attributes: Node[] };
  for (const a of open.attributes) {
    if (a.type === "JSXAttribute" && (a.name as Node).name === attr) {
      const v = a.value as Node | null;
      if (v && v.type === "StringLiteral") return v.value as string;
    }
  }
  return null;
}

/// The `<div className="app">` shell element.
function appShell(): Node {
  const found: Node[] = [];
  walk(ast.program, (n) => {
    if (n.type === "JSXElement" && tagName(n) === "div" && attrString(n, "className") === "app") found.push(n);
  });
  if (found.length !== 1) throw new Error('app.tsx must have exactly one <div className="app">');
  return found[0];
}

interface Host {
  tag: string;
  label: string | null;
  /// Under a `!safe &&` guard (skipped in safe mode).
  skippedInSafe: boolean;
  /// Under a `safe &&` guard (safe mode only).
  safeOnly: boolean;
}

/// Every JSX element reachable as a direct child of the shell, through `cond && <X/>` and
/// `cond ? <X/> : <Y/>` expression containers.
function shellChildren(): Host[] {
  const out: Host[] = [];
  const consider = (n: unknown, skippedInSafe: boolean, safeOnly: boolean) => {
    const node = n as Node | null;
    if (!node) return;
    if (node.type === "JSXElement") {
      out.push({ tag: tagName(node), label: attrString(node, "label"), skippedInSafe, safeOnly });
    } else if (node.type === "LogicalExpression") {
      const left = node.left as Node;
      const notSafe = left.type === "UnaryExpression" && left.operator === "!" && (left.argument as Node).name === "safe";
      const isSafe = left.type === "Identifier" && left.name === "safe";
      consider(node.right, skippedInSafe || notSafe, safeOnly || isSafe);
    } else if (node.type === "ConditionalExpression") {
      consider(node.consequent, skippedInSafe, safeOnly);
      consider(node.alternate, skippedInSafe, safeOnly);
    } else if (node.type === "ParenthesizedExpression") {
      consider(node.expression, skippedInSafe, safeOnly);
    }
  };
  for (const c of appShell().children as Node[]) {
    if (c.type === "JSXElement") consider(c, false, false);
    else if (c.type === "JSXExpressionContainer" && (c.expression as Node).type !== "JSXEmptyExpression") {
      consider(c.expression, false, false);
    }
  }
  return out;
}

const REQUIRED = [
  "safe-mode-strip",
  "header",
  "daemon-banner",
  "new-build-notice",
  "tab-bar",
  "hotkeys",
  "cmdk",
  "capture",
  "nav-sheet",
  "nav-panel",
  "toasts",
  "notify",
  "pulse",
  "peek",
  "page-count",
  "project-here",
  "scope-title",
];

describe("app.tsx boundaries (BPH-A1, invariant #32)", () => {
  const hosts = shellChildren();

  it("every child of the shell is a boundary or the static skip link", () => {
    const bare = hosts.filter((h) => h.tag !== "HostBoundary" && h.tag !== "ErrorBoundary" && h.tag !== "a");
    expect(bare.map((h) => h.tag)).toEqual([]);
  });

  it("every HostBoundary has a unique string label", () => {
    const labels = hosts.filter((h) => h.tag === "HostBoundary").map((h) => h.label);
    expect(labels.every((l) => typeof l === "string" && l !== "")).toBe(true);
    expect(new Set(labels).size).toBe(labels.length);
  });

  it("every known app-wide host is covered", () => {
    const labels = hosts.filter((h) => h.tag === "HostBoundary").map((h) => h.label);
    for (const r of REQUIRED) expect(labels).toContain(r);
  });

  it("safe mode skips the optional hosts and shows the strip only in safe mode", () => {
    const by = (l: string) => hosts.find((h) => h.label === l)!;
    expect(by("notify").skippedInSafe).toBe(true);
    expect(by("page-count").skippedInSafe).toBe(true);
    expect(by("project-here").skippedInSafe).toBe(true);
    expect(by("scope-title").skippedInSafe).toBe(true);
    expect(by("pulse").skippedInSafe).toBe(true);
    expect(by("peek").skippedInSafe).toBe(true);
    expect(by("new-build-notice").skippedInSafe).toBe(true);
    expect(by("safe-mode-strip").safeOnly).toBe(true);
    expect(by("header").skippedInSafe).toBe(false);
  });

  it("the chrome regions that are visible get a visible fallback, not null", () => {
    for (const label of ["header", "tab-bar", "nav-sheet"]) {
      let seen = false;
      walk(appShell(), (n) => {
        if (n.type === "JSXElement" && tagName(n) === "HostBoundary" && attrString(n, "label") === label) {
          const open = n.openingElement as { attributes: Node[] };
          seen = open.attributes.some((a) => a.type === "JSXAttribute" && (a.name as Node).name === "fallback");
        }
      });
      expect(seen, `${label} has a fallback`).toBe(true);
    }
  });

  it("the route boundary still resets on navigation", () => {
    expect(src).toMatch(/<ErrorBoundary resetKey=\{loc\.pathname\}>/);
  });
});
