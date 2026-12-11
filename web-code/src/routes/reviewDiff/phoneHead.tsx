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
import { createPortal } from "react-dom";
import { Link } from "react-router";
import { IconBtn } from "@kb/ui/IconBtn";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { Icon } from "../../components/iconSet";
import { FileLegendContent } from "../../components/diff/FileHeaderLegend";

export function PhonePath({ path }: { path: string }) {
  return (
    <span className="kbc-rdiff__section-path kbc-rdiff__section-path--phone" title={path}>
      <bdi>{path}</bdi>
    </span>
  );
}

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
        <FileLegendContent />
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
      {/* Portaled to <body>: `.kbc-rdiff__section` is `isolation:isolate`, so a
          sheet left inside it would paint under every LATER section. */}
      {createPortal(
        <MoreSheet
          open={open}
          onClose={() => setOpen(false)}
          title="File actions"
          rows={rows}
          renderLink={renderLink}
        />,
        document.body,
      )}
    </>
  );
}
