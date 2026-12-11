// PH2-CREV-DIFF — the phone-only parts of a diff file head (the sticky
// `.kbc-rdiff__section-head`). Rendered only under `useIsMobile()`, so the
// desktop DOM is untouched.
//
//   * `PhonePath` draws the path so that when it does not fit the TAIL (the
//     file name) stays visible and the head is clipped with an ellipsis on the
//     left: `direction: rtl` on the clipping box, a `<bdi>` isolating the text
//     so punctuation at either end of the path never reorders.
//   * `PhoneHeadMore` is the head's More button + sheet: the focus link and the
//     cue legend, the two controls that do not fit a one-row phone head.
import { useState, type ReactNode } from "react";
import { Link } from "react-router";
import { IconBtn } from "@kb/ui/IconBtn";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { Icon } from "../../components/iconSet";

export function PhonePath({ path }: { path: string }) {
  return (
    <span className="kbc-rdiff__section-path kbc-rdiff__section-path--phone" title={path}>
      <bdi>{path}</bdi>
    </span>
  );
}

export const LEGEND_TEXT =
  "M/A/D/R status. +/- lines changed. The checkbox marks the file viewed. Focus opens the single-file view. A dot with a number counts findings; diagnostics and impact chips sit in the file body.";

export function PhoneHeadMore({ path, focusHref }: { path: string; focusHref?: string }) {
  const [open, setOpen] = useState(false);
  const rows: MoreRow[] = [];
  if (focusHref) {
    rows.push({ kind: "action", label: "Focus on this file", icon: <Icon.External />, href: focusHref });
  }
  rows.push({ kind: "heading", label: "What the cues mean" });
  rows.push({
    kind: "custom",
    id: "legend",
    node: (
      <p className="kbc-rdiff__sheet-legend" data-kbc-rdiff-file-legend>
        {LEGEND_TEXT}
      </p>
    ),
  });
  const renderLink = (href: string, children: ReactNode, className: string, onNavigate: () => void) => (
    <Link to={href} className={className} onClick={onNavigate} data-kbc-rdiff-focus={path}>
      {children}
    </Link>
  );
  return (
    <>
      <IconBtn
        label="File actions"
        icon={<Icon.More />}
        className="kbc-rdiff__section-more"
        aria-haspopup="dialog"
        aria-expanded={open}
        attrs={{ "data-kbc-rdiff-section-more": path }}
        onClick={() => setOpen((v) => !v)}
      />
      <MoreSheet
        open={open}
        onClose={() => setOpen(false)}
        title="File actions"
        rows={rows}
        renderLink={renderLink}
      />
    </>
  );
}
