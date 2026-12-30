// T18 — shared helpers for the Drive component tests (jsdom). Not a test file.

import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { vi } from "vitest";
import type { Drive } from "./driveApi";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

export interface Mounted {
  host: HTMLElement;
  root: Root;
  unmount(): void;
}

export function mount(el: ReactElement): Mounted {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(el));
  return {
    host,
    root,
    unmount: () => {
      act(() => root.unmount());
      host.remove();
    },
  };
}

export interface FetchCall {
  url: string;
  init: RequestInit;
  json: Record<string, unknown> | null;
}

export interface FetchRig {
  calls: FetchCall[];
  /** Queue the next response (defaults to `200 {}`). */
  reply(status: number, body?: unknown): void;
  urls(): string[];
}

/** Stub `fetch`; every call is recorded, replies are queued with `reply`. */
export function rigFetch(): FetchRig {
  const calls: FetchCall[] = [];
  const queue: Response[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      let json: Record<string, unknown> | null = null;
      if (typeof init.body === "string") json = JSON.parse(init.body) as Record<string, unknown>;
      // The preview of a picture that was uploaded: no reply of the test is for it, and it is none of the calls.
      if (/\/file\?/.test(url)) return new Response(null, { status: 404 });
      calls.push({ url, init, json });
      return queue.shift() ?? new Response("{}", { status: 200, headers: { "Content-Type": "application/json" } });
    }),
  );
  return {
    calls,
    reply: (status, body = {}) => {
      queue.push(
        new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } }),
      );
    },
    urls: () => calls.map((c) => c.url),
  };
}

export interface AnswerRig {
  calls: FetchCall[];
  urls(): string[];
  /** The prompt the next reads of the screen find; null for none. `abridged`: the program shows a part of it. */
  shows(prompt: string[] | null, abridged?: boolean): void;
  /** The token the daemon gives such a prompt. */
  token(prompt: string[]): string;
  /** Refuse the next key. */
  refuse(status: number, body: unknown): void;
  /** The bodies of the keys that were posted. */
  sent(): Array<Record<string, unknown>>;
}

/** Stub `fetch` as a daemon whose terminal shows a prompt. */
export function rigAnswers(): AnswerRig {
  const calls: FetchCall[] = [];
  const token = (lines: string[]): string => `token of ${lines.join("/")}`;
  let shown: string[] | null = [" Proceed?", " \u276f 1. Yes", "   2. No"];
  let part = false;
  let refusal: { status: number; body: unknown } | null = null;
  const reply = (status: number, body: unknown): Response =>
    ({ ok: status < 400, status, statusText: "", json: async () => body }) as unknown as Response;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit) => {
      const json = typeof init.body === "string" ? (JSON.parse(init.body) as Record<string, unknown>) : null;
      calls.push({ url, init, json });
      if (url.endsWith("/read")) {
        return reply(200, { text: (shown ?? ["Running"]).join("\n"), prompt: shown === null ? null : { lines: shown, token: token(shown), abridged: part } });
      }
      const refused = refusal;
      refusal = null;
      return refused === null ? reply(200, {}) : reply(refused.status, refused.body);
    }),
  );
  return {
    calls,
    urls: () => calls.map((c) => c.url),
    shows: (prompt, abridged = false) => {
      shown = prompt;
      part = abridged;
    },
    token,
    refuse: (status, body) => {
      refusal = { status, body };
    },
    sent: () => calls.flatMap((c) => (c.url.endsWith("/keys") && c.json !== null ? [c.json] : [])),
  };
}

export const mkDrive = (over: Partial<Drive> = {}): Drive => ({
  termId: "abcd1234",
  harness: "omp",
  viewer: "ws-abc1234567",
  confirm: vi.fn(async () => true),
  ...over,
});

/** Let pending promise continuations run (real timers). */
export async function settle(rounds = 6): Promise<void> {
  for (let i = 0; i < rounds; i += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

/** A cancelable pointer/mouse event on `el`; returns it so the caller can read `defaultPrevented`. */
export function press(el: Element, type: "pointerdown" | "pointerup" | "pointercancel" | "mousedown" = "pointerdown"): Event {
  const ev =
    type === "mousedown"
      ? new MouseEvent(type, { bubbles: true, cancelable: true })
      : new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 1, pointerType: "touch" });
  act(() => {
    el.dispatchEvent(ev);
  });
  return ev;
}

/** A finger tap: down, up, then the click the browser sends. Returns the pointerdown. */
export function tap(el: Element): Event {
  const down = press(el);
  press(el, "pointerup");
  click(el);
  return down;
}

export const byId = (host: ParentNode, id: string): HTMLElement => {
  const el = host.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  if (!el) throw new Error(`no [data-testid="${id}"]`);
  return el;
};

export const maybeById = (host: ParentNode, id: string): HTMLElement | null =>
  host.querySelector<HTMLElement>(`[data-testid="${id}"]`);

/** Type into a React-controlled textarea. */
export function typeInto(el: HTMLTextAreaElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
  if (!setter) throw new Error("no textarea value setter");
  act(() => {
    setter.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

export function click(el: Element): void {
  act(() => {
    (el as HTMLElement).click();
  });
}
