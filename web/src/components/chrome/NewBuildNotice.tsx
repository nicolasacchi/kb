import { useLayoutEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useLocation } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { pageActions, useNewBuild } from "../../hooks/useNewBuild";
import { useIsMobile } from "../../hooks/useIsMobile";
import { useDaemonDown, useNoticeRef } from "./DaemonDownBanner";
import "../../styles/newBuild.css";

const TERM_PAGE = /^\/(terminals|term)\/[^/]+/;

const TERM_SLOT = '[data-testid="term-needs-slot"]';

/// Quiet, persistent "newer version deployed" notice. Never focuses anything, never
/// intercepts keys, never reloads on its own.
///
/// Mounted once in the app shell. On the terminal page it is portaled into the shell's own
/// needs slot (desktop: a block above the panes; phone: the fixed strip under the measured
/// header, so it never covers the header buttons, the viewport input or the dock). Anywhere
/// else, or if the slot is absent, it is a fixed strip under the top bar.
export default function NewBuildNotice() {
  const { pathname } = useLocation();
  const { visible, dismiss } = useNewBuild();
  const [slot, setSlot] = useState<Element | null>(null);
  // PH2SHELLB: on a phone the app-slot notice is one 44 px row and yields to the daemon-down banner.
  const phone = useIsMobile();
  const daemonDown = useDaemonDown();
  const phoneRow = phone && !slot;
  const noticeRef = useNoticeRef("build");
  // The terminal route is lazy: its slot may mount after this component renders. Resolve it
  // in a layout effect and, when absent on a terminal path, watch the DOM until it appears.
  useLayoutEffect(() => {
    if (!visible || !TERM_PAGE.test(pathname)) {
      setSlot(null);
      return;
    }
    const find = () => document.querySelector(TERM_SLOT);
    const now = find();
    setSlot(now);
    if (now) return;
    const mo = new MutationObserver(() => {
      const el = find();
      if (el) {
        setSlot(el);
        mo.disconnect();
      }
    });
    mo.observe(document.body, { childList: true, subtree: true });
    return () => mo.disconnect();
  }, [pathname, visible]);
  if (!visible) return null;
  if (phoneRow && daemonDown) return null;
  const node = phoneRow ? (
    <div
      ref={noticeRef}
      className="kb-newbuild"
      data-slot="app"
      role="status"
      data-testid="new-build-notice"
      {...{ "aria-description": "Reloading does not end your open terminals." }}
    >
      <span className="kb-newbuild__text">A newer version is deployed.</span>
      <IconBtn
        className="kb-newbuild__ibtn"
        icon={<Icon.Refresh />}
        label="Reload"
        testId="new-build-reload"
        onClick={() => pageActions.reload()}
      />
      <IconBtn
        className="kb-newbuild__ibtn"
        icon={<Icon.X />}
        label="Dismiss"
        testId="new-build-dismiss"
        onClick={dismiss}
      />
    </div>
  ) : (
    <div
      ref={slot ? undefined : noticeRef}
      className="kb-newbuild"
      data-slot={slot ? "term" : "app"}
      role="status"
      data-testid="new-build-notice"
      title="Reloading does not end your open terminals."
    >
      <span className="kb-newbuild__text">
        A newer version is deployed.
        <span className="kb-newbuild__sub"> Reloading does not end your open terminals.</span>
      </span>
      <button
        type="button"
        className="kb-newbuild__btn kb-newbuild__btn--primary"
        data-testid="new-build-reload"
        onClick={() => pageActions.reload()}
      >
        Reload
      </button>
      {slot || phone ? (
        <button type="button" className="kb-newbuild__btn" data-testid="new-build-dismiss" onClick={dismiss}>
          Dismiss
        </button>
      ) : (
        <IconBtn
          className="kb-newbuild__ibtn"
          icon={<Icon.X />}
          label="Dismiss"
          testId="new-build-dismiss"
          onClick={dismiss}
        />
      )}
    </div>
  );
  return slot ? createPortal(node, slot) : node;
}
