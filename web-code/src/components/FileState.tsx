import type { ReactNode } from "react";
import { Link } from "react-router";
import { StateCard, type StateAction } from "@kb/ui/StateCard";
import { codeUrl } from "../lib/codeUrl";
import { fileName, fileProblem, fileProblemText } from "../lib/fileState";
import { fullSearchUrl } from "../lib/searchLanes";

export interface FileStateProps {
  repo: string;
  path: string;
  gitRef?: string;
  /// The read's own error. Absent for a file that was read but is not text.
  error?: unknown;
  onRetry: () => void;
}

const renderLink = (href: string, children: ReactNode) => <Link to={href}>{children}</Link>;

/// In place of the code when there is no code to show: what happened, and the
/// way on from here.
export default function FileState({ repo, path, gitRef, error, onRetry }: FileStateProps) {
  if (!error) {
    return (
      <div data-kbc-file-state="binary">
        <StateCard
          kind="empty"
          title="Not a text file"
          reason={`${fileName(path)} is a binary file, so there is no code to show.`}
        />
      </div>
    );
  }
  const problem = fileProblem(error);
  const message = error instanceof Error ? error.message : String(error);
  const { title, reason } = fileProblemText(problem, { repo, path, ref: gitRef }, message);
  const actions: StateAction[] = [];
  if (problem === "no-repo") {
    actions.push({ key: "repos", label: "All repos", href: "/" });
  } else if (problem === "no-file") {
    actions.push({
      key: "search",
      label: `Search for ${fileName(path)}`,
      href: fullSearchUrl(fileName(path), repo),
    });
    if (gitRef) {
      actions.push({
        key: "working-tree",
        label: "Open in the working tree",
        href: codeUrl({ repo, path }),
      });
    }
  } else if (problem === "failed") {
    actions.push({ key: "retry", label: "Try again", onClick: onRetry });
  }
  return (
    <div data-kbc-file-state={problem}>
      <StateCard
        kind={problem === "no-repo" || problem === "no-file" ? "empty" : "degraded"}
        title={title}
        reason={reason}
        actions={actions}
        renderLink={renderLink}
      />
    </div>
  );
}
