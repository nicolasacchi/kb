import { useEffect, useMemo, useState } from "react";
import { Link } from "react-router-dom";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useInbox } from "../hooks/useInbox";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile } from "../hooks/useIsMobile";
import { artifactHref } from "../lib/artifactHref";
import { isNewSince, markInboxSeen, readInboxSeen } from "../lib/inboxSeen";
import { folderOf } from "../lib/inboxText";
import { relativeAge } from "../lib/time";
import type { InboxItem } from "../api/inbox";
import {
  approveProposal,
  fetchProposals,
  rejectProposal,
  type ProposalItem,
  type ProposalsResponse,
} from "../api/client";
import EmptyState from "../components/EmptyState";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";
import { tellApart } from "@kb/ui/tellApart";
import ProposalRow from "../components/ProposalRow";
import { GuestDropsInbox } from "../components/guests/GuestDropsInbox";
import {
  ArchiveArtifactButton,
  InboxActionRail,
  InboxCommentRow,
  showSwipeHintOnce,
  type InboxTarget,
} from "../components/InboxTriage";

// Z4 — the fleet-wide open-comments inbox. Every OPEN kb-comments/1 comment
// across every corpus, grouped by artifact, newest activity first. One place
// to catch replies that would otherwise sit silently per-artifact. Each group
// deep-links to the reader with the comments panel pre-opened
// (`?panel=comments`, consumed once by detail.tsx — invariant #30).
//
// A comment is answered where it stands: Reply opens its thread and a field
// under the row (InboxAnswer.tsx). `answering` names the one open row.
//
// W1.mobile — per-item triage lives in InboxTriage.tsx: resolve/reply on
// every comment row (buttons-first, desktop + mobile), archive on the
// artifact card header, plus two mobile-only enhancements (a thumb-zone
// action rail + swipe on the row). `activeCommentId` tracks which row is
// "active" (tapped) on mobile — the ONLY thing driving the rail's target;
// it self-clears the instant the active comment disappears from `items`
// (resolved, or its artifact archived), so a successful action always
// dismisses the rail without a separate "close" wire.

type Group = {
  kb: string;
  artifactId: string;
  title: string;
  sourceRelative: string | null;
  latest: number;
  items: InboxItem[];
};

function groupByArtifact(items: InboxItem[]): Group[] {
  const map = new Map<string, Group>();
  for (const it of items) {
    const key = `${it.kb} ${it.artifact_id}`;
    let g = map.get(key);
    if (!g) {
      g = {
        kb: it.kb,
        artifactId: it.artifact_id,
        title: it.title,
        sourceRelative: it.source_relative ?? null,
        latest: it.updated_at,
        items: [],
      };
      map.set(key, g);
    }
    g.items.push(it);
    if (it.updated_at > g.latest) g.latest = it.updated_at;
  }
  // Newest-active group first; items within a group already arrive
  // updated_at-desc from the server, but re-sort defensively.
  const groups = Array.from(map.values());
  for (const g of groups) g.items.sort((a, b) => b.updated_at - a.updated_at);
  groups.sort((a, b) => b.latest - a.latest);
  return groups;
}

// W2.15b — the tribal-knowledge proposal inbox key (documented in
// queryClient.ts's key-contract comment block, bridged there on
// proposal.created/proposal.resolved). Fleet-wide (no `kb` arg from this
// route), matching the fleet-wide ["inbox"] shape above — no dedicated hook
// file per this phase's file ownership, so the query + optimistic
// approve/reject mutations live inline here.
const PROPOSALS_KEY = ["proposals"] as const;
const EMPTY_PROPOSALS: ProposalItem[] = [];

export default function InboxRoute() {
  useDocumentTitle("Inbox");
  const {
    items,
    totalOpen,
    loading,
    error,
    retry,
    resolveItem,
    reopenItem,
    answerItem,
    archiveArtifact,
  } = useInbox();
  const isMobile = useIsMobile();
  const groups = useMemo(() => groupByArtifact(items), [items]);
  // Two documents may carry one title: say which is which by its folder.
  const apart = useMemo(
    () =>
      tellApart(
        groups.map((g) => ({
          name: g.title || g.artifactId,
          hints: [folderOf(g.sourceRelative) || null, g.kb, g.sourceRelative],
        })),
      ),
    [groups],
  );

  // What was on screen the last time stays the mark for this whole visit; the
  // next visit starts from what this one showed.
  const [seenAt] = useState(readInboxSeen);
  useEffect(() => {
    if (!loading && error === null) markInboxSeen(items);
  }, [items, loading, error]);
  const newCount = useMemo(
    () => items.filter((i) => isNewSince(i, seenAt)).length,
    [items, seenAt],
  );

  const queryClient = useQueryClient();
  const proposalsQuery = useQuery({
    queryKey: PROPOSALS_KEY,
    queryFn: ({ signal }) => fetchProposals({}, signal),
  });
  const proposals = proposalsQuery.data?.items ?? EMPTY_PROPOSALS;

  const approveProposalItem = async (kb: string, id: string) => {
    queryClient.setQueryData<ProposalsResponse>(PROPOSALS_KEY, (prev) =>
      prev
        ? {
            items: prev.items.filter((p) => !(p.kb === kb && p.id === id)),
            total: Math.max(0, prev.total - 1),
          }
        : prev,
    );
    try {
      await approveProposal(kb, id);
    } catch (e) {
      void queryClient.invalidateQueries({ queryKey: PROPOSALS_KEY });
      throw e;
    }
  };

  const rejectProposalItem = async (kb: string, id: string) => {
    queryClient.setQueryData<ProposalsResponse>(PROPOSALS_KEY, (prev) =>
      prev
        ? {
            items: prev.items.filter((p) => !(p.kb === kb && p.id === id)),
            total: Math.max(0, prev.total - 1),
          }
        : prev,
    );
    try {
      await rejectProposal(kb, id);
    } catch (e) {
      void queryClient.invalidateQueries({ queryKey: PROPOSALS_KEY });
      throw e;
    }
  };

  // PH2-TRIAGE-B — the one-time swipe hint, on the first phone open of the
  // inbox that has a comment row to swipe (browser-local flag, never desktop).
  const hasRows = items.length > 0;
  useEffect(() => {
    if (isMobile && hasRows) showSwipeHintOnce();
  }, [isMobile, hasRows]);

  // Which comment row is "active" (tapped, mobile-only) — the rail's sole
  // target. Self-clears the moment it stops appearing in `items` (resolved,
  // or its artifact archived) so a successful action always dismisses the
  // rail with no separate close wire.
  const [activeCommentId, setActiveCommentId] = useState<string | null>(null);
  const [answering, setAnswering] = useState<string | null>(null);
  useEffect(() => {
    if (activeCommentId && !items.some((i) => i.comment_id === activeCommentId)) {
      setActiveCommentId(null);
    }
  }, [activeCommentId, items]);

  const activeTarget: InboxTarget | null = useMemo(() => {
    if (!activeCommentId) return null;
    const it = items.find((i) => i.comment_id === activeCommentId);
    if (!it) return null;
    return {
      kb: it.kb,
      artifactId: it.artifact_id,
      commentId: it.comment_id,
      sourceRelative: it.source_relative ?? null,
      title: it.title || it.artifact_id,
    };
  }, [activeCommentId, items]);

  return (
    <div className="inbox-view">
      {proposals.length > 0 && (
        <section className="proposals-section" aria-label="Proposals">
          <h2 className="proposals-section__title">
            Proposals
            <span className="inbox-view__count">{proposals.length}</span>
          </h2>
          {!isMobile && (
            <p className="proposals-section__sub">
              Memory candidates awaiting review — approve writes a memory,
              reject discards it.
            </p>
          )}
          <ul className="proposal-list">
            {proposals.map((p) => (
              <ProposalRow
                key={`${p.kb} ${p.id}`}
                item={p}
                onApprove={approveProposalItem}
                onReject={rejectProposalItem}
              />
            ))}
          </ul>
        </section>
      )}

      <GuestDropsInbox />

      <header className="inbox-view__head">
        <h1 className="inbox-view__title">
          Comments inbox
          {totalOpen > 0 && (
            <span className="inbox-view__count">{totalOpen}</span>
          )}
        </h1>
        {!isMobile && (
          <p className="inbox-view__sub">
            Every open comment across every corpus, newest activity first.
            {newCount > 0 && ` ${newCount} new since you last looked.`}
          </p>
        )}
      </header>

      {error && groups.length === 0 && (
        <StateCard
          kind="degraded"
          title="The inbox could not be read"
          reason={`The daemon did not answer: ${error}`}
          actions={[{ label: "Try again", onClick: retry, key: "retry" }]}
        />
      )}
      {error && groups.length > 0 && (
        <div className="inbox-view__error" role="alert">
          The inbox could not be read again, so this list may be old.{" "}
          <button type="button" className="inbox-view__retry" onClick={retry}>
            Try again
          </button>
        </div>
      )}

      {loading && (
        <div className="inbox-view__loading">
          <LoadingRows rows={5} rowHeight="88px" label="Loading comments" />
        </div>
      )}

      {!error && !loading && groups.length === 0 && (
        <EmptyState
          icon={<Icon.Comment />}
          title="No open comments"
          hint="Comments you or Claude leave on artifacts show up here until they’re resolved."
          cli="kb comments inbox"
        />
      )}

      {groups.length > 0 && (
        <ul className="inbox-list">
          {groups.map((g, i) => (
            <InboxGroupCard
              key={`${g.kb} ${g.artifactId}`}
              group={g}
              apart={apart[i] ?? null}
              seenAt={seenAt}
              activeCommentId={isMobile ? activeCommentId : null}
              answering={answering}
              swipeEnabled={isMobile}
              onActivate={setActiveCommentId}
              onAnswering={setAnswering}
              onAnswer={answerItem}
              onResolve={resolveItem}
              onReopen={reopenItem}
              onArchive={archiveArtifact}
            />
          ))}
        </ul>
      )}
      {items.length > 0 && totalOpen > items.length && (
        <p className="inbox-view__more">
          The newest {items.length} of {totalOpen} are shown. The rest follow as you
          resolve these.
        </p>
      )}

      {isMobile && (
        <InboxActionRail
          target={activeTarget}
          onResolve={resolveItem}
          onReopen={reopenItem}
          onReply={setAnswering}
          onArchive={archiveArtifact}
          onDismiss={() => setActiveCommentId(null)}
        />
      )}
    </div>
  );
}

function InboxGroupCard({
  group,
  apart,
  seenAt,
  activeCommentId,
  answering,
  swipeEnabled,
  onActivate,
  onAnswering,
  onAnswer,
  onResolve,
  onReopen,
  onArchive,
}: {
  group: Group;
  /// What tells this card from another with the same title; null when nothing has to.
  apart: string | null;
  seenAt: number | null;
  activeCommentId: string | null;
  answering: string | null;
  swipeEnabled: boolean;
  onActivate: (commentId: string | null) => void;
  onAnswering: (commentId: string | null) => void;
  onAnswer: (
    kb: string,
    artifactId: string,
    commentId: string,
    body: string,
  ) => Promise<void>;
  onResolve: (kb: string, artifactId: string, commentId: string) => Promise<void>;
  onReopen: (kb: string, artifactId: string, commentId: string) => Promise<void>;
  onArchive: (
    kb: string,
    artifactId: string,
    sourceRelative: string,
  ) => Promise<void>;
}) {
  const href = group.sourceRelative
    ? artifactHref(group.kb, group.sourceRelative, { panel: "comments" })
    : null;
  const title = group.title || group.artifactId;
  return (
    <li className="inbox-card" data-testid="inbox-card">
      <div className="inbox-card__head">
        <span className="inbox-card__kb" title={`corpus: ${group.kb}`}>
          {group.kb}
        </span>
        {href ? (
          <Link className="inbox-card__title" to={href}>
            {title}
          </Link>
        ) : (
          <span className="inbox-card__title inbox-card__title--dead" title="artifact no longer indexed">
            {title}
          </span>
        )}
        {apart && <span className="inbox-card__apart">{apart}</span>}
        <span
          className="inbox-card__age"
          title={new Date(group.latest * 1000).toLocaleString()}
        >
          {relativeAge(group.latest)}
        </span>
        {!swipeEnabled && (
          <ArchiveArtifactButton
            kb={group.kb}
            artifactId={group.artifactId}
            sourceRelative={group.sourceRelative}
            title={title}
            onArchive={onArchive}
          />
        )}
      </div>
      <ul className="inbox-card__comments">
        {group.items.map((it) => (
          <InboxCommentRow
            key={it.comment_id}
            kb={group.kb}
            artifactId={group.artifactId}
            sourceRelative={group.sourceRelative}
            item={it}
            active={activeCommentId === it.comment_id}
            isNew={isNewSince(it, seenAt)}
            showAge={group.items.length > 1}
            answering={answering === it.comment_id}
            swipeEnabled={swipeEnabled}
            onActivate={onActivate}
            onAnswering={onAnswering}
            onAnswer={onAnswer}
            onResolve={onResolve}
            onReopen={onReopen}
          />
        ))}
      </ul>
    </li>
  );
}
