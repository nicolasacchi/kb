// @vitest-environment jsdom
import { flushSync } from "react-dom";
import { renderToString } from "react-dom/server";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { Spine } from "./Spine";

describe("Spine menu button (jsdom)", () => {
  it("calls onMenu exactly once per click", () => {
    const onMenu = vi.fn();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    flushSync(() => root.render(<Spine onMenu={onMenu} menuOpen={false} />));
    const btn = host.querySelector<HTMLButtonElement>("[data-kb-spine-menu]");
    expect(btn).not.toBeNull();
    btn!.click();
    expect(onMenu).toHaveBeenCalledTimes(1);
    flushSync(() => root.unmount());
    host.remove();
  });
});

// PH2-0A: the default Spine markup is frozen. Boolean data attributes serialise as "" or "true" by React major.
const normData = (html: string) => html.replace(/(data-kb-[\w-]+)="true"/g, '$1=""');

describe("Spine default markup is frozen (PH2-0A)", () => {
  it("matches today's markup exactly, menu button included", () => {
    const html = renderToString(
      <Spine switcher="S" scope="C" search="Q" right="R" onMenu={() => {}} menuOpen={false} menuControls="nav" />,
    );
    expect(normData(html)).toBe(
      '<header data-kb-spine="" role="banner" class="kb-spine">' +
        '<div data-kb-spine-slot="switcher" class="kb-spine__slot kb-spine__switcher">S</div>' +
        '<div data-kb-spine-slot="scope" class="kb-spine__slot kb-spine__scope">C</div>' +
        '<div data-kb-spine-slot="search" class="kb-spine__slot kb-spine__search">Q</div>' +
        '<div data-kb-spine-slot="right" class="kb-spine__slot kb-spine__right">R</div>' +
        '<button type="button" data-kb-spine-menu="" class="kb-spine__menu" aria-label="Menu" aria-expanded="false" aria-controls="nav">' +
        '<span aria-hidden="true">\u2630</span></button></header>',
    );
  });
});
