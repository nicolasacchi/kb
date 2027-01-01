// RUNS - the screen of one small terminal: an xterm and its connection, under the block whose
// commands run in it. It is fetched with its first run.
//
// The stream is the one of every terminal (`TermSession`, the same socket below another path), but
// not a `TermEngine` of the pool: that one is made to outlive its panel, keeps pictures, holds typed
// text, writes the clipboard and may take a WebGL context, and the pool counts it among the terminals
// the tab keeps. This one lives as long as it is on the page, draws with the DOM renderer and is
// gone with its socket when its row leaves. The output is on the machine: it comes back with the
// next join.
//
// What the person types goes straight to the socket and nowhere else.

import { useEffect, useRef, useState, type MutableRefObject, type ReactElement } from "react";
import { Terminal } from "@xterm/xterm";
import { UnicodeGraphemesAddon } from "@xterm/addon-unicode-graphemes";
import "@xterm/xterm/css/xterm.css";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { mintRunTicket, sizeTermRun } from "../../api/termRuns";
import { TermsApiError } from "../../api/terms";
import { toast } from "../../lib/toast";
import { isLeaveKey } from "../barFocus";
import { tryWriteClipboardText } from "../clipboard";
import { cleanCopy } from "../copyText";
import { TERM_FONT_FAMILY, fontGate } from "../fonts";
import { inflater } from "../inflate";
import { clipboardAction } from "../input";
import { linksAtRow, openExternal } from "../links";
import { DriveError } from "../phone/driveError";
import { profileMatchesBundle } from "../pins";
import { installReplyGuards } from "../replyGuards";
import { readScreenReader } from "../screenReaderPref";
import { TermSession, type Phase } from "../session";
import { terminalTheme } from "../termStyles";
import type { ProfileFrame } from "../wire";
import { clampGrid } from "./runGrid";

/** A new size is told once the box rests. */
const SIZE_MS = 250;

export interface RunScreenHandle {
  /** To the program in front. False: there is no connection, nothing was sent. */
  send(data: string): boolean;
}

export interface RunScreenProps {
  termId: string;
  run: string;
  /** A command is at work and may read what is typed. */
  typing: boolean;
  /** A password is asked for: the keyboard goes here, when it is in this box or nowhere. */
  takes: boolean;
  /** Its shell is there: the size of the terminal counts. */
  alive: boolean;
  /** The stream ended: how the run ended is in the list. */
  onExit(): void;
  /** F6: the keyboard's way out. */
  onLeave(): void;
  handle: MutableRefObject<RunScreenHandle | null>;
}

const LEAVE_HINT = "Press F6 to move to the buttons below.";

const SAID: Partial<Record<Phase, string>> = {
  reconnecting: "No connection. The commands go on.",
  expired: "You are signed out. Reload the page.",
  blocked: "This terminal cannot be shown.",
};

export default function RunScreen(props: RunScreenProps): ReactElement {
  const { termId, run, typing, takes, handle } = props;
  const host = useRef<HTMLDivElement | null>(null);
  const now = useRef(props);
  now.current = props;
  const term = useRef<Terminal | null>(null);
  const [phase, setPhase] = useState<Phase>("connecting");

  useEffect(() => {
    const box = host.current;
    if (!box) return;
    let gone = false;
    let sizeTimer = 0;
    let told = "";
    let paint: unknown = null;

    const fit = (): void => {
      const t = term.current;
      const screen = t?.element?.querySelector(".xterm-screen")?.getBoundingClientRect();
      if (!t || !screen || screen.width === 0 || screen.height === 0 || !now.current.alive) return;
      const style = getComputedStyle(box);
      const width = box.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      const height = box.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
      const grid = clampGrid((width * t.cols) / screen.width, (height * t.rows) / screen.height);
      const key = `${grid.cols}x${grid.rows}`;
      // Another device may have made it its own size since: that is left alone until this box changes.
      if (key === told || (grid.cols === t.cols && grid.rows === t.rows)) return;
      told = key;
      void sizeTermRun(termId, run, grid).catch(() => undefined);
    };
    const fitSoon = (): void => {
      window.clearTimeout(sizeTimer);
      sizeTimer = window.setTimeout(fit, SIZE_MS);
    };

    const build = (profile: ProfileFrame): void => {
      const t = new Terminal({
        cols: profile.cols,
        rows: profile.rows,
        scrollback: profile.scrollback,
        scrollOnEraseInDisplay: true,
        macOptionClickForcesSelection: true,
        allowProposedApi: true,
        cursorInactiveStyle: "outline",
        fontSize: parseFloat(getComputedStyle(box).fontSize) || 13,
        fontFamily: TERM_FONT_FAMILY,
        theme: terminalTheme(termId, profile.theme),
        minimumContrastRatio: 4.5,
        drawBoldTextInBrightColors: false,
        screenReaderMode: readScreenReader(),
        disableStdin: !now.current.typing,
      });
      paint = profile.theme;
      t.open(box);
      t.loadAddon(new UnicodeGraphemesAddon());
      const width = t.unicode.versions.find((k) => /grapheme/i.test(k));
      if (width) t.unicode.activeVersion = width;
      const input = t.element?.querySelector(".xterm-helper-textarea");
      input?.setAttribute("aria-label", "Small terminal");
      input?.setAttribute("aria-description", LEAVE_HINT);
      guard(t);
      keys(t);
      links(t);
      t.onData((d) => void session.sendInput(d));
      t.onBinary((d) => void session.sendInput(d));
      term.current = t;
      box.style.background = t.options.theme?.background ?? "";
      if (now.current.takes) takeKeyboard(box, t);
      fitSoon();
    };

    const keys = (t: Terminal): void => {
      t.attachCustomKeyEventHandler((ev) => {
        if (isLeaveKey(ev)) {
          if (ev.type === "keydown") {
            ev.preventDefault();
            now.current.onLeave();
          }
          return false;
        }
        const action = clipboardAction(ev, t.hasSelection());
        if (action === "copy") {
          const text = t.getSelection();
          if (ev.type === "keydown" && text !== "") {
            ev.preventDefault();
            void tryWriteClipboardText(cleanCopy(text, t.getSelectionPosition()?.start.x ?? 0)).then((ok) => {
              if (ok) t.clearSelection();
              else toast.err("Could not copy to the clipboard");
            });
          }
          return false;
        }
        return action !== "paste";
      });
    };

    const session: TermSession = new TermSession({
      termId,
      run,
      sink: {
        write: (data, done) => {
          if (term.current) term.current.write(data, done);
          else done();
        },
        reset: () => term.current?.reset(),
        resize: (cols, rows) => term.current?.resize(cols, rows),
      },
      effects: {
        openSocket: (url, on) => {
          const ws = new WebSocket(url);
          ws.binaryType = "arraybuffer";
          ws.onmessage = (ev: MessageEvent) => {
            const data = ev.data as ArrayBuffer | string;
            if (data instanceof ArrayBuffer) on.onMessageBinary(new Uint8Array(data));
            else on.onMessageText(data);
          };
          ws.onclose = (ev) => on.onClose(ev.code, ev.reason);
          return { send: (d) => ws.send(d), close: (code = 1000) => ws.close(code) };
        },
        mintTicket: (_id, signal) =>
          mintRunTicket(termId, run, signal).catch((e: unknown) => {
            // The session reads the refusals of a terminal's own ticket.
            throw e instanceof DriveError ? new TermsApiError(e.status, e.type, e.detail) : e;
          }),
        now: () => Date.now(),
        setTimer: (fn, ms) => window.setTimeout(fn, ms),
        clearTimer: (h) => window.clearTimeout(h as number),
        random: () => Math.random(),
        inflate: inflater(),
      },
      callbacks: {
        onState: (s) => {
          if (gone) return;
          setPhase(s.phase);
          if (s.phase === "ended") now.current.onExit();
        },
        onProfile: (profile) => {
          const t = term.current;
          if (!profileMatchesBundle(profile)) session.block("viewer build differs from session profile");
          else if (!t) build(profile);
          else if (t.cols !== profile.cols || t.rows !== profile.rows) {
            t.resize(profile.cols, profile.rows);
            session.rejoinFull();
          }
        },
      },
    });

    handle.current = { send: (d) => session.sendInput(d) };
    void fontGate(document.fonts).ready.then(() => {
      if (!gone) session.start();
    });

    const shown = (): void => {
      session.setHidden(document.hidden);
      if (!document.hidden) session.kick();
    };
    const online = (): void => session.kick();
    const themed = (): void => {
      const t = term.current;
      if (!t) return;
      t.options.theme = terminalTheme(termId, paint);
      box.style.background = t.options.theme?.background ?? "";
    };
    document.addEventListener("visibilitychange", shown);
    window.addEventListener("online", online);
    window.addEventListener("pageshow", online);
    window.addEventListener(THEME_APPLIED_EVENT, themed);
    const watch = new ResizeObserver(fitSoon);
    watch.observe(box);
    const unTouch = scrollByTouch(box, () => term.current);

    return () => {
      gone = true;
      handle.current = null;
      window.clearTimeout(sizeTimer);
      watch.disconnect();
      unTouch();
      document.removeEventListener("visibilitychange", shown);
      window.removeEventListener("online", online);
      window.removeEventListener("pageshow", online);
      window.removeEventListener(THEME_APPLIED_EVENT, themed);
      session.dispose();
      term.current?.dispose();
      term.current = null;
    };
  }, [termId, run, handle]);

  useEffect(() => {
    if (term.current) term.current.options.disableStdin = !typing;
  }, [typing]);
  useEffect(() => {
    if (takes && host.current && term.current) takeKeyboard(host.current, term.current);
  }, [takes]);

  const said = SAID[phase];
  return (
    <>
      <div className="kb-run__screen" data-testid="run-screen" data-phase={phase} role="group" aria-label="Output of the commands" ref={host} />
      {said !== undefined ? <p className="kb-run__note">{said}</p> : null}
    </>
  );
}

function takeKeyboard(box: HTMLElement, t: Terminal): void {
  const at = document.activeElement;
  if (at === null || at === document.body || box.closest("[data-runbox]")?.contains(at)) t.focus();
}

/** No question of a program is answered by the page, and no program writes the clipboard from here. */
function guard(t: Terminal): void {
  const flat = (params: (number | number[])[]): number[] => params.flat();
  const id = (prefix: string, intermediates: string, final: string): { prefix?: string; intermediates?: string; final: string } => ({
    final,
    ...(prefix === "" ? {} : { prefix }),
    ...(intermediates === "" ? {} : { intermediates }),
  });
  installReplyGuards({
    registerCsiHandler: (p, i, f, handler) => t.parser.registerCsiHandler(id(p, i, f), (params) => handler(flat(params))),
    registerOscHandler: (code, handler) => t.parser.registerOscHandler(code, handler),
    registerDcsHandler: (p, i, f, handler) => t.parser.registerDcsHandler(id(p, i, f), (data, params) => handler(flat(params), data)),
  });
  t.parser.registerOscHandler(52, () => true);
}

/** A login prints an address: it opens. */
function links(t: Terminal): void {
  t.registerLinkProvider({
    provideLinks: (y, done) => {
      const buf = t.buffer.active;
      const rows = {
        length: buf.length,
        row: (i: number) => {
          const l = buf.getLine(i);
          return l ? { text: l.translateToString(true), wrapped: l.isWrapped } : null;
        },
      };
      const found = linksAtRow(rows, y - 1, t.cols).map((l) => ({
        range: { start: l.start, end: l.end },
        text: l.url,
        activate: (_e: MouseEvent, text: string) => {
          if (!t.hasSelection()) openExternal(text, window);
        },
      }));
      done(found.length === 0 ? undefined : found);
    },
  });
}

/** A finger moves the output; at its ends it moves the page. */
function scrollByTouch(box: HTMLElement, get: () => Terminal | null): () => void {
  let y = 0;
  let rest = 0;
  const start = (e: TouchEvent): void => {
    y = e.touches[0]?.clientY ?? 0;
    rest = 0;
  };
  const move = (e: TouchEvent): void => {
    const t = get();
    const at = e.touches[0]?.clientY;
    if (!t || at === undefined || e.touches.length !== 1) return;
    const buf = t.buffer.active;
    const by = y - at;
    y = at;
    if (by < 0 ? buf.viewportY === 0 : buf.viewportY >= buf.baseY) return;
    if (e.cancelable) e.preventDefault();
    const cell = (t.element?.querySelector(".xterm-screen")?.getBoundingClientRect().height ?? 0) / t.rows;
    if (cell === 0) return;
    rest += by / cell;
    const lines = Math.trunc(rest);
    rest -= lines;
    if (lines !== 0) t.scrollLines(lines);
  };
  box.addEventListener("touchstart", start, { passive: true });
  box.addEventListener("touchmove", move, { passive: false });
  return () => {
    box.removeEventListener("touchstart", start);
    box.removeEventListener("touchmove", move);
  };
}
