// One memory in a list: its name, one line of facts, and "..." for everything one can do with it. The whole row opens
// the memory. Shown only, never a ranking signal.

import { memo, useState, type ReactNode } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { Menu, type MenuEntry, type MenuItem } from "@kb/ui/Menu";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import type { RecallHit } from "../../api/client";
import { artifactHref } from "../../lib/artifactHref";
import { ageText, givenText, linkedText, setAsideText } from "../../lib/memoryWords";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import { useForgetMemory } from "../MemoryActions";

/** What opens in a window of its own. */
export type MemoryDialog = "details" | "links" | "importance" | "copy";

/** Everything a row can ask for. One object for all rows, so a row is drawn again only when its own memory changes. */
export type RowActions = {
  togglePin: (h: RecallHit) => void;
  setImportance: (h: RecallHit, next: number) => void;
  open: (dialog: MemoryDialog, h: RecallHit) => void;
  changed: () => void;
};

export type MemoryRowProps = {
  h: RecallHit;
  /** Names the row in its list. A memory of two projects has two rows. */
  rowKey: string;
  /** The project it is shown under; null in a list of all. */
  group: string | null;
  pinned: boolean;
  importance: number;
  /** False where the answer carries no recall counts (the memories of one session). */
  counted: boolean;
  /** The one row of the page whose controls are in the Tab order. */
  isStop: boolean;
  phone: boolean;
  actions: RowActions;
};

const MemoryRow = memo(function MemoryRow({
  h,
  rowKey,
  group,
  pinned,
  importance,
  counted,
  isStop,
  phone,
  actions,
}: MemoryRowProps) {
  const facts = [
    // First: the line is cut at its end.
    setAsideText(h.verdicts),
    ageText(h.age_days),
    counted ? givenText(h.recall_count) : "",
    pinned ? "pinned" : "",
    linkedText(h, group),
  ].filter(Boolean);
  const Actions = phone ? PhoneActions : DeskActions;
  return (
    <div className="kb-memrow" data-testid="memory-item" data-id={h.id} data-row-key={rowKey}>
      <span className="kb-memrow__text">
        <Link
          className="kb-memrow__title"
          to={artifactHref(h.kb, h.source_relative)}
          title={h.title}
          tabIndex={isStop ? 0 : -1}
        >
          {h.title}
        </Link>
        <span className="kb-memrow__facts" data-testid="memory-meta">
          {facts.join(" · ")}
        </span>
      </span>
      <Actions h={h} pinned={pinned} importance={importance} isStop={isStop} actions={actions} />
    </div>
  );
});
export default MemoryRow;

type ActionProps = Pick<MemoryRowProps, "h" | "pinned" | "importance" | "isStop" | "actions">;

function DeskActions({ h, pinned, isStop, actions }: ActionProps) {
  const navigate = useNavigate();
  const forget = useForgetMemory(h.kb, h.id, h.title, actions.changed);
  const entry = (id: string, label: string, onSelect: () => void): MenuEntry => ({
    id,
    label,
    onSelect,
    attrs: { "data-testid": `memory-act-${id}` },
  });
  const sid = h.session_id;
  const items: MenuItem[] = [
    entry("pin", pinned ? "Unpin" : "Pin", () => actions.togglePin(h)),
    entry("details", "Details", () => actions.open("details", h)),
    ...(sid ? [entry("session", "Session that wrote it", () => navigate(sessionTurnUrl(sid, null)))] : []),
    entry("links", "Who gets it", () => actions.open("links", h)),
    entry("importance", "Importance", () => actions.open("importance", h)),
    entry("copy", "Copy to a corpus", () => actions.open("copy", h)),
    { rule: true },
    { ...entry("forget", "Forget", () => void forget()), tone: "danger" },
  ];
  return (
    <span className="kb-memrow__acts">
      {/* Not `fixed`: a menu under the last row in view can be scrolled to. */}
      <Menu
        align="end"
        items={items}
        surfaceLabel={`actions for ${h.title}`}
        trigger={{
          label: "more actions",
          icon: <Icon.More aria-hidden="true" />,
          testId: "memory-more",
          className: "kb-memrow__more",
          tabIndex: isStop ? 0 : -1,
        }}
      />
    </span>
  );
}

// A router link drawn as a sheet row (ui/ imports no router).
const sheetLink = (href: string, children: ReactNode, className: string, onNavigate: () => void): ReactNode => (
  <Link to={href} className={className} onClick={onNavigate}>
    {children}
  </Link>
);

// The sheet hands the focus back to its opener when it closes, which would land on top of what the row opens.
const afterSheet = (fn: () => void) => () => {
  setTimeout(fn, 0);
};

const STEP = 0.05;
const clamp = (v: number) => Math.min(1, Math.max(0, Math.round(v * 100) / 100));

function PhoneActions({ h, pinned, importance, actions }: ActionProps) {
  const [open, setOpen] = useState(false);
  const forget = useForgetMemory(h.kb, h.id, h.title, actions.changed);
  const rows: MoreRow[] = [
    {
      icon: <Icon.Pin />,
      label: pinned ? "Unpin" : "Pin",
      testId: "memory-act-pin",
      onSelect: () => actions.togglePin(h),
    },
    {
      icon: <Icon.Info />,
      label: "Details",
      testId: "memory-act-details",
      onSelect: afterSheet(() => actions.open("details", h)),
    },
    ...(h.session_id
      ? [
          {
            icon: <Icon.History />,
            label: "Session that wrote it",
            testId: "memory-act-session",
            href: sessionTurnUrl(h.session_id, null),
          } satisfies MoreRow,
        ]
      : []),
    {
      icon: <Icon.Folder />,
      label: "Who gets it",
      testId: "memory-act-links",
      onSelect: afterSheet(() => actions.open("links", h)),
    },
    {
      kind: "stepper",
      label: "Importance",
      value: importance.toFixed(2),
      testId: "memory-act-importance",
      decreaseLabel: "less important",
      increaseLabel: "more important",
      canDecrease: importance > 0,
      canIncrease: importance < 1,
      onDecrease: () => actions.setImportance(h, clamp(importance - STEP)),
      onIncrease: () => actions.setImportance(h, clamp(importance + STEP)),
    },
    {
      icon: <Icon.Copy />,
      label: "Copy to a corpus",
      testId: "memory-act-copy",
      onSelect: afterSheet(() => actions.open("copy", h)),
    },
    {
      icon: <Icon.Trash />,
      label: "Forget",
      danger: true,
      testId: "memory-act-forget",
      onSelect: afterSheet(() => void forget()),
    },
  ];
  return (
    <span className="kb-memrow__acts">
      <IconBtn
        label="more actions"
        icon={<Icon.More aria-hidden="true" />}
        testId="memory-more"
        className="kb-memrow__more kb-triage-ibtn"
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen(true)}
      />
      <MoreSheet open={open} onClose={() => setOpen(false)} title="memory actions" rows={rows} renderLink={sheetLink} />
    </span>
  );
}
