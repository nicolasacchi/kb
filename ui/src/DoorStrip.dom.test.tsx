// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it } from "vitest";
import { DoorStrip, type DoorItem, type DoorStripProps } from "./DoorStrip";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
});
function mount(node: ReactElement) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(node));
  return host;
}
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const cssPath = (rel: string): string => decodeURIComponent(import.meta.url.replace(/^file:\/\//, "").replace(/[^/]*$/, "")) + rel.slice(2);

const items: DoorItem[] = [
  { id: "library", label: "Library", icon: <i data-ico="" />, href: "/", active: true, attrs: { "data-testid": "door-library" } },
  { id: "terminals", label: "Terminals", icon: <i />, href: "/t", active: false, badge: 3, attrs: { "data-testid": "door-terminals" } },
  { id: "one", label: "Sessions", icon: <i />, href: "/s", active: false, badge: 1 },
  { id: "zero", label: "Notes", icon: <i />, href: "/n", active: false, badge: 0 },
];
const renderLink: DoorStripProps["renderLink"] = (item, node, p) => (
  <a href={item.href} {...p}>
    {node}
  </a>
);

describe("DoorStrip", () => {
  it("renders a nav named Primary by default, one link per item with the door class, title and attrs", () => {
    const el = mount(<DoorStrip items={items} renderLink={renderLink} />);
    const nav = el.querySelector("nav")!;
    expect(nav.getAttribute("aria-label")).toBe("Primary");
    const links = nav.querySelectorAll("a");
    expect(links.length).toBe(4);
    expect(links[0].className).toBe("kb-door is-active");
    expect(links[0].getAttribute("aria-current")).toBe("page");
    expect(links[0].getAttribute("title")).toBe("Library");
    expect(links[0].getAttribute("data-testid")).toBe("door-library");
    expect(links[1].className).toBe("kb-door");
    expect(links[1].hasAttribute("aria-current")).toBe(false);
  });

  it("ariaLabel is overridable", () => {
    expect(mount(<DoorStrip items={items} renderLink={renderLink} ariaLabel="Doors" />).querySelector("nav")!.getAttribute("aria-label")).toBe("Doors");
  });

  it("every label is always in the DOM and the markup never uses display:none", () => {
    const html = renderToString(<DoorStrip items={items} renderLink={renderLink} />);
    for (const i of items) expect(html).toContain(`<span class="kb-door__label">${i.label}</span>`);
    expect(html).not.toContain("display:none");
  });

  it("the badge pill is aria-hidden with its test id and the spoken form is a separate sr span", () => {
    const el = mount(<DoorStrip items={items} renderLink={renderLink} />);
    const pill = el.querySelector('[data-testid="door-badge-terminals"]')!;
    expect(pill.textContent).toBe("3");
    expect(pill.getAttribute("aria-hidden")).toBe("true");
    const links = el.querySelectorAll("a");
    expect(links[1].querySelector(".kb-door__sr")!.textContent).toBe(", 3 need attention");
    expect(links[2].querySelector(".kb-door__sr")!.textContent).toBe(", 1 needs attention");
    expect(links[3].querySelector(".kb-door__badge")).toBeNull();
    expect(links[3].querySelector(".kb-door__sr")).toBeNull();
  });

  it("badgeSr overrides the spoken text", () => {
    const el = mount(<DoorStrip items={items} renderLink={renderLink} badgeSr={(n) => `${n} waiting`} />);
    expect(el.querySelectorAll("a")[1].querySelector(".kb-door__sr")!.textContent).toBe(", 3 waiting");
  });

  it("css: tablet collapse clips the label (never display:none), matching the 861-1200 rule", () => {
    const css = fs.readFileSync(cssPath("./doorstrip.css"), "utf8");
    const m = css.match(/@media \(min-width: 861px\) and \(max-width: 1200px\) \{([\s\S]*)\n\}/)!;
    expect(m).not.toBeNull();
    expect(m[1]).toMatch(/\.kb-door__label\s*\{[^}]*clip-path:\s*inset\(50%\)/);
    expect(css).not.toMatch(/display:\s*none/);
    expect(css).not.toMatch(/font-size:\s*[0-9]/);
  });
});
