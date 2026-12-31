// The browser of an agent, over the whole window: the page it has open, live, and the person can take it over and give
// it back (docs/kb-term.md "The shared browser").
//
// It lies over the page of its terminal, which stays connected under it (`../coverPage.ts`); the address opens and
// closes it (`browserUrl.ts`). Few things: who drives, one main button, the address of the page as plain text, the
// picture, and a text field while the person drives. Closing the view changes nothing about who drives. What the page
// says is untrusted text and stands here as text only. No xterm import (`no-static-xterm.test.ts`).

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type KeyboardEvent, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { StateCard } from "@kb/ui/StateCard";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import type { TermBrowserEvent } from "../../api/generated/TermBrowserEvent";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { isVisible, subscribeVisibility } from "../../hooks/useTermAgents";
import { coverPage } from "../coverPage";
import { askFocus } from "../focusIntent";
import { FullscreenPortal } from "../FullscreenPortal";
import { useVisualHeight } from "../phone/useVisualHeight";
import { browserWsUrl } from "./browserApi";
import type { Picture } from "./frame";
import { askedSize, type Size } from "./geometry";
import { BrowserSession, FIRST, type ViewState } from "./session";
import { Stage, type StageHandle } from "./Stage";
import { TypeBar, type TypeHandle } from "./TypeBar";
import { termBrowserKey } from "./useTermBrowser";
import type { Wire } from "./viewSocket";
import { LOGIN_NOTE, emptyWords, whoWords } from "./words";
import "./browserView.css";

/** What Tab can reach inside the view. */
const TABBABLE = 'button:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex="0"]';
const none = (): (() => void) => () => {};

/** Draw one picture on `canvas`. The canvas keeps the last one until this one is read, so nothing flickers. */
export async function paint(canvas: HTMLCanvasElement | null, p: Picture, still: () => boolean): Promise<boolean> {
  if (canvas === null) return false;
  const bmp = await createImageBitmap(new Blob([p.bytes], { type: "image/jpeg" }));
  try {
    const to = canvas.getContext("2d");
    if (to === null || !still()) return false;
    if (canvas.width !== bmp.width) canvas.width = bmp.width;
    if (canvas.height !== bmp.height) canvas.height = bmp.height;
    to.drawImage(bmp, 0, 0);
    return true;
  } finally {
    bmp.close();
  }
}

export interface BrowserViewProps {
  termId: string;
  onClose: () => void;
}

export function BrowserView({ termId, onClose }: BrowserViewProps): ReactElement {
  const phone = usePhonePanel();
  const qc = useQueryClient();
  const confirm = useConfirmOptional();
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const room = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const stage = useRef<StageHandle>(null);
  const typing = useRef<TypeHandle>(null);
  const main = useRef<HTMLButtonElement>(null);
  const [session, setSession] = useState<BrowserSession | null>(null);
  const [zoomed, setZoomed] = useState(false);
  const [logins, setLogins] = useState(false);

  useVisualHeight(phone ? root : null);

  // Over the page, with the keyboard; both are given back at the end.
  useLayoutEffect(() => {
    if (root === null) return;
    const opener = document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null;
    const uncover = coverPage(root);
    root.focus({ preventScroll: true });
    return () => {
      uncover();
      if (opener?.isConnected === true) opener.focus({ preventScroll: true });
      else askFocus(termId, { from: document.activeElement, touch: false });
    };
  }, [root, termId]);

  useLayoutEffect(() => {
    const el = room.current;
    const size = askedSize({ w: el?.clientWidth ?? 0, h: el?.clientHeight ?? 0 }, 1, window.devicePixelRatio || 1);
    const s = new BrowserSession(
      termId,
      {
        open: (ticket, now) => new WebSocket(browserWsUrl(termId, ticket, now.w, now.h)) as unknown as Wire,
        paint: (p, still) => paint(canvas.current, p, still),
      },
      size,
      isVisible(),
    );
    setSession(s);
    // Nobody watches a page that is hidden: no connection, and no picture is made.
    const off = subscribeVisibility(() => s.setVisible(isVisible()));
    return () => {
      off();
      s.end();
      // The door in the panel says who drives now.
      void qc.invalidateQueries({ queryKey: termBrowserKey(termId) });
    };
  }, [termId, qc]);
  const state: ViewState = useSyncExternalStore(session?.subscribe ?? none, session?.get ?? (() => FIRST));

  const closing = useRef(false);
  const close = useCallback((): void => {
    if (closing.current) return;
    closing.current = true;
    onClose();
  }, [onClose]);
  // Android's Back closes the view. Esc is handled below: while the person drives it belongs to the page.
  useCloseRequest(true, close, { ignoreEscape: () => true });

  const { status, driving, busy, link, picture } = state;
  // A computer has its keyboard at hand: what is typed goes to the page at once. A phone opens it when it is asked.
  useEffect(() => {
    if (driving && !phone) typing.current?.focus();
  }, [driving, phone]);
  // The control that had the keyboard went with this render: the view has it, not the page behind.
  useEffect(() => {
    if (document.activeElement === document.body) root?.focus({ preventScroll: true });
  });

  const send = useCallback((events: readonly TermBrowserEvent[]): void => session?.send(events), [session]);
  const act = useCallback(
    (e: TermBrowserEvent): void => {
      if (e.kind === "tap") {
        typing.current?.moveOn();
        if (!phone) typing.current?.focus();
      }
      send([e]);
    },
    [send, phone],
  );
  const onSize = useCallback((s: Size): void => session?.setSize(s), [session]);
  const give = (): void => {
    typing.current?.moveOn();
    void session?.give().then((ok) => {
      if (ok) setLogins(false);
    });
  };
  const forget = async (): Promise<void> => {
    const ok = await confirm?.({
      title: "Forget the logins?",
      body: "The browser closes, and every login in it is deleted, also the ones remembered on this project.",
      confirmLabel: "Forget",
      danger: true,
    });
    if (ok === true && (await session?.forget()) === true) setLogins(false);
  };

  const onKey = (e: KeyboardEvent<HTMLDivElement>): void => {
    // Nothing that is typed here is a shortcut of the page behind.
    e.stopPropagation();
    if (e.defaultPrevented || e.nativeEvent.isComposing) return;
    if (e.key === "Escape") {
      e.preventDefault();
      if (!e.repeat) close();
      return;
    }
    if (e.key === "F6" && driving) {
      e.preventDefault();
      return typing.current?.focus();
    }
    if (e.key !== "Tab") return;
    const all = [...e.currentTarget.querySelectorAll<HTMLElement>(TABBABLE)].filter((el) => el.tabIndex >= 0);
    const first = all[0];
    const end = all[all.length - 1];
    const at = document.activeElement;
    if (first === undefined || end === undefined) return;
    if (e.shiftKey ? at === first || at === e.currentTarget : at === end) {
      e.preventDefault();
      (e.shiftKey ? end : first).focus();
    }
  };

  // -- what is drawn ----------------------------------------------------------------------------------------------
  const setupOk = status !== null && (status.state === "idle" || status.state === "agent" || status.state === "person");
  const empty = status === null ? null : emptyWords(status);
  const online = link.kind === "open";
  const who =
    link.kind === "ended"
      ? "The terminal ended."
      : link.kind === "refused"
        ? link.words
        : status === null
          ? "Connecting to the browser."
          : whoWords(status.state, state.here);
  const note = state.notice ?? (link.kind === "waiting" ? link.words : null);

  const card = useMemo((): ReactElement | null => {
    if (link.kind === "ended") return <StateCard kind="empty" title="The terminal ended." reason="Its browser closed with it." actions={[{ label: "Close", key: "close", onClick: close }]} />;
    if (link.kind === "refused") return <StateCard kind="refused" title="The browser cannot be shown." reason={link.words} actions={[{ label: "Try again", key: "retry", onClick: () => session?.retry() }]} />;
    if (empty !== null) return <StateCard kind="empty" title={empty.title} reason={empty.reason} />;
    if (picture === null) return <StateCard kind="loading" title={status === null ? "Connecting to the browser" : "Loading the picture"} />;
    return null;
  }, [link, empty?.title, empty?.reason, picture === null, status === null, close, session]);
  const shown = link.kind === "ended" || link.kind === "refused" ? null : picture;

  return (
    <FullscreenPortal>
      <div
        ref={setRoot}
        className="kb-brws"
        role="dialog"
        aria-modal="true"
        aria-label="Browser"
        tabIndex={-1}
        data-testid="browser-view"
        data-term={termId}
        data-state={status?.state ?? ""}
        data-driving={driving ? "1" : "0"}
        data-link={link.kind}
        onKeyDown={onKey}
      >
        <header className="kb-brws__bar">
          <p className="kb-brws__who" role="status" data-testid="browser-who">
            {who}
          </p>
          {driving ? (
            <button
              key="give"
              ref={main}
              type="button"
              className="kb-brws__btn kb-brws__btn--main"
              data-testid="browser-give"
              aria-disabled={busy !== null}
              onClick={(e) => {
                // It stands where Take over was: the second half of a double click is not meant for it.
                if (e.detail < 2) give();
              }}
            >
              Give back
            </button>
          ) : setupOk ? (
            <button
              key="take"
              ref={main}
              type="button"
              className="kb-brws__btn kb-brws__btn--main"
              data-testid="browser-take"
              aria-disabled={busy !== null || !online}
              onClick={(e) => {
                if (online && e.detail < 2) void session?.take();
              }}
            >
              Take over
            </button>
          ) : null}
          <IconBtn className="kb-brws__close" label="Close" icon={<Icon.X />} testId="browser-close" onClick={close} />
        </header>
        <div className="kb-brws__line">
          <p className="kb-brws__address" data-testid="browser-address" dir="ltr" title={status?.page?.address}>
            {status?.page?.address ?? ""}
          </p>
          {setupOk ? (
            <button type="button" className="kb-brws__quiet" aria-expanded={logins} data-testid="browser-logins" onClick={() => setLogins((v) => !v)}>
              Logins
            </button>
          ) : null}
          {phone && shown !== null ? (
            <IconBtn
              className="kb-brws__zoom"
              label={zoomed ? "Whole page" : "Zoom in"}
              icon={zoomed ? <Icon.Collapse /> : <Icon.Expand />}
              testId="browser-zoom"
              onClick={() => stage.current?.toggleZoom()}
            />
          ) : null}
        </div>
        {state.login ? (
          <p className="kb-brws__note" data-testid="browser-login-note">
            {LOGIN_NOTE}
          </p>
        ) : null}
        {logins && setupOk && status !== null ? (
          <div className="kb-brws__logins" role="group" aria-label="Logins" data-testid="browser-logins-panel">
            <label className="kb-brws__keep">
              <input
                type="checkbox"
                data-testid="browser-keep"
                checked={status.logins === "kept"}
                disabled={busy !== null || status.logins === "elsewhere"}
                onChange={(e) => void session?.keep(e.target.checked)}
              />
              Remember on this project
            </label>
            <span className="kb-brws__keepsay">
              {status.logins === "kept"
                ? "The logins stay for the next terminal."
                : status.logins === "elsewhere"
                  ? "Another terminal uses the remembered logins now."
                  : "The logins go when the browser closes."}
            </span>
            <button type="button" className="kb-brws__btn" data-testid="browser-forget" aria-disabled={busy !== null} onClick={() => void forget()}>
              Forget
            </button>
          </div>
        ) : null}
        {note !== null || state.reload ? (
          <div className="kb-brws__say">
            <p role="alert" data-testid="browser-notice">
              {note ?? "The page was not loaded anew, so that nothing in it gets lost."}
            </p>
            {state.reload ? (
              <button type="button" className="kb-brws__btn" data-testid="browser-reload" onClick={() => session?.reloadPage()}>
                Reload page
              </button>
            ) : null}
          </div>
        ) : null}
        <div className="kb-brws__main">
          <Stage room={room} canvas={canvas} page={shown} driving={driving} onZoomed={setZoomed} onSize={onSize} onAct={act} handle={stage} />
          {card === null ? null : <div className="kb-brws__card">{card}</div>}
        </div>
        {driving ? (
          <TypeBar
            field={status?.field ?? null}
            unsure={state.moving && status?.page?.login === true}
            phone={phone}
            send={send}
            onLeave={() => main.current?.focus()}
            handle={typing}
          />
        ) : null}
      </div>
    </FullscreenPortal>
  );
}
