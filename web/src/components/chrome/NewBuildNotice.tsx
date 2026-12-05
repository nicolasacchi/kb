import { createPortal } from "react-dom";
import { useLocation } from "react-router-dom";
import { pageActions, useNewBuild } from "../../hooks/useNewBuild";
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
  if (!visible) return null;
  const slot = TERM_PAGE.test(pathname) ? document.querySelector(TERM_SLOT) : null;
  const node = (
    <div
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
      <button type="button" className="kb-newbuild__btn" data-testid="new-build-dismiss" onClick={dismiss}>
        Dismiss
      </button>
    </div>
  );
  return slot ? createPortal(node, slot) : node;
}
