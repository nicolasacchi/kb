import {
  Fragment,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useSearchParams } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { PanelBody, PanelHandle, PanelMini, PanelTabs, type PanelTab } from "@kb/ui/SidePanel";
import type { DocSummary } from "../api/client";
import type { ReadingSummary } from "../api/reading";
import { useArtifactHostSuffix } from "../hooks/useArtifactHost";
import { useDocCode } from "../hooks/useDocCode";
import { useInspectorCollapsed } from "../hooks/useInspectorCollapsed";
import { useInspectorTab, type InspectorTab } from "../hooks/useInspectorTab";
import { useMetaEdit, type MetaPatch } from "../hooks/useMetaEdit";
import type { ReadMarkControl } from "../hooks/useReadMark";
import { useSessionByArtifact, useSessionDetail } from "../hooks/useSessions";
import { isOriginOfArtifact } from "../lib/artifactHost";
import type { ChildFolder } from "../lib/folderTree";
import { isTocHeadings, type TocHeading } from "../lib/frameMessages";
import { parsePane2 } from "../lib/paneUrl";
import { tocJumpParams } from "../lib/tocJumpTarget";
import AboutTab from "./inspector/AboutTab";
import FolderTab, { SessionWork, type FolderEntry } from "./inspector/FolderTab";
import LinksTab from "./inspector/LinksTab";
import SessionsTab from "./inspector/SessionsTab";
import type { SessionAnswer } from "./inspector/SessionGap";

export type { FolderEntry };

type PanelId = InspectorTab | "comments" | "versions";

const OPEN_TAB = '[role="tab"][aria-selected="true"]';

// The panel beside a document (invariant #30): six tabs on the shared frame
// (`ui/src/SidePanel.tsx`), one of them open and only its body on the page. On
// a phone it is the reader's one sheet. There is one for the whole reader, and it
// follows the focused document.
//
// What has to go on while another tab is open lives here and not in a tab: the
// contents the document's frame sends once, the saving of tags and category, and
// what is known of the cited code.
export default function PreviewInspector({
  kb,
  doc,
  progress,
  summary,
  readMark,
  descendants,
  folderCwd,
  onFolderCwd,
  childFolders,
  onMetaChange,
  asSheet = false,
  onMobileClose,
  panelMode = "inspect",
  onSwitchToInspect,
  onComments,
  onVersions,
  onJumpAgain,
  commentCount = 0,
  panelSlot,
}: {
  kb: string;
  doc: DocSummary;
  progress?: { pct: number; isDone: boolean };
  /// The cross-visit reading summary: furthest point, active time, stopping place.
  summary?: ReadingSummary | null;
  /// The read state and its toggle (route-owned; also on `x`).
  readMark?: ReadMarkControl | null;
  descendants?: FolderEntry[];
  /// The folder looked at, and the way to another one (owned by detail.tsx).
  /// Without `onFolderCwd` the folder belongs to the other document.
  folderCwd?: string;
  onFolderCwd?: (path: string) => void;
  /// Immediate subfolders of `folderCwd` (from the folders tree, pure).
  childFolders?: ChildFolder[];
  /// Puts edited tags and category into the route's `doc`, the one place they
  /// live. Absent: they are only shown.
  onMetaChange?: (patch: MetaPatch) => void;
  /// The phone's sheet: a modal dialog, with a handle that closes it.
  asSheet?: boolean;
  onMobileClose?: () => void;
  /// Comments and Versions are the route's: it says which is open and passes the
  /// open one as `panelSlot`. No `onComments`, no Comments tab.
  panelMode?: "inspect" | "comments" | "versions";
  onSwitchToInspect?: () => void;
  onComments?: () => void;
  onVersions?: () => void;
  /** The section asked for is the one in the address already. */
  onJumpAgain?: (param: "sec" | "pane2") => void;
  /// Open comments, without private notes.
  commentCount?: number;
  panelSlot?: ReactNode;
}) {
  const { collapsed, setCollapsed } = useInspectorCollapsed("detail");
  const { tab, setTab } = useInspectorTab("detail");
  const [searchParams, setSearchParams] = useSearchParams();
  const shrunk = collapsed && !asSheet;
  const active: PanelId = panelMode === "inspect" ? tab : panelMode;

  // The record of a session has its own Folder and Sessions tab. The session is
  // found by the document's id (#11), never by the file's name.
  const isSession = doc.kb_category === "memory-session";
  const queryClient = useQueryClient();
  const { data: byArtifact, loading: finding } = useSessionByArtifact(isSession ? kb : null, isSession ? doc.id : null);
  const session = byArtifact?.session ?? null;
  const sessionDetail = useSessionDetail(isSession ? (session?.session_id ?? null) : null);
  const sessionAnswer: SessionAnswer = {
    is:
      finding || sessionDetail.loading
        ? "loading"
        : sessionDetail.detail
          ? "here"
          : byArtifact && !session
            ? "unknown"
            : "failed",
    retry: () =>
      void queryClient.refetchQueries({
        queryKey: session ? ["session", session.session_id] : ["sessions", "by-artifact", kb, doc.id],
      }),
  };

  const code = useDocCode(kb, doc.id, !shrunk && (active === "all" || active === "links"));
  const meta = useMetaEdit(kb, doc, onMetaChange);

  // The document's headings and the one being read, as its frame sends them.
  // It sends the list once, so whoever needs it later finds it here.
  const hostSuffix = useArtifactHostSuffix();
  const [toc, setToc] = useState<TocHeading[]>([]);
  const [section, setSection] = useState<string | null>(null);
  useEffect(() => {
    setToc([]);
    setSection(null);
  }, [doc.id]);
  useEffect(() => {
    function onMessage(e: MessageEvent) {
      if (!isOriginOfArtifact(e.origin, doc.id, kb, hostSuffix)) return;
      const data = e.data as { kind?: string; toc?: unknown; id?: unknown } | null;
      if (!data || typeof data !== "object") return;
      if (data.kind === "kb:toc" && isTocHeadings(data.toc)) setToc(data.toc);
      else if (data.kind === "kb:section" && typeof data.id === "string") setSection(data.id);
    }
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [doc.id, kb, hostSuffix]);

  // A section is gone to through the address (`?sec=`, or the third field of
  // `?pane2=`), like every other jump: the pane that shows the document reads it.
  const pane2 = useMemo(() => parsePane2(searchParams.get("pane2")), [searchParams]);
  const jump = (heading: string) => {
    onMobileClose?.();
    const to = tocJumpParams(heading, kb, doc.source_relative, pane2);
    if (searchParams.get(to.param) === to.value) {
      onJumpAgain?.(to.param);
      return;
    }
    setSearchParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        next.set(to.param, to.value);
        return next;
      },
      { replace: true },
    );
  };

  // Shrinking, opening and a link to another tab take away the control that was
  // pressed: the one in its place gets the focus.
  const focusNext = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (focusNext.current) document.querySelector<HTMLElement>(`.kb-pinsp ${focusNext.current}`)?.focus();
    focusNext.current = null;
  }, [shrunk, active]);
  const setShrunk = (next: boolean, focus: string) => {
    focusNext.current = focus;
    setCollapsed(next);
  };

  // The top bar's Code chip opens Links by its stored name (`useSiblingChip`):
  // Comments or Versions must not stay in front of it. The event is this browser
  // tab's own, so a choice made in another one never closes the comments here.
  useEffect(() => {
    if (panelMode === "inspect") return;
    const show = () => onSwitchToInspect?.();
    window.addEventListener("kb:inspector-tab.detail", show);
    return () => window.removeEventListener("kb:inspector-tab.detail", show);
  }, [panelMode, onSwitchToInspect]);

  const select = (id: PanelId) => {
    if (id === "comments") onComments?.();
    else if (id === "versions") onVersions?.();
    else {
      onSwitchToInspect?.();
      setTab(id);
    }
  };

  const leaveFor = (id: PanelId) => {
    focusNext.current = OPEN_TAB;
    select(id);
  };

  const tabs: PanelTab<PanelId>[] = [
    {
      id: "all",
      label: "About",
      icon: <Icon.Doc />,
      attrs: { "data-kb-itab": "all" },
      mark: meta.error ? { tone: "err", text: "not saved" } : undefined,
    },
  ];
  if (onComments) {
    tabs.push({
      id: "comments",
      label: "Comments",
      icon: <Icon.Comment />,
      badge: commentCount,
      badgeWord: "open",
      badgeAttrs: { "data-kb-act": "comments-badge" },
      attrs: { "data-kb-act": "dock-comments" },
    });
  }
  tabs.push(
    {
      id: "links",
      label: "Links",
      icon: <Icon.Graph />,
      attrs: { "data-kb-itab": "links" },
      mark:
        code.drifted > 0
          ? { tone: "warn", text: `${code.drifted} code citation${code.drifted === 1 ? "" : "s"} drifted` }
          : undefined,
    },
    {
      id: "folder",
      label: isSession ? "Work" : "Folder",
      icon: <Icon.Folder />,
      attrs: { "data-kb-itab": "folder" },
    },
    { id: "sessions", label: "Sessions", icon: <Icon.Terminal />, attrs: { "data-kb-itab": "sessions" } },
  );
  if (onVersions) {
    tabs.push({ id: "versions", label: "Versions", icon: <Icon.History />, attrs: { "data-kb-act": "dock-versions" } });
  }

  if (shrunk) {
    return (
      <PanelMini
        className="kb-pinsp kb-pinsp--rail"
        label="artifact inspector"
        tabs={tabs}
        onOpenTab={(id) => {
          setShrunk(false, OPEN_TAB);
          if (id !== active) select(id);
        }}
        onExpand={() => setShrunk(false, '[data-kb-act="dock-toggle"]')}
        expandAttrs={{ "data-kb-act": "dock-toggle" }}
      />
    );
  }

  const body = () => {
    switch (active) {
      case "all":
        return (
          <AboutTab
            kb={kb}
            doc={doc}
            phone={asSheet}
            isSession={isSession}
            meta={meta}
            canEdit={!!onMetaChange}
            progress={progress}
            summary={summary}
            readMark={readMark}
            contents={toc}
            section={section}
            onJump={jump}
          />
        );
      case "links":
        return <LinksTab kb={kb} doc={doc} code={code} />;
      case "folder":
        return isSession ? (
          <SessionWork detail={sessionDetail} answer={sessionAnswer} />
        ) : (
          <FolderTab
            kb={kb}
            doc={doc}
            descendants={descendants}
            folderCwd={folderCwd}
            onFolderCwd={onFolderCwd}
            childFolders={childFolders}
          />
        );
      case "sessions":
        return (
          <SessionsTab
            kb={kb}
            doc={doc}
            isSession={isSession}
            session={session}
            detail={sessionDetail}
            answer={sessionAnswer}
            onComments={onComments && (() => leaveFor("comments"))}
            onVersions={onVersions && (() => leaveFor("versions"))}
          />
        );
      default:
        return panelSlot;
    }
  };

  return (
    <aside
      className="kb-panel kb-pinsp"
      {...(asSheet
        ? {
            role: "dialog" as const,
            "aria-modal": true,
            id: "kb-reader-sheet",
            "aria-label": "reader tools",
            tabIndex: -1,
            onKeyDown: keepTabInside,
          }
        : { "aria-label": "artifact inspector" })}
    >
      {asSheet && onMobileClose && (
        <PanelHandle open onToggle={onMobileClose} label="Close the panel" controls="kb-reader-sheet" />
      )}
      <PanelTabs
        tabs={tabs}
        active={active}
        onSelect={select}
        idBase="kb-reader"
        label="Panels of this document"
        longPress={asSheet}
        className="kb-pinsp__icons"
        end={
          asSheet ? undefined : (
            <button
              type="button"
              data-kb-act="dock-toggle"
              aria-label="Shrink panels"
              title="Shrink panels"
              onClick={() => setShrunk(true, '[data-kb-act="dock-toggle"]')}
            >
              <Icon.Arrow aria-hidden="true" />
            </button>
          )
        }
      />
      <PanelBody idBase="kb-reader" active={active} fill={panelMode !== "inspect"} className="kb-pinsp__body">
        {/* A new document starts with its lists, folds and editor closed. */}
        <Fragment key={panelMode === "inspect" ? `${kb}/${doc.id}` : panelMode}>{body()}</Fragment>
      </PanelBody>
    </aside>
  );
}

const TABBABLE =
  'a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), summary, [contenteditable="true"], [tabindex="0"]';

/// The phone sheet is modal: Tab goes round inside it, never to the page under the scrim.
function keepTabInside(e: ReactKeyboardEvent<HTMLElement>) {
  if (e.key !== "Tab" || e.defaultPrevented) return;
  const els = [...e.currentTarget.querySelectorAll<HTMLElement>(TABBABLE)].filter(
    (el) => el.tabIndex >= 0 && (typeof el.checkVisibility !== "function" || el.checkVisibility()),
  );
  const first = els[0];
  const last = els[els.length - 1];
  if (!first || !last) return;
  const cur = document.activeElement;
  if (e.shiftKey && (cur === first || cur === e.currentTarget)) {
    e.preventDefault();
    last.focus();
  } else if (!e.shiftKey && cur === last) {
    e.preventDefault();
    first.focus();
  }
}
