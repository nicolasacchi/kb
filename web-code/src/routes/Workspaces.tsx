import { useState } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router";
import { fetchSet } from "../api/client";
import type { SetGroupOut, SetSummary } from "../api/types";
import EmptyState from "../components/EmptyState";
import { Icon } from "../components/iconSet";
import LoadFailed from "../components/LoadFailed";
import PageHeader from "../components/PageHeader";
import { IconBtn, iconBtnClass } from "@kb/ui/IconBtn";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { useIsMobile } from "../hooks/useIsMobile";
import { useConfirm } from "../components/ConfirmProvider";
import { useCreateSet, useDeleteSet, usePatchSet, useWorkspaceGroups } from "../hooks/useSets";
import { codeUrl } from "../lib/codeUrl";
import { relativeTime } from "../lib/format";
import { toast } from "../lib/toast";
import { workspacesUrl } from "../lib/setsUrl";
import { parseWorkspaceSnapshot } from "../lib/workspaceSnapshot";
import { LoadingRows } from "@kb/ui/LoadingRows";
import "../styles/sets.css";

/// Append `?workspace=<id>` (or `&workspace=<id>` when the URL already has
/// a query string) to a reader URL — the ONE-SHOT restore trigger
/// `Reader.tsx`'s workspace-open effect reads on mount (same posture
/// `?desk=`'s one-shot preset override takes, `desk/useDesk.ts`'s doc) —
/// deliberately NOT part of `lib/codeUrl.ts`'s permanent `ref`/`line`/
/// `pane2` grammar.
function withWorkspaceParam(url: string, id: string): string {
  return url + (url.includes("?") ? "&" : "?") + `workspace=${encodeURIComponent(id)}`;
}

/// V70-A10 ("Workspaces v0", D26) — `/r/{repo}/~workspaces`: the
/// branch-view list of workspaces, grouped by `ref`. `?ref=<branch>`
/// (a `~branches` row's "N workspaces" chip) narrows to one group with a
/// "show all" escape hatch. Open navigates to the FIRST entry's reader URL
/// with `?workspace=<id>` (`Reader.tsx` restores the desk from there);
/// rename/duplicate/delete are row actions, delete via `useConfirm` (root
/// CLAUDE.md invariant #32 — never `window.confirm`).
export default function Workspaces() {
  const { repo = "" } = useParams<{ repo: string }>();
  const [searchParams, setSearchParams] = useSearchParams();
  const navigate = useNavigate();
  const groups = useWorkspaceGroups(repo);
  const patchWorkspace = usePatchSet(repo);
  const deleteWorkspace = useDeleteSet(repo);
  const createWorkspace = useCreateSet(repo);
  const confirm = useConfirm();
  const isMobile = useIsMobile();
  // PH2-CSHELL — the phone row's one More cell opens this slim sheet.
  const [moreFor, setMoreFor] = useState<SetSummary | null>(null);

  const [renamingId, setRenamingId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const [duplicatingId, setDuplicatingId] = useState<string | null>(null);

  const refFilter = searchParams.get("ref");
  const allGroups = groups.data?.groups ?? [];
  const visibleGroups = refFilter ? allGroups.filter((g) => g.ref === refFilter) : allGroups;

  async function openWorkspace(w: SetSummary) {
    try {
      const view = await fetchSet(w.id);
      // The desk snapshot's own `pane1`/`pane2` name the EXACT file (+
      // line) that was open in each pane at save time — the precise
      // restore target. Falls back to the first saved span (e.g. a
      // CLI-`save`d workspace with no `desk_json` at all) when there is
      // none.
      const snapshot = view.desk_json ? parseWorkspaceSnapshot(view.desk_json) : null;
      const pane1 = snapshot?.pane1;
      const first = view.spans[0];
      const base = pane1
        ? codeUrl({ repo, path: pane1.path, line: pane1.line, pane2: snapshot?.pane2 ?? undefined })
        : first
          ? codeUrl({ repo, path: first.path, ref: first.ref, line: first.line_start })
          : codeUrl({ repo, path: "" });
      navigate(withWorkspaceParam(base, w.id));
    } catch (e) {
      toast.err(`couldn't open workspace: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  function startRename(w: SetSummary) {
    setRenamingId(w.id);
    setRenameDraft(w.name);
  }

  async function saveRename(id: string) {
    const n = renameDraft.trim();
    if (!n) return;
    try {
      await patchWorkspace.mutateAsync({ id, input: { name: n } });
      setRenamingId(null);
    } catch (e) {
      toast.err(`couldn't rename workspace: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  async function removeWorkspace(w: SetSummary) {
    const ok = await confirm({
      title: `Delete "${w.name}"?`,
      body: "Its notes go too. You can't undo this.",
      confirmLabel: "Delete",
    });
    if (!ok) return;
    try {
      await deleteWorkspace.mutateAsync(w.id);
    } catch (e) {
      toast.err(`couldn't delete workspace: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  async function duplicateWorkspace(w: SetSummary) {
    setDuplicatingId(w.id);
    try {
      const view = await fetchSet(w.id);
      await createWorkspace.mutateAsync({
        repo,
        name: `${view.name} copy`,
        kind: "workspace",
        description: view.description ?? undefined,
        description_md: view.description_md,
        ref: view.ref,
        desk_json: view.desk_json,
        spans: view.spans.map((s) => ({
          path: s.path,
          line_start: s.line_start,
          line_end: s.line_end,
          ref: s.ref,
          note: s.note,
        })),
      });
      toast.ok(`duplicated "${view.name}"`);
    } catch (e) {
      toast.err(`couldn't duplicate workspace: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setDuplicatingId(null);
    }
  }

  return (
    <main className="kbc-sets kbc-page" id="main">
      <PageHeader
        size="title"
        title={`Workspaces — ${repo}`}
        lede={
          // PH2-CSHELL — the desktop-action lede names a desk command that a
          // phone cannot run; it is not rendered there.
          isMobile ? undefined : 'Open files, saved from the reader with "Save workspace".'
        }
        actions={
          refFilter && (
            // DK-CODE-A — a chip with an X: the filter and its way out in one control.
            <button
              type="button"
              className="kbc-sets__filterchip"
              onClick={() => setSearchParams({})}
              title="Show all workspaces"
              data-kbc-workspaces-clear-ref
            >
              showing only <code>{refFilter}</code>
              <span className="kbc-sets__filterchip-x">
                <Icon.X aria-hidden />
                <span className="kbc-topbar__sr">show all</span>
              </span>
            </button>
          )
        }
      />

      {groups.error && (
        <LoadFailed
          what="the workspaces"
          error={groups.error}
          onRetry={() => void groups.refetch()}
          stale={groups.data !== undefined}
        />
      )}
      {groups.isLoading ? (
        <LoadingRows rows={5} rowHeight="56px" label="Loading the workspaces" />
      ) : !groups.data ? null : visibleGroups.length === 0 && refFilter && allGroups.length > 0 ? (
        <EmptyState
          icon={<Icon.Layers />}
          title={`No workspace for ${refFilter}`}
          hint="Workspaces of other branches are hidden by the filter."
          action={{ label: "Show all workspaces", to: workspacesUrl(repo) }}
        />
      ) : visibleGroups.length === 0 ? (
        <EmptyState
          icon={<Icon.Layers />}
          title="No workspaces yet"
          hint="In the reader, open a few files, then choose Save workspace."
        />
      ) : (
        visibleGroups.map((g: SetGroupOut) => (
          <section key={g.ref ?? "(no ref)"} className="kbc-sets__group" data-kbc-workspace-group={g.ref ?? ""}>
            <h2 className="kbc-sets__group-title kbc-section-label">{g.ref ?? "(no ref)"}</h2>
            <ul className="kbc-sets__list" data-kbc-workspaces-list>
              {g.workspaces.map((w) => (
                <li key={w.id} className="kbc-sets__row" data-kbc-workspace-row={w.id}>
                  {renamingId === w.id ? (
                    <form
                      className="kbc-sets__rename-form"
                      onSubmit={(e) => {
                        e.preventDefault();
                        void saveRename(w.id);
                      }}
                    >
                      <input
                        type="text"
                        value={renameDraft}
                        onChange={(e) => setRenameDraft(e.target.value)}
                        aria-label="rename workspace"
                        autoFocus
                        data-kbc-workspace-rename-input
                      />
                      {isMobile ? (
                        <>
                          <button
                            type="submit"
                            className="kbc-sets__rename-cell"
                            aria-label="Save name"
                            title="Save name"
                            data-kbc-workspace-rename-save
                          >
                            <Icon.Check aria-hidden />
                          </button>
                          <button
                            type="button"
                            className="kbc-sets__rename-cell"
                            aria-label="Cancel rename"
                            title="Cancel rename"
                            onClick={() => setRenamingId(null)}
                          >
                            <Icon.X aria-hidden />
                          </button>
                        </>
                      ) : (
                        <>
                          <button type="submit" data-kbc-workspace-rename-save>
                            Save
                          </button>
                          <button type="button" onClick={() => setRenamingId(null)}>
                            Cancel
                          </button>
                        </>
                      )}
                    </form>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="kbc-sets__row-name"
                        onClick={() => void openWorkspace(w)}
                        data-kbc-workspace-open={w.id}
                      >
                        {w.name}
                      </button>
                      {w.description && <span className="kbc-sets__row-desc">{w.description}</span>}
                      <span className="kbc-sets__row-meta" data-kbc-workspace-meta={w.id}>
                        {w.span_count} file{w.span_count === 1 ? "" : "s"} · {w.note_count} note
                        {w.note_count === 1 ? "" : "s"} · updated {relativeTime(w.updated_at)}
                      </span>
                      {isMobile ? (
                        <button
                          type="button"
                          className="kbc-sets__more"
                          aria-label={`More actions for ${w.name}`}
                          title="More"
                          aria-haspopup="dialog"
                          onClick={() => setMoreFor(w)}
                          data-kbc-workspace-more={w.id}
                        >
                          <Icon.More aria-hidden />
                        </button>
                      ) : (
                        <WorkspaceRowActions
                          w={w}
                          duplicating={duplicatingId === w.id}
                          onRename={startRename}
                          onDuplicate={(x) => void duplicateWorkspace(x)}
                          onDelete={(x) => void removeWorkspace(x)}
                        />
                      )}
                    </>
                  )}
                </li>
              ))}
            </ul>
          </section>
        ))
      )}
      {isMobile && (
        <MoreSheet
          open={moreFor !== null}
          onClose={() => setMoreFor(null)}
          title={moreFor ? `Actions for ${moreFor.name}` : "Workspace actions"}
          rows={moreFor ? workspaceMoreRows(moreFor, { startRename, duplicateWorkspace, removeWorkspace }) : []}
        />
      )}
    </main>
  );
}

/// DK-CODE-A — the desktop row's three verbs as icon buttons. Each keeps the
/// word it used to show as its accessible name and tooltip and the
/// `data-kbc-workspace-*` hook (Delete still goes through `useConfirm` in the
/// caller's handler). Exported so the markup is unit-pinned.
export function WorkspaceRowActions({
  w,
  duplicating,
  onRename,
  onDuplicate,
  onDelete,
}: {
  w: SetSummary;
  duplicating: boolean;
  onRename: (w: SetSummary) => void;
  onDuplicate: (w: SetSummary) => void;
  onDelete: (w: SetSummary) => void;
}) {
  return (
    <div className="kbc-sets__row-actions">
      <IconBtn
        className={iconBtnClass({ look: true })}
        label="Rename"
        icon={<Icon.Pen aria-hidden />}
        attrs={{ "data-kbc-workspace-rename": w.id }}
        onClick={() => onRename(w)}
      />
      <IconBtn
        className={iconBtnClass({ look: true })}
        label={duplicating ? "Duplicating…" : "Duplicate"}
        icon={<Icon.Copy aria-hidden />}
        attrs={{ "data-kbc-workspace-duplicate": w.id }}
        disabled={duplicating}
        onClick={() => onDuplicate(w)}
      />
      <IconBtn
        className={iconBtnClass({ look: true, tone: "warn" })}
        label="Delete"
        icon={<Icon.Trash aria-hidden />}
        attrs={{ "data-kbc-workspace-delete": w.id }}
        onClick={() => onDelete(w)}
      />
    </div>
  );
}

/// PH2-CSHELL — the phone More sheet's rows for one workspace: Rename, Duplicate
/// and Delete, each keeping the `data-kbc-workspace-*` hook the desktop button
/// carries. Delete is the warn row and still goes through `useConfirm`. Pure
/// given the three handlers, so the verb set and order are unit-pinned.
export function workspaceMoreRows(
  w: SetSummary,
  h: {
    startRename: (w: SetSummary) => void;
    duplicateWorkspace: (w: SetSummary) => Promise<void> | void;
    removeWorkspace: (w: SetSummary) => Promise<void> | void;
  },
): MoreRow[] {
  return [
    {
      icon: <Icon.Pen aria-hidden />,
      label: "Rename",
      attrs: { "data-kbc-workspace-rename": w.id },
      onSelect: () => h.startRename(w),
    },
    {
      icon: <Icon.Copy aria-hidden />,
      label: "Duplicate",
      attrs: { "data-kbc-workspace-duplicate": w.id },
      onSelect: () => void h.duplicateWorkspace(w),
    },
    {
      icon: <Icon.Trash aria-hidden />,
      label: "Delete",
      danger: true,
      attrs: { "data-kbc-workspace-delete": w.id },
      onSelect: () => void h.removeWorkspace(w),
    },
  ];
}
